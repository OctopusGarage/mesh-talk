"""Read only bounded, named data members, never unpack the candidate's archive."""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from stat import S_IFMT, S_IFREG


def member(archive, name, limit):
    entries = [entry for entry in archive.infolist() if entry.filename == name]
    if len(entries) != 1 or not 0 < entries[0].file_size <= limit:
        raise ValueError(f"missing, duplicate or oversized {name}")
    if S_IFMT(entries[0].external_attr >> 16) not in (0, S_IFREG):
        raise ValueError(f"unexpected {name} type")
    return archive.read(entries[0])


def verify_report(archive, evidence, report, tracked):
    receipt = json.loads(member(archive, "receipt.json", 4 * 1024**2))
    if report["platform"] == "windows" and "scope" in receipt:
        raise ValueError("scoped execution cannot replace full main coverage")
    platform, shard = report["platform"], report["shard"]
    if shard == 0:
        if receipt.get("kind") != "linux-ignored":
            raise ValueError("missing ignored suite receipt")
        identity = receipt["identity"]
    else:
        if receipt.get("shard") != shard:
            raise ValueError("different coverage shard")
        identity = receipt
    if (identity["sourceSha"], identity["runId"], identity["runAttempt"]) != (evidence["candidate"], evidence["run"], "1"):
        raise ValueError("different coverage source")
    data = member(archive, "coverage.lcov", 96 * 1024**2)
    if hashlib.sha256(data).hexdigest() != receipt.get("coverageSha256"):
        raise ValueError("coverage digest mismatch")
    repo = evidence["repo"].split("/")[1]
    prefix = f"D:/a/{repo}/{repo}/" if platform == "windows" else f"/home/runner/work/{repo}/{repo}/"
    # Codecov runs on Linux for the main SHA. Translate the producing runner's
    # checkout to tracked repository-relative paths without dropping records.
    lines = data.splitlines(keepends=True)
    sources = 0
    for i, line in enumerate(lines):
        if line.startswith(b"SF:"):
            path = line[3:].rstrip(b"\r\n").decode().replace("\\", "/")
            if not path.startswith(prefix) or path[len(prefix):] not in tracked:
                raise ValueError("coverage refers outside the tracked workspace")
            lines[i] = b"SF:" + path[len(prefix):].encode() + b"\n"
            sources += 1
    if not sources or not data.rstrip().endswith(b"end_of_record"):
        raise ValueError("incomplete LCOV")
    return lines


def verified_inventory(archive):
    receipt = json.loads(member(archive, "receipt.json", 4 * 1024**2))
    data = member(archive, "inventory-0.json", 16 * 1024**2)
    if receipt.get("inventoryFiles", {}).get("inventory-0.json") != hashlib.sha256(data).hexdigest():
        raise ValueError("coverage inventory digest mismatch")
    return data


def import_one(evidence, report, tracked, output):
    endpoint = f"repos/{evidence['repo']}/actions/artifacts/{report['id']}/zip"
    with tempfile.TemporaryFile() as download:
        subprocess.run(["gh", "api", endpoint], stdout=download, check=True, timeout=45)
        if download.tell() != report["size"]:
            raise ValueError("unexpected coverage archive size")
        download.seek(0)
        if hashlib.sha256(download.read()).hexdigest() != report["digest"]:
            raise ValueError("coverage archive digest mismatch")
        download.seek(0)
        with zipfile.ZipFile(download) as archive:
            lines = verify_report(archive, evidence, report, tracked)
            if report["platform"] == "linux" and report["shard"] == 1:
                with (output / "inventory-0.json").open("xb") as target:
                    target.write(verified_inventory(archive))
    with (output / f"{report['platform']}-{report['shard']}.lcov").open("xb") as target:
        target.writelines(lines)


if __name__ == "__main__":
    evidence = json.load(sys.stdin)
    output = Path(sys.argv[1])
    output.mkdir(mode=0o700)
    tracked = set(os.fsdecode(subprocess.check_output(["git", "ls-files", "-z"])).split("\0"))
    with ThreadPoolExecutor(max_workers=3) as pool:
        list(pool.map(lambda report: import_one(evidence, report, tracked, output), evidence["reports"]))
