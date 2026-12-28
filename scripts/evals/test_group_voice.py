"""Opt-in end-to-end checks with the benchmark's local libopus and scoring tools."""
import json
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

import numpy as np

from group_voice import WORKER, speech


class VoiceBenchmark(unittest.TestCase):
    def test_invalid_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "silent.wav"
            for hz, length, message in [(8000, 2, "48 kHz"), (48000, 1, "2 to 30"),
                                        (48000, 2, "Silent")]:
                with wave.open(str(path), "wb") as wav:
                    wav.setparams((1, 2, hz, 0, "NONE", "NONE"))
                    wav.writeframes(bytes(2 * length * hz))
                with self.assertRaisesRegex(ValueError, message):
                    speech(path)

    def test_codec_matrix_and_blind_exports(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, out = root / "signal.wav", root / "report"
            # Non-speech control checks plumbing only. Exercise padding a partial frame.
            noise = np.random.default_rng(42).integers(-9000, 9000, 96001, dtype="<i2")
            with wave.open(str(source), "wb") as wav:
                wav.setparams((1, 2, 48000, 0, "NONE", "NONE"))
                wav.writeframes(noise.tobytes())
            command = [sys.executable, "-B", str(WORKER.with_name("group_voice.py")),
                       str(source), "--out", str(out), "--listen", "--runs", "1"]
            subprocess.run(command, check=True, capture_output=True, timeout=90)
            summary = out / "summary.json"
            raw = summary.read_bytes()
            data = json.loads(raw)
            rates = [64, 16, 20, 24, 32]
            self.assertEqual([m["kbps"] for m in data["medians"]], rates)
            self.assertEqual(len(data["runs"]), 5)
            self.assertEqual(len({r["scenarios"]["random"]["lost"] for r in data["runs"]}), 1)
            for row in data["medians"]:
                self.assertEqual(row["ipv4Kbps"], row["kbps"] + 68)
                self.assertEqual(row["lookaheadMs"] > 0, row["kbps"] != 64)
                profiles = row["scenarios"]
                self.assertEqual(profiles["clean"]["stoi"], profiles["reorder"]["stoi"])
                self.assertEqual(profiles["uplink"]["dropped"] > 0, row["kbps"] == 64)
            self.assertEqual(len(data["blindKeyKbps"]), 30)
            for name in data["blindKeyKbps"]:
                with wave.open(str(out / "listen" / name)) as clip:
                    self.assertEqual((clip.getframerate(), clip.getnframes()), (16000, 32000))
            result = subprocess.run(command, capture_output=True, timeout=20)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"fresh output directory", result.stderr)
            self.assertEqual(summary.read_bytes(), raw)


if __name__ == "__main__":
    unittest.main()
