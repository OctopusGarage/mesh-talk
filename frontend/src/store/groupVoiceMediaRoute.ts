// The optional candidate is the other participant's interface on the carrier.
// ICE nomination and the endpoint DTLS fingerprint still belong to WebRTC.
export interface MemberMediaAddress {
  address: string;
  port: number;
}

export function memberMediaAddress(
  address: unknown,
  port: unknown,
): MemberMediaAddress | null {
  if (
    typeof address !== "string" ||
    typeof port !== "number" ||
    !Number.isInteger(port) ||
    port < 1 ||
    port > 65535
  )
    return null;
  if (!/^[0-9a-f:.]{2,45}$/i.test(address)) return null;
  try {
    const literal = address.includes(":") ? "[" + address + "]" : address;
    const url = new URL("http://" + literal);
    if (url.hostname.toLowerCase() !== literal.toLowerCase()) return null;
  } catch {
    return null;
  }
  return { address, port };
}

export function meetingIceCredential(sdp: string) {
  const username = /^a=ice-ufrag:([a-z0-9+/]{4,256})\r?$/im.exec(sdp)?.[1];
  const password = /^a=ice-pwd:([a-z0-9+/]{22,256})\r?$/im.exec(sdp)?.[1];
  return username && password ? { username, password } : null;
}

export function addMemberMediaCandidate(
  sdp: string,
  path: MemberMediaAddress,
  index: number,
) {
  const candidate = `a=candidate:meshmember${index} 1 udp ${65535 - index * 256} ${path.address} ${path.port} typ relay raddr ${path.address.includes(":") ? "::" : "0.0.0.0"} rport 0`;
  const lines = sdp.trimEnd().split(/\r?\n/);
  const end = lines.indexOf("a=end-of-candidates");
  lines.splice(end < 0 ? lines.length : end, 0, candidate);
  return lines.join("\r\n") + "\r\n";
}
