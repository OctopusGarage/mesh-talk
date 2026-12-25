"""Run the instrumented desktop on a disposable macOS runner and export its Host coverage."""
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import uuid


def assemble_bundle(work, host, executable):
    app = work / "IconControl.app"
    contents = app / "Contents"
    binary = contents / "MacOS/native-icon-eval"
    binary.parent.mkdir(parents=True)
    shutil.copyfile(executable, binary)
    binary.chmod(0o755)
    identifier = f"com.mesh-talk.native-eval.{work.name}"
    (contents / "Info.plist").write_bytes(plistlib.dumps(dict(
        CFBundleExecutable=binary.name, CFBundleIdentifier=identifier,
        CFBundlePackageType="APPL", CFBundleVersion="1", LSUIElement=True)))
    # The application reads the preset resources via NSBundle. The separate
    # Dock plug-in host fixture owns plug-in loading and redraw verification.
    tile = contents / "PlugIns/MeshTalkTile.docktileplugin/Contents"
    images = tile / "Resources"
    images.mkdir(parents=True)
    (tile / "Info.plist").write_bytes(plistlib.dumps(dict(
        CFBundleIdentifier=identifier + ".tile", CFBundleVersion="1", CFBundlePackageType="BNDL")))
    for preset in ("classic", "aurora", "glacier", "graphite", "sorbet", "pearl", "pine"):
        shutil.copyfile(host.parent / f"frontend/src/assets/default-icons/{preset}.png", images / f"{preset}.png")
    subprocess.run(["codesign", "--force", "--deep", "--sign", "-", app], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    return binary


def main():
    if (os.environ.get("GITHUB_ACTIONS"), os.environ.get("RUNNER_ENVIRONMENT"),
        os.environ.get("RUNNER_OS")) != ("true", "github-hosted", "macOS"):
        raise SystemExit("Native icon evaluation requires a disposable hosted macOS runner")
    host = Path(__file__).resolve().parents[2] / "src-tauri"
    target = Path(os.environ["CARGO_TARGET_DIR"])
    subprocess.run(["cargo", "build", "--locked", "--profile", "test", "--example", "native-icon-eval"], cwd=host, check=True)
    libdir = subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()
    llvm = Path(libdir).parent / "bin"
    with tempfile.TemporaryDirectory(prefix="mesh-icon-", dir=os.environ["RUNNER_TEMP"]) as temp:
        work = Path(temp) / uuid.uuid4().hex
        work.mkdir()
        binary = assemble_bundle(work, host, target / "debug/examples/native-icon-eval")
        root = work / "data"
        root.mkdir()
        for phase in ("select", "restart"):
            result = subprocess.run([binary, root, phase, "--hidden"], cwd=work, timeout=90,
                env={**os.environ, "LLVM_PROFILE_FILE": str(work / f"{phase}-%p-%m.profraw"),
                     "DYLD_FALLBACK_LIBRARY_PATH": os.pathsep.join([str(target / "debug/deps"), str(target / "debug"), libdir])},
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if result.returncode or 'icon-eval-result "passed"' not in result.stdout:
                raise RuntimeError(f"{phase} failed ({result.returncode}): {result.stdout}")
            if not any(p.stat().st_size for p in work.glob(f"{phase}-*.profraw")):
                raise RuntimeError(f"No LLVM profile after {phase}")
        profiles = work / "icons.profdata"
        subprocess.run([llvm / "llvm-profdata", "merge", "-sparse", *work.glob("*.profraw"), "-o", profiles], check=True)
        sources = [host / "src" / name for name in ("app_icon.rs", "app_icon_defaults.rs", "lib.rs", "tray.rs")]
        sources.append(host / "examples/native-icon-eval.rs")
        with (host / "native-icons.lcov").open("w") as output:
            subprocess.run([llvm / "llvm-cov", "export", "-format=lcov", f"-instr-profile={profiles}",
                            binary, *sources], cwd=host, stdout=output, check=True)
        report = (host / "native-icons.lcov").read_text()
        for source in sources:
            suffix = f"src-tauri/{source.relative_to(host)}"
            records = [r for r in report.split("end_of_record") if any(
                line.startswith("SF:") and line.endswith(suffix) for line in r.splitlines())]
            if not any(any(line.startswith("DA:") and int(line.split(",")[1]) > 0 for line in record.splitlines()) for record in records):
                raise RuntimeError(f"No executed native coverage for {source}")


if __name__ == "__main__":
    main()
