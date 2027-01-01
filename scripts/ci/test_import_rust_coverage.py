import hashlib
import io
import json
from pathlib import Path
import runpy
import unittest
import warnings
import zipfile

helpers = runpy.run_path(str(Path(__file__).with_name("import-rust-coverage.py")))
verify = helpers["verify_report"]


class RustCoverageImport(unittest.TestCase):
    evidence = {"repo": "example/app", "candidate": "a" * 40, "run": "1234"}
    report = {"platform": "windows", "shard": 3}
    path = "crates/core/src/lib.rs"

    def imported(self, *, path=None, duplicate=False, update=None, symlink=False):
        coverage = f"SF:{path or ('D:/a/app/app/' + self.path)}\nDA:1,3\nend_of_record\n".encode()
        receipt = {"sourceSha": self.evidence["candidate"], "runId": "1234", "runAttempt": "1",
                   "shard": 3, "coverageSha256": hashlib.sha256(coverage).hexdigest()}
        receipt.update(update or {})
        blob = io.BytesIO()
        with zipfile.ZipFile(blob, "w") as archive:
            archive.writestr("receipt.json", json.dumps(receipt))
            entry = zipfile.ZipInfo("coverage.lcov")
            if symlink:
                entry.external_attr = 0o120777 << 16
            archive.writestr(entry, coverage)
            if duplicate:
                with warnings.catch_warnings():
                    warnings.simplefilter("ignore", UserWarning)
                    archive.writestr("coverage.lcov", coverage)
            archive.writestr("../../unrelated", b"untrusted")
        with zipfile.ZipFile(blob) as archive:
            return b"".join(verify(archive, self.evidence, self.report, {self.path}))

    def test_requires_the_exact_default_inventory_from_the_receipt(self):
        original = b'[{"id":"pkg::test"}]'
        for data in (original, b"[]", None):
            blob = io.BytesIO()
            with zipfile.ZipFile(blob, "w") as archive:
                receipt = {"inventoryFiles": {"inventory-0.json": hashlib.sha256(original).hexdigest()}}
                archive.writestr("receipt.json", json.dumps(receipt))
                if data is not None:
                    archive.writestr("inventory-0.json", data)
            with self.subTest(data=data), zipfile.ZipFile(blob) as archive:
                if data == original:
                    self.assertEqual(helpers["verified_inventory"](archive), original)
                else:
                    with self.assertRaises(ValueError):
                        helpers["verified_inventory"](archive)

    def test_imports_only_checked_lcov_with_repo_relative_paths(self):
        self.assertEqual(self.imported(path=r"D:\a\app\app\crates\core\src\lib.rs"),
                         b"SF:crates/core/src/lib.rs\nDA:1,3\nend_of_record\n")

    def test_rejects_mismatched_coverage_identity_digest_and_paths(self):
        for update in [{"sourceSha": "b" * 40}, {"runId": "4321"}, {"runAttempt": "2"},
                       {"coverageSha256": "0" * 64}, {"shard": 2}, {"scope": "native"}]:
            with self.subTest(update=update), self.assertRaises(ValueError):
                self.imported(update=update)
        for args in [{"path": "D:/a/app/app/../lib.rs"}, {"path": "D:/a/app/app/missing.rs"},
                     {"duplicate": True}, {"symlink": True}]:
            with self.subTest(args=args), self.assertRaises(ValueError):
                self.imported(**args)
