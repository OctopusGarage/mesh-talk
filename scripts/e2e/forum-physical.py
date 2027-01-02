"""Drive the ignored forum tests over trusted SSH with disposable profiles.

Each role takes HOST IPV4 BINARY. Use local for this machine. A Windows
libtest must be staged under D:/.../target/debug/deps in a disposable tree.
See docs/architecture/communication-channels.md for the acceptance scope.
"""

import argparse
import asyncio
import base64
from contextlib import asynccontextmanager
from dataclasses import dataclass
from ipaddress import IPv4Address
import os
from pathlib import PureWindowsPath
import re
import shlex
import subprocess
import uuid

SSH = ["ssh", "-T", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes", "-oConnectTimeout=8"]
BASE = "node::forum::tests::"
SELECTIVE = BASE + "discussions::exchange::carrier::selective::physical::physical_selective_"


@dataclass(frozen=True)
class Host:
    host: str
    ip: str
    binary: str

    def __post_init__(self):
        IPv4Address(self.ip)
        if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]*", self.host):
            raise ValueError("Use an SSH alias or local")
        if self.windows and (
            self.host == "local"
            or ".." in self.binary
            or not re.fullmatch(
                r"D:/[a-zA-Z0-9_./-]+/target/debug/deps/mesh_talk_core-[0-9a-f]+\.exe", self.binary
            )
        ):
            raise ValueError("Use a disposable Windows build on D: with forward slashes")

    @property
    def windows(self):
        return self.binary.lower().endswith(".exe")

    def command(self, test, settings):
        args = ["--ignored", "--exact", "--nocapture", "--test-threads=1", test]
        if self.host == "local":
            return [self.binary, *args], dict(os.environ, **settings)
        if self.windows:
            exe = PureWindowsPath(self.binary)
            root = exe.parents[3]
            for key, folder in (
                ("TEMP", "temp"),
                ("TMP", "temp"),
                ("TMPDIR", "temp"),
                ("USERPROFILE", "profile"),
                ("APPDATA", "appdata"),
                ("LOCALAPPDATA", "localappdata"),
            ):
                settings[key] = str(root / folder)
            # cmd.exe preserves stdin for the test's control protocol.
            prefix = [f'cd /d "{root}"', *(f'set "{k}={v}"' for k, v in settings.items())]
            command = " && ".join([*prefix, " ".join([str(exe), *args])])
        else:
            command = shlex.join(["env", *(f"{k}={v}" for k, v in settings.items()), self.binary, *args])
        return [*SSH, self.host, command], None

    def powershell(self, script):
        script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue';" + script
        encoded = base64.b64encode(script.encode("utf-16le")).decode()
        subprocess.run(
            [
                *SSH,
                self.host,
                "powershell.exe",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                encoded,
            ],
            check=True,
            timeout=30,
            stdin=subprocess.DEVNULL,
        )


@asynccontextmanager
async def inbound(host, peer, allow):
    if not (allow and host.windows):
        yield
        return
    name = "MeshTalk-Forum-Test-" + uuid.uuid4().hex
    print("Temporary Windows rule", name, flush=True)
    try:
        # The supplier is blocked on stdin with exactly one bound TCP listener.
        # Never match the installed desktop, a port range or an entire subnet.
        host.powershell(f"""
            $exe = '{PureWindowsPath(host.binary)}'
            $apps = @(Get-Process mesh_talk_core-* | Where-Object {{ $_.Path -eq $exe }})
            if ($apps.Count -ne 1) {{ throw 'Expected one fixture process' }}
            $ports = @(Get-NetTCPConnection -State Listen -LocalAddress '{host.ip}' -OwningProcess $apps[0].Id)
            if ($ports.Count -ne 1) {{ throw 'Expected one fixture listener' }}
            $net = Get-NetConnectionProfile -InterfaceIndex (Get-NetIPAddress -IPAddress '{host.ip}').InterfaceIndex
            if ($net.NetworkCategory -ne 'Public') {{ throw 'Expected the Public test interface' }}
            New-NetFirewallRule -Name '{name}' -DisplayName '{name}' -Action Allow -Direction Inbound -Profile Public -Protocol TCP -Program $exe -LocalAddress '{host.ip}' -LocalPort $ports[0].LocalPort -RemoteAddress '{peer.ip}' | Out-Null
        """)
        yield
    finally:
        host.powershell(f"""
            Get-NetFirewallRule | Where-Object Name -eq '{name}' | Remove-NetFirewallRule
            if (Get-NetFirewallRule | Where-Object Name -eq '{name}') {{ throw 'Rule retained' }}
        """)
        print("Removed", name, flush=True)


