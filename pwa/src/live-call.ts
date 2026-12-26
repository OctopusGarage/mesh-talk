// Foreground devices register separate one-use receive visits. The call owner
// controls consent, microphone acquisition and the lifetime of the connection.
import { federatedMailbox, openMail, wrapMail } from "./mailbox.js";
import {
  liveRequest,
  type Office,
  type SigningDevice,
} from "./office-request.js";
import { hex, join, utf8 } from "./wire.js";
import type { PublicDevice } from "./device.js";

type Kind = "offer" | "answer";
type Session = {
  office: Office;
  device: SigningDevice & { exchange: CryptoKeyPair };
  account: string;
  peer: PublicDevice;
  connection: RTCPeerConnection;
  signal: AbortSignal;
};

export async function liveCall(session: Session) {
  const { office, device, account, peer, connection, signal } = session;
  const box = await federatedMailbox(device, { public: peer });
  const mailbox = hex(box.id);
  const remote = hex(peer.ed25519_pub);
  function active() {
    signal.throwIfAborted();
    if (connection.signalingState === "closed") throw Error("Call ended");
  }
  active();

  let mode: "direct" | "all" | "relay" = "direct";
  let directFallback = false;
  function ready() {
    const sdp = connection.localDescription?.sdp ?? "";
    if (mode !== "direct" && /^a=candidate:.* typ relay(?: |$)/m.test(sdp))
      return true;
    if (mode === "all" && directFallback && /^a=candidate:\S+/m.test(sdp))
      return true;
    return connection.iceGatheringState === "complete";
  }

  // Include a random prefix because wrapMail derives its IV from the first
  // 32 bytes. Bind the description to its direction and one-use visit.
  async function send(kind: Kind, visit: string, reply?: string) {
    active();
    const description = connection.localDescription;
    if (description?.type !== kind || !ready())
      throw Error("Call description not ready");
    if (!/^a=candidate:\S+/m.test(description.sdp))
      throw Error("ICE gathering completed without a media candidate");
    const data = utf8(
      JSON.stringify([
        "mt-call-v1",
        visit,
        kind,
        description.sdp,
        reply ?? null,
      ]),
    );
    if (data.length + 36 > 32768) throw Error("Call description too large");
    const sealed = await wrapMail(
      box,
      join(crypto.getRandomValues(new Uint8Array(32)), data),
    );
    active();
    await liveRequest(
      office,
      device,
      account,
      mailbox,
      remote,
      visit,
      sealed,
      signal,
    );
  }

  async function register(kind: Kind, visit: string, match = false) {
    active();
    let accept!: (data: Uint8Array<ArrayBuffer>) => void;
    const received = new Promise<Uint8Array<ArrayBuffer>>((resolve) => {
      accept = resolve;
    });
    const expires = Date.now() + 20000;
    const deadline = AbortSignal.any([signal, AbortSignal.timeout(20000)]);
    const invitation = await liveRequest(
      office,
      device,
      account,
      mailbox,
      remote,
      visit,
      accept,
      deadline,
      match ? kind : undefined,
    );
    active();
    let used = false;
    async function apply() {
      if (used) throw Error("Call receiver already used");
      used = true;
      active();
      deadline.throwIfAborted();
      let cancel!: () => void;
      const stopped = new Promise<never>((_, reject) => {
        cancel = () => reject(deadline.reason);
        deadline.addEventListener("abort", cancel, { once: true });
      });
      try {
        const sealed = await Promise.race([received, stopped]);
        const plain = await openMail(box, sealed);
        const frame = JSON.parse(
          new TextDecoder("utf-8", { fatal: true }).decode(plain.subarray(32)),
        );
        if (
          !Array.isArray(frame) ||
          frame.length !== 5 ||
          frame[0] !== "mt-call-v1" ||
          frame[1] !== visit ||
          frame[2] !== kind ||
          typeof frame[3] !== "string" ||
          !/^a=candidate:\S+/m.test(frame[3]) ||
          (match && kind === "offer"
            ? typeof frame[4] !== "string" || !/^[a-f0-9]{64}$/.test(frame[4])
            : frame[4] !== null)
        )
          throw Error("Invalid call description");
        active();
        deadline.throwIfAborted();
        // Browser timeout clocks can pause while a page is suspended.
        if (Date.now() >= expires) throw Error("Call receiver expired");
        if (match && frame[3].match(/^m=\S+/gm)?.join() !== "m=audio")
          throw Error("Expected one audio track");
        await connection.setRemoteDescription({ type: kind, sdp: frame[3] });
        return frame[4] as string | null;
      } finally {
        deadline.removeEventListener("abort", cancel);
      }
    }
    return { invitation, apply };
  }
  async function listen(kind: Kind, visit: string) {
    return (await register(kind, visit)).apply;
  }

  async function localDescription() {
    active();
    await connection.setLocalDescription();
    active();
    if (ready()) return;
    await new Promise<void>((resolve, reject) => {
      // A slow secondary interface can keep ICE gathering after a usable
      // relay is present. A mixed route can also use an existing direct path.
      const fallback =
        mode === "all"
          ? setTimeout(() => {
              directFallback = true;
              changed();
            }, 2000)
          : undefined;
      function changed() {
        if (ready() || signal.aborted) {
          clearTimeout(fallback);
          connection.removeEventListener("icecandidate", changed);
          connection.removeEventListener("icegatheringstatechange", changed);
          signal.removeEventListener("abort", changed);
          if (signal.aborted) reject(signal.reason);
          else resolve();
        }
      }
      connection.addEventListener("icecandidate", changed);
      connection.addEventListener("icegatheringstatechange", changed);
      signal.addEventListener("abort", changed);
    });
  }

  // A separate signed request keeps credentials out of reciprocal permits.
  // Apply before any local description so relay-only never gathers host ICE.
  async function configureRelay(policy: "all" | "relay") {
    active();
    const grant = await liveRequest(
      office,
      device,
      account,
      mailbox,
      remote,
      hex(crypto.getRandomValues(new Uint8Array(32))),
      "turn",
      signal,
    );
    active();
    if (!grant || connection.localDescription) throw Error("Relay unavailable");
    connection.setConfiguration({
      iceServers: [JSON.parse(grant)],
      iceTransportPolicy: policy,
    });
    mode = policy;
  }

  // Both devices generate their own receive visit. The answer address
  // travels only inside the encrypted offer. No out-of-band code is needed.
  async function negotiate(caller: boolean, waiting: () => void) {
    const visit = hex(crypto.getRandomValues(new Uint8Array(32)));
    if (caller) {
      connection.addTransceiver("audio", { direction: "sendrecv" });
      const { invitation, apply } = await register("answer", visit, true);
      if (!invitation) throw Error("No listening device");
      await localDescription();
      await send("offer", invitation, visit);
      await apply();
    } else {
      const { apply } = await register("offer", visit, true);
      active();
      waiting();
      const answer = await apply();
      if (!answer) throw Error("Missing answer visit");
      active();
      connection.getTransceivers()[0].direction = "sendrecv";
      await localDescription();
      await send("answer", answer);
    }
    active();
  }
  return { mailbox, send, listen, negotiate, configureRelay };
}
