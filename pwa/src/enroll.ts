import { verifyCertificate } from "./envelope.js";
import { gatewayChallenge } from "./recipient.js";
import { loadDevice, saveBinding, savedBinding } from "./device.js";

import { bytes, utf8, join } from "./wire.js";

import type { Binding } from "./device.js";

interface Invitation extends Pick<Binding, "gateway" | "source"> {
  version: number;
  code: string;
  account: number[];
}
// A signed gateway challenge has already succeeded. The gateway deliberately
// does not distinguish a revoked, expired or otherwise invalid invitation.
export class PairingDeclined extends Error {}
export async function enroll(text: string, verified: () => void) {
  const invitation: Invitation = JSON.parse(text);
  const gateway = new URL(invitation.gateway);
  if (gateway.protocol === "http:") throw Error("HTTPS required");
  if (
    invitation.version !== 1 ||
    gateway.protocol !== "https:" ||
    gateway.origin !== invitation.gateway ||
    !/^[a-f0-9]{32}$/.test(invitation.code)
  ) {
    throw new Error("Invalid desktop invitation");
  }
  const account = bytes(invitation.account, 32);
  const prior = await savedBinding();
  if (
    prior &&
    !prior.certificate.account_ed25519_pub.every((v, i) => v === account[i])
  ) {
    throw new Error("This phone is already linked to another account");
  }
  const sourceEd = bytes(invitation.source.ed25519_pub, 32);
  const sourceX = bytes(invitation.source.x25519_pub, 32);
  // Only a random challenge is sent before verifying the invited desktop.
  await gatewayChallenge(invitation);
  verified();
  const code = Uint8Array.from(invitation.code.match(/../g)!, (b) =>
    parseInt(b, 16),
  );
  const device = await loadDevice();
  const ed = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const x = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.exchange.publicKey),
  );
  const peer = await crypto.subtle.importKey(
    "raw",
    sourceX,
    "X25519",
    false,
    [],
  );
  const shared = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X25519", public: peer },
      device.exchange.privateKey,
      256,
    ),
  );
  const hkdf = await crypto.subtle.importKey("raw", shared, "HKDF", false, [
    "deriveBits",
  ]);
  shared.fill(0);
  const info = join(
    utf8("mesh-talk-browser-enroll-v1"),
    account,
    sourceEd,
    sourceX,
    ed,
    x,
  );
  const challenge = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: code, info },
    hkdf,
    256,
  );
  const signature = new Uint8Array(
    await crypto.subtle.sign("Ed25519", device.signing.privateKey, challenge),
  );
  const response = await fetch(new URL("/v1/enroll", gateway), {
    method: "POST",
    redirect: "error",
    credentials: "omit",
    cache: "no-store",
    referrerPolicy: "no-referrer",
    signal: AbortSignal.timeout(15000),
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      device: { ed25519_pub: [...ed], x25519_pub: [...x] },
      signature: Array.from(signature, (b) =>
        b.toString(16).padStart(2, "0"),
      ).join(""),
    }),
  }).catch(() => {
    throw new Error(
      "Could not reach the desktop gateway over HTTPS. Check its address and certificate. For a LAN gateway, join its network and allow local network access. Retry with a fresh invitation.",
    );
  });
  if (response.status >= 500) {
    throw new Error(
      "Gateway confirmation unavailable. Request a fresh invitation and retry.",
    );
  }
  if (!response.ok)
    throw new PairingDeclined("Desktop declined pairing. Request a fresh invitation.");
  const cert: Binding["certificate"] = await response.json();
  if (
    !bytes(cert.account_ed25519_pub, 32).every((v, i) => v === account[i]) ||
    !bytes(cert.device_ed25519_pub, 32).every((v, i) => v === ed[i])
  ) {
    throw new Error(
      "Desktop returned a certificate for a different account or device",
    );
  }
  if (!(await verifyCertificate(account, ed, bytes(cert.signature, 64)))) {
    throw new Error("Account signature verification failed");
  }
  await saveBinding({
    gateway: gateway.origin,
    source: invitation.source,
    certificate: cert,
  });
  // Best effort after explicit pairing. Storage policy cannot undo enrollment.
  void navigator.storage?.persist?.().catch(() => {});
}
