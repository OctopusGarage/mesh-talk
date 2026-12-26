// Browser fetch hides DNS, TLS and cross-origin policy failures behind a
// network error. Only a readable HTTP response establishes reachability.
export class ConnectionProblem extends Error {
  constructor(origin, status = 0) {
    super(status ? "Gateway responded over HTTPS" : "Cannot verify HTTPS");
    this.origin = origin;
    this.status = status;
  }
}

export async function contact(url, options) {
  try {
    return await fetch(url, options);
  } catch {
    throw new ConnectionProblem(url.origin);
  }
}

// A login page or a proxy error can return 200 without speaking Mesh Talk.
export async function identityReply(response) {
  if (!response.ok)
    throw new ConnectionProblem(new URL(response.url).origin, response.status);
  const reply = await response.json().catch(() => null);
  if (
    typeof reply?.signature !== "string" ||
    !/^[0-9a-f]{128}$/i.test(reply.signature)
  )
    throw new ConnectionProblem(new URL(response.url).origin, response.status);
  return reply;
}
