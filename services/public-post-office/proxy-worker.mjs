// The VPC service fixes the destination. Never accept a URL from the browser.
const posts = new Set(["identity", "challenge", "read", "deposit", "watch", "directory", "presence"]);
const sockets = new Set(["events", "device-events"]);

export default {
  async fetch(request, env) {
    const { pathname, search } = new URL(request.url);
    if (request.method === "GET" && pathname === "/" && !search && !request.headers.has("upgrade"))
      return new Response(
        "Mesh Talk post office. Add this address in Connection settings and verify the office key. Only approved accounts can connect.\n",
        { headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" } },
      );
    const action = /^\/v1\/([a-z-]+)$/.exec(pathname)?.[1];
    const upgrade = request.headers.get("upgrade")?.toLowerCase();
    const socket = request.method === "GET" && sockets.has(action) && upgrade === "websocket";
    const post = !upgrade && posts.has(action) && ["POST", "OPTIONS"].includes(request.method);
    if (search || !(post || socket)) return new Response(null, { status: 404 });
    const headers = new Headers();
    for (const name of ["origin", "content-type", "access-control-request-method",
      "access-control-request-headers", "upgrade", "connection", "sec-websocket-key",
      "sec-websocket-version", "sec-websocket-protocol"]) {
      if (request.headers.has(name)) headers.set(name, request.headers.get(name));
    }
    if (Number(request.headers.get("content-length")) > 131072)
      return new Response(null, { status: 413 });
    try {
      const response = await env.MINI.fetch("http://localhost" + pathname, {
        method: request.method, headers, body: request.body, redirect: "manual",
      });
      if (response.status === 101) return response;
      const result = new Response(response.body, response);
      result.headers.set("Cache-Control", "no-store");
      return result;
    } catch {
      return new Response(null, { status: 502 });
    }
  },
};
