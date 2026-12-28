"""Offline distributed voice benchmark. See docs/evals/README.md before running."""
import argparse
import hashlib
import json
import platform
import random
import subprocess
import sys
import tempfile
import wave
from importlib.metadata import version
from pathlib import Path
from statistics import median

import numpy as np
from pystoi import stoi
from scipy.signal import resample_poly

WORKER = Path(__file__).with_name("group-voice.mjs")
RATES = [64, 16, 20, 24, 32]


def speech(path):
    with wave.open(str(path), "rb") as wav:
        count = wav.getnframes()
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (48000, 1, 2):
            raise ValueError("Expected mono 48 kHz PCM16 WAV")
        if not 2 * 48000 <= count <= 30 * 48000:
            raise ValueError("Use 2 to 30 seconds of speech")
        raw = wav.readframes(count)
    if len(raw) != count * 2:
        raise ValueError("Truncated input")
    pcm = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768
    if np.std(pcm) < 1e-5:
        raise ValueError("Silent input")
    return np.pad(pcm, (0, -count % 960))


def active(pcm, db):
    energy = np.mean(pcm.reshape(-1, 320) ** 2, axis=1)
    return energy > 10 ** (db / 10)


def trial(pcm, reference, rate, seed, scorer, clips):
    with tempfile.TemporaryDirectory() as scratch:
        result = subprocess.run(
            ["node", str(WORKER), scratch, str(rate), str(seed)],
            input=pcm.tobytes(), stdout=subprocess.PIPE, check=True, timeout=60,
        )
        report = json.loads(result.stdout)
        hz = report["rate"]
        delay = round(hz * report["lookaheadMs"] / 1000)
        for name, stats in report["scenarios"].items():
            output = np.fromfile(Path(scratch) / (name + ".pcm"), np.float32)
            if len(output) != report["frames"] * hz // 50 or not np.isfinite(output).all():
                raise ValueError("Invalid rendered audio")
            # Align by codec lookahead and omit one final frame from every comparison.
            signal = resample_poly(output[delay:], 16000, hz)[:len(reference)]
            if len(signal) != len(reference) or np.std(signal) < 1e-6:
                raise ValueError(f"Empty or incomplete replay: {name} at {rate} kbps")
            # A proxy for audible holes, separate from transport losses concealed by PLC.
            gaps = active(reference, -35) & ~active(signal, -50)
            stats["quietDuringSpeechMs"] = int(gaps.sum()) * 20
            stats["stoi"] = float(stoi(reference, signal, 16000))
            if scorer:
                stats["pesq"] = float(scorer(16000, reference, signal, "wb"))
            if clips is not None:
                clips.setdefault(name, []).append((rate, signal))
    return report


def blind_panel(folder, clips):
    key = {}
    for scenario, entries in clips.items():
        random.SystemRandom().shuffle(entries)
        for number, (rate, pcm) in enumerate(entries, 1):
            name = f"{scenario}-{number}.wav"
            key[name] = rate
            with wave.open(str(folder / name), "wb") as wav:
                wav.setparams((1, 2, 16000, 0, "NONE", "NONE"))
                wav.writeframes(np.clip(pcm * 32768, -32768, 32767).astype("<i2").tobytes())
    return key


def summarize(runs):
    rows = []
    for rate in RATES:
        group = [r for r in runs if r["kbps"] == rate]
        row = {"kbps": rate, "ipv4Kbps": group[0]["scenarios"]["clean"]["ipv4Kbps"],
               "lookaheadMs": group[0]["lookaheadMs"]}
        for metric in ("encode", "decode1", "decode8"):
            row[metric + "CorePct"] = median(
                100 * r[metric]["cpuMs"] / (20 * r["frames"]) for r in group
            )
        row["decode8P95Ms"] = median(r["decode8"]["p95Ms"] for r in group)
        row["peakRssMiB"] = median(r["peakRssKiB"] for r in group) / 1024
        row["scenarios"] = {
            name: {key: median(r["scenarios"][name][key] for r in group)
                   for key in values}
            for name, values in group[0]["scenarios"].items()
        }
        rows.append(row)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wav", type=Path)
    parser.add_argument("--out", required=True, type=Path, help="New private output directory")
    parser.add_argument("--runs", type=int, default=3, choices=range(1, 11))
    parser.add_argument("--listen", action="store_true", help="Export shuffled first-trial WAVs")
    parser.add_argument("--pesq", action="store_true", help="Also compute optional WB-PESQ")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("Use a fresh output directory")
    scorer = None
    if args.pesq:
        from pesq import pesq
        scorer = pesq
    pcm = speech(args.wav)
    reference = resample_poly(pcm, 1, 3)[:-320]
    clips = {} if args.listen else None
    runs = []
    for index in range(args.runs):
        seed = 1100 + index
        order = RATES.copy()
        random.Random(seed).shuffle(order)
        for rate in order:
            print(f"Trial {index + 1}: {rate} kbps", file=sys.stderr)
            runs.append(trial(pcm, reference, rate, seed, scorer, clips if not index else None))
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=WORKER.parent, text=True).strip()

    report = {
        "revision": git("rev-parse", "HEAD"),
        "dirty": bool(git("status", "--porcelain")),
        "schema": 1, "platform": platform.platform(), "python": platform.python_version(),
        "libraries": {name: version(name) for name in
                      ["numpy", "scipy", "pystoi"] + (["pesq"] if scorer else [])},
        "pcmSha256": hashlib.sha256(pcm.tobytes()).hexdigest(),
        "durationSeconds": len(pcm) / 48000, "medians": summarize(runs), "runs": runs,
    }
    args.out.mkdir(mode=0o700, parents=True)
    if clips:
        panel = args.out / "listen"
        panel.mkdir()
        report["blindKeyKbps"] = blind_panel(panel, clips)
    (args.out / "summary.json").write_text(
        json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8"
    )
    print("kbps   IPv4   lookahead ms   encode %   decode1 %   decode8 %   clean STOI")
    for row in report["medians"]:
        print(f"{row['kbps']:4} {row['ipv4Kbps']:6.1f} {row['lookaheadMs']:14.1f}"
              f" {row['encodeCorePct']:10.2f} {row['decode1CorePct']:11.2f}"
              f" {row['decode8CorePct']:11.2f} {row['scenarios']['clean']['stoi']:12.4f}")


if __name__ == "__main__":
    main()
