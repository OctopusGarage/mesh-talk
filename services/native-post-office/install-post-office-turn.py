#!/usr/bin/env python3
"""Provision a new Linux office and a restricted coturn listener on one IPv4 host."""
import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import socket
import time


def configuration(ip, devices, secret):
    issuer = {
        "urls": [f"turn:{ip}:3478?transport={proto}" for proto in ("udp", "tcp")],
        "stun_urls": [f"stun:{ip}:3478"],
        "allowed_devices": devices,
        "shared_secret": secret,
    }
    # Each client allocates here. Only the other allocation on this relay
    # may receive traffic. Do not turn a grant into access to the host LAN.
    turn = f"""listening-ip={ip}
relay-ip={ip}
listening-port=3478
min-port=49160
max-port=49259
realm={ip}
fingerprint
use-auth-secret
static-auth-secret={secret}
no-tls
no-tcp-relay
no-multicast-peers
denied-peer-ip=0.0.0.0-255.255.255.255
denied-peer-ip=::-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
allowed-peer-ip={ip}
user-quota=8
total-quota=64
max-bps=2000000
bps-capacity=16000000
pidfile=/tmp/turn.pid
log-file=stdout
"""
    return issuer, turn


def compose(office_image, turn_image):
    def service(image, uid, volumes, args):
        return dict(image=image, user=f"{uid}:{uid}", network_mode="host",
                    restart="unless-stopped", volumes=volumes, command=args,
                    cap_drop=["ALL"], security_opt=["no-new-privileges:true"],
                    logging={"options": {"max-size": "10m", "max-file": "3"}})

    data = "/var/lib/mesh-talk"
    office = service(office_image, 10001, [f"./data:{data}", "./issuer.json:/issuer.json:ro"], [
        "--keystore", f"{data}/identity.keystore", "--password-file", f"{data}/password",
        "--name", "post-office", "--port", "47479", "--discovery-port", "47478",
        "--lan-announce-port", "47474", "--turn-issuer-config", "/issuer.json",
    ])
    turn = service(turn_image, 10002, ["./turn.conf:/turn.conf:ro"], ["-c", "/turn.conf"])
    turn.update(entrypoint=["turnserver"], read_only=True, tmpfs=["/tmp"])
    return {"services": {"office": office, "turn": turn}}


def check_listeners(ip):
    # Run only after Compose startup. Neither probe needs an account or a secret.
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        try:
            with socket.create_connection((str(ip), 47479), timeout=1):
                pass
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
                client.settimeout(1)
                client.connect((str(ip), 3478))
                transaction = bytes.fromhex("2112a442") + secrets.token_bytes(12)
                client.send(bytes.fromhex("00010000") + transaction)
                reply = client.recv(2048)
                if reply[:2] == bytes.fromhex("0101") and reply[4:20] == transaction:
                    return
        except OSError:
            pass
        time.sleep(0.5)
    raise SystemExit("Office TCP or STUN is unavailable. Inspect compose logs before using this deployment.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ip", required=True, type=ipaddress.IPv4Address)
    parser.add_argument("--device", action="append", required=True)
    parser.add_argument("--office-image", required=True)
    parser.add_argument("--turn-image", required=True)
    parser.add_argument("--directory", type=Path, default=Path("/srv/mesh-talk-turn"))
    parser.add_argument("--prepare-only", action="store_true",
                        help="generate private files for inspection without changing ownership or starting services")
    args = parser.parse_args()
    if not args.ip.is_global or args.ip.is_multicast or args.ip.is_reserved:
        parser.error("use a public IPv4 address assigned directly to the host")
    devices = sorted(set(args.device))
    if not 2 <= len(devices) <= 1024 or any(not re.fullmatch("[0-9a-f]{32}", d) for d in devices):
        parser.error("provide 2 to 1024 distinct full device IDs")
    for image in (args.office_image, args.turn_image):
        if not re.fullmatch(r"[a-z0-9./_-]+@sha256:[a-f0-9]{64}", image):
            parser.error("use verified image references pinned by sha256 digest")
    if not args.prepare_only and (sys.platform != "linux" or os.geteuid() != 0):
        parser.error("installation requires root on Linux")
    if not args.prepare_only:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.bind((str(args.ip), 0))
    root = args.directory.absolute()
    os.umask(0o077)
    try:
        root.mkdir(mode=0o700)
    except FileExistsError:
        parser.error("destination already exists. Use its compose.json to restart without replacing identity")
    data = root / "data"
    data.mkdir()
    issuer, turn = configuration(args.ip, devices, secrets.token_hex(32))
    (root / "issuer.json").write_text(json.dumps(issuer) + "\n")
    (root / "turn.conf").write_text(turn)
    (data / "password").write_text(secrets.token_hex(32) + "\n")
    (root / "compose.json").write_text(json.dumps(compose(args.office_image, args.turn_image), indent=2) + "\n")
    if args.prepare_only:
        print(f"Prepared files in {root}. No services started or ownership changed.")
        return
    for path in (data, data / "password", root / "issuer.json"):
        os.chown(path, 10001, 10001)
    os.chown(root / "turn.conf", 10002, 10002)
    subprocess.run(["docker", "compose", "-f", "compose.json", "up", "-d", "--wait"],
                   cwd=root, check=True)
    check_listeners(args.ip)
    print(f"Services started in {root}. Verify office discovery and a relayed visit before use.")


if __name__ == "__main__":
    main()