class Worker:
    def __init__(self, role, proc):
        self.role, self.proc = role, proc
        self.passed = False

    async def read(self):
        while line := await asyncio.wait_for(self.proc.stdout.readline(), 120):
            text = line.decode(errors="replace").strip()
            if "FORUM_TEST " in text:
                return text.split("FORUM_TEST ", 1)[1]
            if text:
                print(self.role, text, flush=True)
            self.passed |= "test result: ok. 1 passed" in text
        if await asyncio.wait_for(self.proc.wait(), 10) or not self.passed:
            raise RuntimeError(f"{self.role} did not pass")
        return None

    async def expect(self, expected):
        value = await self.read()
        if value != expected:
            raise RuntimeError(f"Unexpected {self.role} phase, expected {expected}")

    async def send(self, value):
        self.proc.stdin.write((value + "\n").encode())
        await asyncio.wait_for(self.proc.stdin.drain(), 10)


@asynccontextmanager
async def start(host, role, peer, test, following=None):
    settings = {
        "MESH_FORUM_TEST_ROLE": role,
        "MESH_FORUM_TEST_LOCAL": host.ip,
        "MESH_FORUM_TEST_PEER": peer.ip,
    }
    if following:
        settings["MESH_FORUM_TEST_NEXT"] = following.ip
    cmd, env = host.command(test, settings)
    proc = await asyncio.create_subprocess_exec(
        *cmd,
        env=env,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.STDOUT,
    )
    try:
        yield Worker(role, proc)
    finally:
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 15)
        except asyncio.TimeoutError:
            proc.kill()
            await proc.wait()


@asynccontextmanager
async def pair(a, b, source, peer, allow):
    left, right = await asyncio.gather(a.read(), b.read())
    if not all(re.fullmatch(r"(?:\d+ )?[0-9a-f]+", x or "") for x in (left, right)):
        raise RuntimeError("Missing paired announcements")
    async with inbound(source, peer, allow):
        await asyncio.gather(a.send(right), b.send(left))
        yield


async def forward(source, target, marker):
    await source.expect(marker)
    await target.send(marker)


async def run(args):
    author, reader = Host(*args.author), Host(*args.reader)
    allow = args.allow_windows_inbound
    if args.case == "direct":
        test = BASE + "physical_forum_exchange"
        async with (
            start(author, "author", reader, test) as a,
            start(reader, "reader", author, test) as b,
        ):
            async with pair(a, b, author, reader, allow):
                for marker in ("lan", "extend", "ready", "pause", "paused", "finish"):
                    await forward(a, b, marker)
                    a, b = b, a
                await asyncio.gather(a.expect(None), b.expect(None))
        return
    carrier = Host(*args.carrier)
    test = SELECTIVE + args.case
    async with start(carrier, "carrier", author, test, reader) as b:
        async with start(author, "author", carrier, test) as a:
            async with pair(a, b, author, carrier, allow):
                await forward(a, b, "published")
                await forward(b, a, "stored")
                await a.expect(None)
        await b.send("restart")
        async with start(reader, "reader", carrier, test) as c:
            async with pair(b, c, carrier, reader, allow):
                await forward(b, c, "reopened")
                await forward(c, b, "stop")
                await forward(b, c, "stopped")
                await forward(c, b, "finish")
                await asyncio.gather(b.expect(None), c.expect(None))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=("direct", "relay", "capacity"))
    for role in ("author", "carrier", "reader"):
        parser.add_argument(
            "--" + role, nargs=3, metavar=("HOST", "IPV4", "BINARY"), required=role != "carrier"
        )
    parser.add_argument(
        "--allow-windows-inbound",
        action="store_true",
        help="Temporarily allow only the paired reader to reach the Windows test supplier",
    )
    options = parser.parse_args()
    if bool(options.carrier) != (options.case != "direct"):
        parser.error("Specify a carrier only for relay and capacity")
    endpoints = [role[1] for role in (options.author, options.carrier, options.reader) if role]
    if len(set(endpoints)) != len(endpoints):
        parser.error("Use distinct physical endpoints")
    asyncio.run(run(options))
