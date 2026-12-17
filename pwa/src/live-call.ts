// A foreground call owner supplies a consenting peer, a fresh shared visit
// for each direction and a connection with its local tracks already attached.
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

  // Include a random prefix because wrapMail derives its IV from the first
  // 32 bytes. Bind the description to its direction and one-use visit.
  async function send(kind: Kind, visit: string) {
    active();
    const description = connection.localDescription;
    if (
      description?.type !== kind ||
      connection.iceGatheringState !== "complete"
    )
      throw Error("Call description not ready");
    const data = utf8(
      JSON.stringify(["mt-call-v1", visit, kind, description.sdp]),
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

  async function listen(kind: Kind, visit: string) {
    active();
    let accept!: (data: Uint8Array<ArrayBuffer>) => void;
    const received = new Promise<Uint8Array<ArrayBuffer>>((resolve) => {
      accept = resolve;
    });
    const expires = Date.now() + 20000;
    const deadline = AbortSignal.any([signal, AbortSignal.timeout(20000)]);
    await liveRequest(
      office,
      device,
      account,
      mailbox,
      remote,
      visit,
      accept,
      deadline,
    );
    active();
    let used = false;
    return async () => {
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
          frame.length !== 4 ||
          frame[0] !== "mt-call-v1" ||
          frame[1] !== visit ||
          frame[2] !== kind ||
          typeof frame[3] !== "string"
        )
          throw Error("Invalid call description");
        active();
        deadline.throwIfAborted();
        // Browser timeout clocks can pause while a page is suspended.
        if (Date.now() >= expires) throw Error("Call receiver expired");
        await connection.setRemoteDescription({ type: kind, sdp: frame[3] });
      } finally {
        deadline.removeEventListener("abort", cancel);
      }
    };
  }
  return { mailbox, send, listen };
}
