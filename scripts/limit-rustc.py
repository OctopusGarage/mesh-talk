#!/usr/bin/env python3
"""Cargo workspace wrapper for memory-heavy local Mesh Talk compilations."""

import fcntl
import os
from pathlib import Path
import sys
import time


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
    if "--crate-name" in args and args[args.index("--crate-name") + 1] in {
        "mesh_talk", "mesh_talk_core", "mesh_talk_node",
    }:
        acquire_slot()
    os.execvp(compiler, [compiler, *args])
