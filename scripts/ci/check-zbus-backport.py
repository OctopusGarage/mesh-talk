"""Keep RustSec review active for the local zbus 5 backport after cargo deny."""
import hashlib
import os
from pathlib import Path
import sys
import tomllib


def check():
    # cargo-deny matches registry sources, so path patches need a separate
    # review trigger. Reuse its freshly fetched database without another fetch.
    home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    records = {p.stem for p in (home / "advisory-dbs").glob(
        "*/crates/zbus/RUSTSEC-*.md"
    ) if p.is_file()}
    reviewed = "RUSTSEC-2026-0724"
    if reviewed not in records:
        sys.exit("Missing zbus advisory in the cargo-deny database. Run cargo deny check first.")
    if pending := records - {reviewed}:
        sys.exit("Review the zbus 5 backport against " + ", ".join(sorted(pending)))

    root = Path(__file__).resolve().parents[2]
    # Unlike registry downloads, Cargo does not checksum a path dependency.
    vendor = root / "vendor/zbus-5"
    files = [vendor / f for f in ("Cargo.toml", "LICENSE", "README.md")]
    files.extend(p for p in (vendor / "src").rglob("*") if p.is_file())
    digest = hashlib.sha256()
    for path in sorted(files, key=lambda f: f.relative_to(vendor).as_posix()):
        digest.update(path.relative_to(vendor).as_posix().encode() + b"\0")
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    if digest.hexdigest() != "5d220e8ee251d22490546a1e124b111ce37a55afeda9ee03d088b5f7d148c14f":
        sys.exit("Review changed zbus 5 sources against the registry archive and backport.")

    packages = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    legacy = [p for p in packages if p["name"] == "zbus" and p["version"].startswith("5.")]
    if len(legacy) != 1 or legacy[0]["version"] != "5.19.0+mesh.1" or "source" in legacy[0]:
        sys.exit("Expected the reviewed local zbus 5 backport as the only 5.x parser.")
    if not any("zbus " + legacy[0]["version"] in p.get("dependencies", [])
               for p in packages if p["name"].startswith("tauri-plugin-") or p["name"] == "notify-rust"):
        sys.exit("Tauri no longer uses zbus 5. Retire its backport, tests and review check.")


if __name__ == "__main__":
    check()
