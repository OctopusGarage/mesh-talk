#!/usr/bin/env python3
"""Cargo workspace wrapper for memory-heavy local Mesh Talk compilations."""

import fcntl
import os
from pathlib import Path
import sys
import time


def needs_slot(args, manifest):
    """Synthetic Cargo fixtures reuse product names outside the heavy packages."""
    if "--crate-name" not in args:
        return False
    crate = args[args.index("--crate-name") + 1]
    if crate not in {"mesh_talk", "mesh_talk_core", "mesh_talk_node"}:
        return False
    # Non-Cargo callers and unrecognized checkouts retain the conservative limit.
    if not manifest or not Path(manifest).is_absolute():
        return True
    directory = Path(manifest).resolve()
    if not (directory / "Cargo.toml").is_file():
        return True
    return directory.name in {"mesh-talk-core", "src-tauri"} or (
        directory.parent.name == "crates" and (directory.parent.parent / "src-tauri").is_dir()
    )


def acquire_slot():
    # All checkouts share stable inodes. Never unlink a lock while waiters exist.
    directory = Path.home() / ".cache/mesh-talk/rustc-slots"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    while True:
        for slot in range(2):
            with (directory / str(slot)).open("a") as handle:
                try:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    continue
                # Keep the lease through exec, including abrupt compiler exit.
                fd = os.dup(handle.fileno())
                os.set_inheritable(fd, True)
                return
        time.sleep(0.25)


if __name__ == "__main__":
    compiler, *args = sys.argv[1:]
    if needs_slot(args, os.environ.get("CARGO_MANIFEST_DIR")):
        acquire_slot()
    os.execvp(compiler, [compiler, *args])
