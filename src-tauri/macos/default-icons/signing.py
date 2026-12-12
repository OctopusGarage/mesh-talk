"""Sign nested code with the same identity inputs as the Tauri macOS bundler."""
import base64
from contextlib import contextmanager
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile


def private_command(*args):
    # Security command argv can contain certificate/keychain passwords. Never
    # forward its argv, output or exception to build logs.
    try:
        result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError("Nested macOS signing credential operation failed") from None
    if result.returncode:
        raise RuntimeError("Nested macOS signing credential operation failed")
    return result.stdout.decode()


@contextmanager
def signer(config):
    identity = os.environ.get("APPLE_SIGNING_IDENTITY", config.get("signingIdentity", "-"))
    certificate = os.environ.get("APPLE_CERTIFICATE")
    password = os.environ.get("APPLE_CERTIFICATE_PASSWORD")
    if certificate is None and password is None:
        if not identity:
            raise ValueError("macOS icon bundles require an explicit signing identity")
        yield ["/usr/bin/codesign", "--force", "--sign", identity]
        return
    if certificate is None or password is None:
        raise ValueError("Both macOS certificate inputs are required")
    with tempfile.TemporaryDirectory(prefix="mesh-icon-sign-") as temporary:
        work = Path(temporary)
        cert = work / "certificate.p12"
        try:
            cert.write_bytes(base64.b64decode(certificate, validate=True))
        except ValueError:
            raise ValueError("Invalid macOS signing certificate encoding") from None
        cert.chmod(0o600)
        keychain = work / "signing.keychain-db"
        key = secrets.token_hex(24)
        created = False
        try:
            private_command("security", "create-keychain", "-p", key, str(keychain))
            created = True
            private_command("security", "unlock-keychain", "-p", key, str(keychain))
            private_command("security", "import", str(cert), "-k", str(keychain), "-P", password,
                            "-T", "/usr/bin/codesign")
            private_command("security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:",
                            "-s", "-k", key, str(keychain))
            candidates = re.findall(r'([A-Fa-f0-9]{40}) "([^"]+)"',
                                    private_command("security", "find-identity", "-v", "-p", "codesigning", str(keychain)))
            matches = [(fingerprint, name) for fingerprint, name in candidates
                       if not identity or identity == fingerprint or identity in name]
            if len(matches) != 1:
                raise ValueError("macOS certificate must match one configured signing identity")
            yield ["/usr/bin/codesign", "--force", "--sign", matches[0][0], "--keychain", str(keychain)]
        finally:
            if created or keychain.exists():
                private_command("security", "delete-keychain", str(keychain))
