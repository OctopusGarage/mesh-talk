import { it, expect, vi } from "vitest";
import { CHUNK, WINDOW, PHOTO_BYTES, receiver } from "./transfer";
import {
  newSecret,
  signAnswer,
  verifyAnswer,
  describe as gather,
  unpack,
} from "./pairing";

const jpg = Uint8Array.of(255, 216, 255, 217);
const header = (id = 1, size = 4, format = "jpg") =>
  JSON.stringify({ id, size, format });
it("checks the one-time key and rejects modified answers, non-data media and relay candidates", async () => {
  const key = newSecret();
  const encode = (sdp: string) =>
    gather(
      {
        setLocalDescription: async () => {},
        iceGatheringState: "complete",
        localDescription: { sdp },
      } as unknown as RTCPeerConnection,
      { type: "offer" },
      new AbortController().signal,
    );
  const sdp =
    "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=candidate:1 1 UDP 1 127.0.0.1 1 typ host\r\n";
  const data = await encode(sdp);
  const answer = await signAnswer(key, data);
  expect(await verifyAnswer(key, answer)).toBe(sdp);
  await expect(verifyAnswer(newSecret(), answer)).rejects.toThrow();
  await expect(verifyAnswer(key, answer + "x")).rejects.toThrow();
  for (const invalid of [
    sdp + "m=audio 0\r\n",
    sdp.replace("typ host", "typ relay"),
  ])
    await expect(unpack(await encode(invalid))).rejects.toThrow();
});
it("grants a bounded window and hands off exactly once despite replay", async () => {
  const reply = vi.fn(),
    accept = vi.fn().mockResolvedValue(true);
  const read = receiver(true, accept, reply, () => true);
  const file = new Uint8Array(WINDOW + 3);
  file.set([0x1a, 0x45, 0xdf, 0xa3]);
  await read(header(1, file.length, "webm"));
  for (let i = 0; i < WINDOW; i += CHUNK)
    await read(file.slice(i, i + CHUNK).buffer);
  expect(reply).toHaveBeenLastCalledWith("more:" + WINDOW);
  expect(accept).not.toHaveBeenCalled();
  await read(file.slice(WINDOW).buffer);
  expect(reply).toHaveBeenLastCalledWith("queued:1");
  await expect(read(header())).rejects.toThrow();
  expect(accept).toHaveBeenCalledOnce();
  await read(header(2));
  await read(jpg.buffer);
  expect(reply).toHaveBeenLastCalledWith("queued:2");
});
it("rejects protected video, oversized photos, unexpected chunks, retired sessions and mislabeled data", async () => {
  const accept = vi.fn();
  let live = true;
  const read = receiver(false, accept, vi.fn(), () => live);
  for (const msg of [
    header(1, 4, "mp4"),
    header(1, PHOTO_BYTES + 1),
    header(1, -1),
    header(1, 4, "png"),
    jpg.buffer,
  ])
    await expect(read(msg)).rejects.toThrow();
  await read(header());
  await expect(read(new ArrayBuffer(4))).rejects.toThrow();
  live = false;
  await expect(read(header())).rejects.toThrow();
  expect(accept).not.toHaveBeenCalled();
});
it("rejects an overlapping send and drops late acknowledgements", async () => {
  let finish!: (result: boolean) => void;
  let live = true;
  const reply = vi.fn();
  const read = receiver(
    true,
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
    reply,
    () => live,
  );
  await read(header());
  const submitting = read(jpg.buffer);
  await expect(read(header(2))).rejects.toThrow();
  live = false;
  finish(true);
  await submitting;
  expect(reply.mock.calls).toEqual([["ready:1"]]);
});
