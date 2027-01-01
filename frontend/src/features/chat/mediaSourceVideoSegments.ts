// WebKit media decoders receive complete fragments. Repackage encoded packets
// without decoding, transcoding, opening a listener or materializing the file.
import {
  CustomSource,
  EncodedAudioPacketSource,
  EncodedPacketSink,
  EncodedVideoPacketSource,
  Input,
  MP4,
  Mp4OutputFormat,
  NullTarget,
  Output,
  QTFF,
  WEBM,
  WebMOutputFormat,
} from "mediabunny";
import { chat } from "@/lib/api";

const MiB = 1024 * 1024;
export class RangeUnavailable extends Error {}

// The parser requests 64 KiB pages. Adjacent pages can otherwise each
// fetch and authenticate the same 48 KiB network chunk.
const CHUNK = 48 * 1024;
type Recovery = {
  opening?: boolean;
  retry(failures: number): Promise<boolean>;
};

export function videoRangeReader(
  token: string,
  size: number,
  signal: AbortSignal,
  recovery?: () => Recovery | undefined,
  generation?: () => number,
) {
  let tail: { owner: Recovery; start: number; bytes: Uint8Array } | undefined;
  signal.addEventListener(
    "abort",
    () => {
      tail = undefined;
    },
    { once: true },
  );
  return async (start: number, end: number) => {
    signal.throwIfAborted();
    if (end - start > 4 * MiB) throw Error("Oversized media sample");
    const owner = recovery?.();
    const started = generation?.();
    const bytes = new Uint8Array(end - start);
    let offset = start;
    // Never satisfy a request solely from the tail. Even a contiguous
    // read needs a fresh authorized response for this reader.
    if (
      tail &&
      tail.owner === owner &&
      tail.start === start &&
      tail.bytes.length < bytes.length
    ) {
      bytes.set(tail.bytes);
      offset += tail.bytes.length;
    }
    tail = undefined;
    const limit =
      owner && !owner.opening && bytes.length >= CHUNK
        ? Math.min(size, Math.ceil(end / CHUNK) * CHUNK)
        : end;
    let failures = 0;
    while (offset < end) {
      signal.throwIfAborted();
      if (generation?.() !== started) throw new RangeUnavailable();
      const length = Math.min(256 * 1024, limit - offset);
      let part: ArrayBuffer;
      try {
        part = await chat.readVideoRange(token, offset, length);
      } catch {
        signal.throwIfAborted();
        if (
          owner &&
          owner === recovery?.() &&
          (await owner.retry(failures++)) &&
          owner === recovery?.()
        )
          continue;
        throw new RangeUnavailable();
      }
      signal.throwIfAborted();
      if (!part.byteLength || part.byteLength > length)
        throw new RangeUnavailable();
      failures = 0;
      const used = Math.min(part.byteLength, end - offset);
      bytes.set(new Uint8Array(part, 0, used), offset - start);
      offset += used;
      if (used < part.byteLength && owner && owner === recovery?.()) {
        tail = { owner, start: end, bytes: new Uint8Array(part.slice(used)) };
      }
    }
    return bytes;
  };
}

export function videoInput(
  token: string,
  size: number,
  signal: AbortSignal,
  recovery?: () => Recovery | undefined,
  generation?: () => number,
) {
  return new Input({
    formats: [MP4, QTFF, WEBM],
    source: new CustomSource({
      getSize: () => size,
      maxCacheSize: MiB - CHUNK,
      prefetchProfile: "fileSystem",
      // No pending consumer means a speculative prefetch failed. A later
      // packet that needs the bytes will issue its own demand read.
      handleUnhandledError(error) {
        if (!signal.aborted && !(error instanceof RangeUnavailable))
          throw error;
      },
      read: videoRangeReader(token, size, signal, recovery, generation),
    }),
  });
}

export async function describeVideo(input: Input) {
  const video = await input.getPrimaryVideoTrack();
  const audio = await input.getPrimaryAudioTrack();
  const duration = await input.getDurationFromMetadata();
  if (!video || !duration || !Number.isFinite(duration) || duration <= 0)
    throw Error("Missing video metadata");
  const webm = (await input.getFormat()) === WEBM;
  const codecs = [await video.getCodecParameterString()];
  if (audio) codecs.push(await audio.getCodecParameterString());
  const mime = `video/${webm ? "webm" : "mp4"}; codecs="${codecs.join(",")}"`;
  return { video, audio, duration, webm, mime };
}

export async function* videoSegments(
  { video, audio, webm }: Awaited<ReturnType<typeof describeVideo>>,
  start: number,
  current: () => boolean,
) {
  const chunks: Uint8Array[] = [];
  const push = (data: Uint8Array) => {
    chunks.push(data);
  };
  const format = webm
    ? new WebMOutputFormat({
        appendOnly: true,
        minimumClusterDuration: 0.5,
        onEbmlHeader: push,
        onSegmentHeader: push,
        onCluster: push,
      })
    : new Mp4OutputFormat({
        fastStart: "fragmented",
        minimumFragmentDuration: 0.5,
        onFtyp: push,
        onMoov: push,
        onMoof: push,
        onMdat: push,
      });
  const output = new Output({ format, target: new NullTarget() });
  const videoCodec = await video.getCodec();
  const audioCodec = await audio?.getCodec();
  if (!videoCodec || (audio && !audioCodec)) throw Error("Unsupported tracks");
  const picture = new EncodedVideoPacketSource(videoCodec);
  const sound = audioCodec && new EncodedAudioPacketSource(audioCodec);
  output.addVideoTrack(picture);
  if (sound) output.addAudioTrack(sound);
  const frames = new EncodedPacketSink(video);
  const samples = audio && new EncodedPacketSink(audio);
  const videoConfig = await video.getDecoderConfig();
  const audioConfig = await audio?.getDecoderConfig();
  let frame =
    (start > 0 && (await frames.getKeyPacket(start))) ||
    (await frames.getFirstPacket());
  if (!frame) throw Error("Missing key frame");
  let sample =
    samples &&
    ((start > 0 && (await samples.getPacket(frame.timestamp))) ||
      (await samples.getFirstPacket()));
  await output.start();
  try {
    let pending = 0;
    let packets = 0;
    while (current() && (frame || sample)) {
      // Bound demuxed data even when the next key frame is missing.
      const audioPacket =
        sample && (!frame || sample.timestamp < frame.timestamp)
          ? sample
          : null;
      pending += audioPacket?.byteLength ?? frame?.byteLength ?? 0;
      if (pending > 8 * MiB || ++packets > 4096)
        throw Error("Oversized video fragment");
      if (audioPacket && samples && sound) {
        await sound.add(audioPacket, {
          decoderConfig: audioConfig ?? undefined,
        });
        sample = await samples.getNextPacket(audioPacket);
        if (!sample) sound.close();
      } else if (frame) {
        await picture.add(frame, { decoderConfig: videoConfig ?? undefined });
        frame = await frames.getNextPacket(frame);
        if (!frame) picture.close();
      }
      if (chunks.length) {
        pending = 0;
        packets = 0;
        yield chunks.splice(0);
      }
    }
    if (current()) {
      await output.finalize();
      if (chunks.length) yield chunks;
    }
  } finally {
    if (output.state !== "finalized") await output.cancel();
  }
}
