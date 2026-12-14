// No signaling server. Both QR codes carry only ephemeral ICE/DTLS parameters.
// The URL fragment is removed by the phone before it opens its camera.
export const PAIR_MS = 120_000;
export const IDLE_MS = 600_000;
export const PHONE_SITE = "https://octopusgarage.github.io/mesh-talk/capture/";
const encoder = new TextEncoder();
function encode(bytes: Uint8Array) {
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}
function decode(value: string) {
  if (!/^[\w-]{1,1800}$/.test(value)) throw Error("Invalid code");
  return Uint8Array.from(
    atob(value.replace(/-/g, "+").replace(/_/g, "/")),
    (c) => c.charCodeAt(0),
  );
}
export function newSecret() {
  return encode(crypto.getRandomValues(new Uint8Array(32)));
}
async function key(secret: string) {
  if (secret.length !== 43) throw Error("Invalid key");
  return crypto.subtle.importKey(
    "raw",
    decode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"],
  );
}
export async function signAnswer(secret: string, answer: string) {
  const tag = await crypto.subtle.sign(
    "HMAC",
    await key(secret),
    encoder.encode(answer),
  );
  return "MT1." + encode(new Uint8Array(tag)) + "." + answer;
}
export async function verifyAnswer(secret: string, value: string) {
  const [version, tag, answer, extra] = value.split(".");
  if (
    extra !== undefined ||
    version !== "MT1" ||
    !answer ||
    value.length > 1900 ||
    !(await crypto.subtle.verify(
      "HMAC",
      await key(secret),
      decode(tag),
      encoder.encode(answer),
    ))
  )
    throw Error("Wrong pairing");
  return unpack(answer);
}
export async function unpack(value: string) {
  const reader = new Blob([decode(value)])
    .stream()
    .pipeThrough(new DecompressionStream("deflate"))
    .getReader();
  const decoder = new TextDecoder();
  let sdp = "";
  try {
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      sdp += decoder.decode(chunk.value, { stream: true });
      if (sdp.length > 12000) throw Error("Too large");
    }
  } finally {
    await reader.cancel();
  }
  sdp += decoder.decode();
  if (
    !sdp.startsWith("v=0\r\n") ||
    sdp.match(/^m=.*$/gm)?.length !== 1 ||
    !/^m=application .*webrtc-datachannel/m.test(sdp) ||
    !/^a=candidate:/m.test(sdp) ||
    /^a=candidate:.* typ (?!host\b)/m.test(sdp)
  )
    throw Error("Invalid session");
  return sdp;
}
export async function describe(
  pc: RTCPeerConnection,
  description: RTCSessionDescriptionInit,
  signal: AbortSignal,
) {
  await pc.setLocalDescription(description);
  if (pc.iceGatheringState !== "complete")
    await new Promise<void>((resolve, reject) => {
      const done = () => {
        clearTimeout(deadline);
        signal.removeEventListener("abort", done);
        pc.removeEventListener("icegatheringstatechange", change);
        if (signal.aborted) reject(Error("Closed"));
        else resolve();
      };
      const change = () => {
        if (pc.iceGatheringState === "complete") done();
      };
      const deadline = setTimeout(done, 5000);
      pc.addEventListener("icegatheringstatechange", change);
      signal.addEventListener("abort", done);
      if (signal.aborted) done();
    });
  const sdp = pc.localDescription?.sdp;
  if (signal.aborted || !sdp || !/^a=candidate:/m.test(sdp))
    throw Error("No local route");
  const stream = new Blob([sdp])
    .stream()
    .pipeThrough(new CompressionStream("deflate"));
  const code = encode(new Uint8Array(await new Response(stream).arrayBuffer()));
  if (code.length > 1800) throw Error("Too many interfaces");
  return code;
}
