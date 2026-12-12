import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import "@/lib/i18n";

const { avatars } = vi.hoisted(() => ({
  avatars: { "peer-account": "data:image/png;base64,AAAA" } as Record<
    string,
    string
  >,
}));

vi.mock("@/store/avatars", () => ({
  useAvatar: (id: string) => avatars[id],
}));

import { PeerRow } from "./DiagnosticsDialog";

it("shows a discovered peer's account avatar in Diagnostics", () => {
  const html = renderToStaticMarkup(
    createElement(PeerRow, {
      p: {
        user_id: "peer-device",
        account_id: "peer-account",
        name: "Alice",
        ip: "127.0.0.1",
        tcp_port: 47474,
        post_office: false,
        last_seen_secs: 0,
      },
    }),
  );

  expect(html).toContain("Alice");
  expect(html).toContain('src="data:image/png;base64,AAAA"');
});

it("labels a post-office proxy address as a gateway route", () => {
  const html = renderToStaticMarkup(
    createElement(PeerRow, {
      p: {
        user_id: "relay-device",
        account_id: "relay-account",
        name: "mac2015-post-office",
        ip: "192.168.3.16",
        tcp_port: 47476,
        post_office: true,
        via_gateway: true,
        last_seen_secs: 0,
      },
    }),
  );
  expect(html).toContain("via gateway");
  expect(html).toContain("192.168.3.16:47476");
});

const relay = {
  user_id: "relay-device",
  account_id: "relay-account",
  name: "Post office",
  ip: "127.0.0.1",
  tcp_port: 47475,
  post_office: true,
  last_seen_secs: 0,
};

it("uses stable postal emblems for infrastructure, while people retain identity glyphs", () => {
  const render = (account_id: string, post_office = true) =>
    renderToStaticMarkup(
      createElement(PeerRow, { p: { ...relay, account_id, post_office } }),
    );
  const variants = ["a", "b", "c", "d"].map((id) => {
    const html = render(id);
    expect(html).toBe(render(id));
    expect(html).toContain('width="28"');
    return html.match(/data-post-office-avatar="([^"]+)"/)?.[1];
  });
  expect(variants).not.toContain(undefined);
  expect(new Set(variants).size).toBe(4);
  expect(render("a", false)).not.toContain("data-post-office-avatar");
});

it("preserves a post office's custom avatar", () => {
  const html = renderToStaticMarkup(
    createElement(PeerRow, {
      p: { ...relay, account_id: "peer-account" },
    }),
  );
  expect(html).toContain('src="data:image/png;base64,AAAA"');
  expect(html).not.toContain("data-post-office-avatar");
});

it("separates scheduled and authenticated paths without inventing a proxy endpoint", () => {
  const html = renderToStaticMarkup(
    createElement(PeerRow, {
      p: {
        ...relay,
        relay: {
          delivery_backoff: true,
          routes: [
            {
              endpoint: "127.0.0.1:47475",
              gateway: false,
              cost_basis: false,
              cost_ms: null,
              authenticated_secs: null,
            },
            {
              endpoint: "172.21.96.1:47476",
              gateway: true,
              cost_basis: true,
              cost_ms: 23,
              authenticated_secs: 0,
            },
          ],
          directory: {
            requested: "127.0.0.1:47475",
            age_secs: 1,
            failure: null,
            failures: 0,
            retry_secs: 0,
            reply_endpoint: "172.21.96.1:47476",
            reply_age_secs: 1,
            ignored_gateway: "mac-mini-post-office",
          },
        },
      },
    }),
  );
  expect(html).toContain("Route details");
  expect(html).toContain("Last directory reply");
  expect(html).toContain("172.21.96.1:47476");
  expect(html).toContain("Estimated cost 23 ms");
  expect(html).toContain("Delivery retry deferred");
  expect(html).toContain("mac-mini-post-office");
  expect(html).toContain("no verified host");
  expect(html).not.toContain("172.21.96.1:47477");
});

it("shows directory failure and retry independently from delivery", () => {
  const html = renderToStaticMarkup(
    createElement(PeerRow, {
      p: {
        ...relay,
        relay: {
          routes: [],
          delivery_backoff: false,
          directory: {
            requested: "127.0.0.1:47475",
            age_secs: 2,
            failure: "invalid",
            failures: 3,
            retry_secs: 7,
            reply_endpoint: null,
            reply_age_secs: null,
            ignored_gateway: null,
          },
        },
      },
    }),
  );
  expect(html).toContain("Invalid directory reply");
  expect(html).toContain("Retry in 7 s");
  expect(html).not.toContain("Last directory reply");
  expect(html).not.toContain("Delivery retry deferred");
});

it("labels mailbox addresses and keeps zero discovery hops distinct from unknown", () => {
  const render = (hops: number | null) =>
    renderToStaticMarkup(
      createElement(PeerRow, {
        p: {
          ...relay,
          post_office: false,
          ip: "::1",
          via_office: true,
          origin_hops: hops,
        },
      }),
    );
  expect(render(0)).toContain("Introduced by post office");
  expect(render(0)).toContain("Discovery hops 0");
  expect(render(0)).toContain("[::1]:47475");
  expect(render(null)).not.toContain("Discovery hops");
});
