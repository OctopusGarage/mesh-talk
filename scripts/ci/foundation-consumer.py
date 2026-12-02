"""Validate the release lock or run committed consumer tests against a sibling SDK."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
PREFIX = "mesh-foundation-"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def declarations(root):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=root))
    declared = {}
    for member in metadata["packages"]:
        for dep in member["dependencies"]:
            name = dep["name"]
            if name.startswith(PREFIX):
                if dep["source"] != REGISTRY or not dep["req"].startswith("="):
                    raise ValueError(f"{member['name']}: {name} requires an exact registry pin")
                declared.setdefault(name, set()).add(dep["req"])
    return declared


def registry_packages(root):
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    packages = [p for p in lock["package"] if p["name"].startswith(PREFIX)]
    declared = declarations(root)
    if not packages or set(declared) != {p["name"] for p in packages}:
        raise ValueError("Foundation dependency declarations and lock inventory differ")
    versions = {p["version"] for p in packages}
    if len(versions) != 1:
        raise ValueError("Foundation packages must share one coordinated version")
    for p in packages:
        if (declared[p["name"]] != {"=" + p["version"]} or p.get("source") != REGISTRY
                or not re.fullmatch("[0-9a-f]{64}", p.get("checksum", ""))):
            raise ValueError(f"invalid Foundation registry pin: {p['name']}")


def snapshot(repo, dest):
    sha = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD^{commit}"], text=True).strip()
    print(f"{dest.name}: {sha}", flush=True)
    # Release archives omit validation scripts. Check out the exact commit so
    # test selection, contracts and source all come from the same revision.
    subprocess.run(["git", "init", "--quiet", dest], check=True)
    subprocess.run(["git", "fetch", "--quiet", "--depth=1", Path(repo).resolve(), sha],
                   cwd=dest, check=True)
    subprocess.run(["git", "checkout", "--quiet", "--detach", sha], cwd=dest, check=True)


def candidate(args, temp):
    app, sdk = temp / "consumer", temp / "foundation"
    snapshot(ROOT, app)
    snapshot(args.sdk, sdk)
    config = temp / "sdk.toml"
    config.write_bytes(subprocess.check_output(
        [sys.executable, sdk / "scripts/sdk.py", "patch", "--source", "crates-io"], cwd=sdk))
    cargo = ["cargo", "--config", str(config)]
    entries = tomllib.loads(config.read_text())["patch"]["crates-io"]
    expected = set(declarations(app))
    if not expected or not expected.issubset(entries):
        raise ValueError("SDK patch does not cover the declared Foundation packages")
    select = [arg for name in sorted(expected) for arg in ("-p", name)]
    tree = subprocess.check_output(cargo + ["tree", "--depth", "0", "--prefix", "none", *select],
                                   cwd=app, text=True)
    for name in sorted(expected):
        path = Path(entries[name]["path"]).resolve()
        selected = [line for line in tree.splitlines() if line.startswith(name + " v")]
        if (not path.is_relative_to(sdk) or len(selected) != 1
                or not selected[0].endswith(f"({path})")):
            raise ValueError(f"Cargo did not uniquely select the candidate {name}: {selected}")
    if args.package or args.filter or args.target:
        selected = [(args.package or "mesh-talk-protocol", args.filter)]
    else:
        selected = json.loads(subprocess.check_output(
            ["node", "scripts/ci/foundation-select.mjs", *args.capability], cwd=app))
    env = dict(os.environ, CARGO_TARGET_DIR=str(temp / "target"))
    for package, test_filter in selected:
        run_selected(cargo, app, env, package, args.target, test_filter)


def run_selected(cargo, app, env, package, target, test_filter):
    command = cargo + ["test", "--locked", "-p", package]
    command += ["--test", target] if target else ["--lib"]
    if test_filter:
        if test_filter.startswith("-"):
            raise ValueError("expected a test name filter")
        command.extend(["--", test_filter])
    print("Running", " ".join(command), flush=True)
    with subprocess.Popen(command, cwd=app, env=env, stdout=subprocess.PIPE, text=True) as tests:
        passed = False
        for line in tests.stdout:
            print(line, end="", flush=True)
            if re.search(r"^test result: ok\. [1-9][0-9]* passed;", line):
                passed = True
        if tests.wait() or not passed:
            raise ValueError("consumer tests failed or no selected test passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, help="test committed HEADs using this SDK checkout")
    parser.add_argument("--capability", action="append", default=[], help="select Rust tests by consumer validation contract ID (repeatable)")
    parser.add_argument("--package", help="consumer package (default: mesh-talk-protocol)")
    parser.add_argument("--target", help="integration test target (default: library)")
    parser.add_argument("--filter", help="libtest filter (default: all tests in selected target)")
    args = parser.parse_args()
    if not args.sdk and (args.capability or args.package or args.target or args.filter):
        parser.error("test selectors require --sdk")
    if args.capability and (args.package or args.target or args.filter):
        parser.error("--capability requires --sdk and selects its own package, target and filter")
    try:
        if args.sdk:
            with tempfile.TemporaryDirectory() as directory:
                candidate(args, Path(directory).resolve())
        else:
            registry_packages(ROOT)
            print("Foundation registry pins and lock sources verified")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
