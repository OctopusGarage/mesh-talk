"""Linux headless-node resource measurement for the existing CI build."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import socket
import subprocess
import tempfile
import time

STARTUP_TIMEOUT_SECONDS = 90
WARMUP_SECONDS = 5
SAMPLE_SECONDS = 3
SAMPLES = 5
BUDGETS = {
    "cpu_percent": 2.0,
    "private_resident_kib": 64 * 1024,
    "write_bytes": 128 * 1024,
}


def private_kib(rollup):
    counters = {}
    for line in rollup.splitlines():
        fields = line.split()
        if fields and fields[0] in ("Private_Clean:", "Private_Dirty:"):
            if len(fields) != 3 or fields[2] != "kB":
                raise ValueError("unexpected private memory units")
            counters[fields[0]] = int(fields[1])
    if len(counters) != 2 or min(counters.values()) < 0:
        raise ValueError("private memory counters unavailable")
    return sum(counters.values())


def evaluate(start, samples, elapsed, ticks_per_second):
    previous = start
    peak = start[1]
    for sample in samples:
        if sample[0] < previous[0] or sample[2] < previous[2] or sample[1] < 0:
            raise ValueError("invalid process counter")
        peak = max(peak, sample[1])
        previous = sample
    if not samples or elapsed <= 0 or ticks_per_second <= 0:
        raise ValueError("invalid sampling window")
    metrics = {
        "cpu_percent": (previous[0] - start[0]) / ticks_per_second / elapsed * 100,
        "private_resident_kib": peak,
        "write_bytes": previous[2] - start[2],
    }
    return {
        "metrics": metrics,
        "budgets": BUDGETS,
        "breaches": [key for key, value in metrics.items() if value > BUDGETS[key]],
    }


def io_activity(start, end, elapsed):
    activity = {}
    for key in ("read_bytes", "syscr", "syscw"):
        delta = end[key] - start[key]
        if start[key] < 0 or delta < 0:
            raise ValueError(f"invalid {key} counter")
        activity[key] = delta
    activity["read_syscalls_per_second"] = activity["syscr"] / elapsed
    activity["write_syscalls_per_second"] = activity["syscw"] / elapsed
    return activity


def snapshot(process):
    if process.poll() is not None:
        raise RuntimeError("node exited during measurement")
    proc = Path("/proc") / str(process.pid)
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    cpu = int(fields[11]) + int(fields[12])
    memory = private_kib((proc / "smaps_rollup").read_text())
    io = dict(line.split(":", 1) for line in (proc / "io").read_text().splitlines())
    return (cpu, memory, int(io["write_bytes"])), {key: int(io[key]) for key in ("read_bytes", "syscr", "syscw")}


def wait_ready(process, log, timeout):
    started = time.monotonic()
    while True:
        with log.open("rb") as stream:
            output = stream.read(65536).decode(errors="replace")
        if "listening on tcp/" in output:
            return time.monotonic() - started
        if (code := process.poll()) is not None:
            error = next((line for line in output.splitlines() if line.startswith(("Error:", "error:"))), "")
            raise RuntimeError(f"node exited before readiness (exit {code}) {error[:240]}".rstrip())
        if time.monotonic() - started >= timeout:
            raise RuntimeError(f"node readiness timed out after {timeout} seconds")
        time.sleep(0.05)


def measure(binary):
    if platform.system() != "Linux":
        raise RuntimeError("Linux process counters are required")
    with tempfile.TemporaryDirectory(prefix="mesh-resource-") as directory:
        root = Path(directory)
        password = root / "password"
        password.touch(mode=0o600)
        password.write_text("synthetic-resource-fixture\n")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as reservation:
            reservation.bind(("0.0.0.0", 0))
            discovery_port = reservation.getsockname()[1]
        stdout = root / "node.log"
        with stdout.open("wb") as output, subprocess.Popen(
            [binary, "--keystore", root / "identity.keystore", "--password-file", password,
             "--name", "resource-fixture", "--discovery-port", str(discovery_port)],
            stdin=subprocess.PIPE, stdout=output, stderr=subprocess.STDOUT,
        ) as process:
            try:
                startup = wait_ready(process, stdout, STARTUP_TIMEOUT_SECONDS)
                time.sleep(WARMUP_SECONDS)
                started = time.monotonic()
                start, initial_io = snapshot(process)
                samples = []
                for index in range(1, SAMPLES + 1):
                    time.sleep(max(0, started + index * SAMPLE_SECONDS - time.monotonic()))
                    sample, final_io = snapshot(process)
                    samples.append(sample)
                elapsed = time.monotonic() - started
                result = evaluate(start, samples, elapsed, os.sysconf("SC_CLK_TCK"))
                result["io_activity"] = io_activity(initial_io, final_io, elapsed)
                process.communicate(b"/quit\n", timeout=5)
                if process.returncode:
                    raise RuntimeError("node failed to shut down")
                return {**result, "startup_seconds": startup, "elapsed_seconds": elapsed, "samples": len(samples)}
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()


def compare_baseline(report, path):
    if not path or not path.is_file():
        return {"status": "unavailable"}
    try:
        base = json.loads(path.read_text())
        if report.get("build_profile") == "unspecified":
            return {"status": "incompatible", "field": "build_profile"}
        for key in ("schema", "scenario", "kernel", "architecture", "runner_image",
                    "samples", "warmup_seconds", "sample_seconds", "build_profile", "budgets"):
            if report.get(key) is None or base.get(key) != report[key]:
                return {"status": "incompatible", "field": key}
        if base.get("status") != "pass" or not base.get("source"):
            return {"status": "invalid"}
        deltas = {}
        for key, current in report["metrics"].items():
            previous = base["metrics"][key]
            if type(previous) not in (int, float) or not math.isfinite(previous) or previous < 0:
                return {"status": "invalid"}
            deltas[key] = {"baseline": previous, "delta": current - previous}
        return {"status": "compared", "source": base["source"], "metrics": deltas}
    except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError):
        return {"status": "invalid"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--build-profile", default="unspecified")
    args = parser.parse_args()
    report = {"schema": 1, "scenario": "fresh-headless-idle", "source": os.getenv("GITHUB_SHA"),
              "build_profile": args.build_profile, "sample_seconds": SAMPLE_SECONDS,
              "warmup_seconds": WARMUP_SECONDS, "kernel": platform.release(),
              "architecture": platform.machine(), "runner_image": os.getenv("ImageVersion")}
    try:
        binary = args.binary.resolve(strict=True)
        with binary.open("rb") as stream:
            report["binary_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
        report.update(measure(binary))
        report["status"] = "breach" if report["breaches"] else "pass"
    except (OSError, RuntimeError, ValueError, IndexError, KeyError, subprocess.TimeoutExpired) as error:
        report.update(status="error", error=f"{type(error).__name__}: {error}")
    if "metrics" in report:
        report["comparison"] = compare_baseline(report, args.baseline)
    args.report.write_text(json.dumps(report, indent=2) + "\n")
    lines = ["### Linux headless idle resource benchmark", f"Status: **{report['status']}**"]
    if "metrics" in report:
        lines += ["", "| Metric | Observed | Budget |", "| --- | ---: | ---: |"]
        for key, value in report["metrics"].items():
            lines.append(f"| {key} | {value:.2f} | {BUDGETS[key]} |")
    if comparison := report.get("comparison"):
        lines += ["", f"Baseline comparison: {comparison['status']}"]
        if "field" in comparison:
            lines.append(f"Different or missing measurement field: {comparison['field']}")
        if comparison["status"] == "compared":
            lines.append(f"Comparison source: {comparison['source']}")
            for key, item in comparison["metrics"].items():
                lines.append(f"- {key}: baseline {item['baseline']:.2f}, delta {item['delta']:+.2f}")
    if "io_activity" in report:
        lines += ["", "I/O activity (syscalls include non-storage I/O):"]
        lines.extend(f"- {key}: {value:.2f}" for key, value in report["io_activity"].items())
    if report["status"] != "pass":
        reason = ", ".join(report.get("breaches", [])) or report.get("error", "unknown error")
        lines += ["", reason]
        # Never treat unavailable counters as zero or a passing run.
        print("::warning title=Linux idle resource benchmark::See the job summary and benchmark artifact.")
    summary = "\n".join(lines) + "\n"
    print(summary)
    if summary_file := os.getenv("GITHUB_STEP_SUMMARY"):
        with Path(summary_file).open("a") as output:
            output.write(summary)
    return int(report["status"] != "pass")


if __name__ == "__main__":
    raise SystemExit(main())
