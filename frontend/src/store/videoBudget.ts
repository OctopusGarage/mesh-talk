// Keep a single writer per sender across temporary disconnects and track swaps.
// Read a fresh transaction for each change, preserving negotiated encoding IDs,
// scaling, priority and any limits set before congestion.
type Caps = Pick<RTCRtpEncodingParameters, "maxBitrate" | "maxFramerate">;
type Writer = {
  desired?: number;
  applied?: number;
  original?: Caps[];
  running: boolean;
};
const writers = new WeakMap<RTCRtpSender, Writer>();

async function apply(
  sender: RTCRtpSender,
  writer: Writer,
  retryRestore = true,
): Promise<void> {
  if (writer.running) return;
  writer.running = true;
  try {
    while (writer.desired !== writer.applied) {
      const rate = writer.desired;
      const parameters = sender.getParameters();
      const encodings = parameters.encodings;
      if (!encodings?.length) return;
      const original =
        writer.original ??
        encodings.map(({ maxBitrate, maxFramerate }) => ({
          maxBitrate,
          maxFramerate,
        }));
      if (original.length !== encodings.length) return;
      for (const [index, encoding] of encodings.entries()) {
        const caps = original[index];
        if (rate === undefined) {
          if (caps.maxBitrate === undefined) delete encoding.maxBitrate;
          else encoding.maxBitrate = caps.maxBitrate;
          if (caps.maxFramerate === undefined) delete encoding.maxFramerate;
          else encoding.maxFramerate = caps.maxFramerate;
        } else {
          encoding.maxBitrate = Math.min(
            caps.maxBitrate ?? Infinity,
            Math.floor(rate / encodings.length),
          );
          encoding.maxFramerate = Math.min(
            caps.maxFramerate ?? Infinity,
            rate <= 200000 ? 8 : 15,
          );
        }
      }
      await sender.setParameters(parameters);
      writer.applied = rate;
      writer.original = rate === undefined ? undefined : original;
    }
  } catch {
    // A failed in-flight change may have overtaken teardown. Recovery
    // has no next pressure sample, so allow one fresh transaction.
    if (retryRestore && writer.desired === undefined && writer.original) {
      writer.running = false;
      return await apply(sender, writer, false);
    }
  } finally {
    writer.running = false;
  }
}

export function videoBudget(pc?: RTCPeerConnection) {
  let active: RTCRtpSender[] = [];
  function update(sender: RTCRtpSender, rate?: number) {
    const writer: Writer = writers.get(sender) ?? { running: false };
    writers.set(sender, writer);
    writer.desired = rate;
    void apply(sender, writer);
  }
  return (rate?: number) => {
    const next =
      rate && pc?.getSenders
        ? pc
            .getSenders()
            .filter(
              (sender) =>
                sender.track?.kind === "video" &&
                typeof sender.setParameters === "function",
            )
        : [];
    for (const sender of active) if (!next.includes(sender)) update(sender);
    if (rate !== undefined)
      for (const sender of next) update(sender, Math.floor(rate / next.length));
    active = next;
  };
}
