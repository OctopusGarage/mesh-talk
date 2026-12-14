// @vitest-environment jsdom
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { ForumBody } from "./ForumBody";
import { packForumBody, prefix, unpackForumBody } from "./forumContent";
import { forumImageSize } from "./forumImageSize";

it("preserves legacy text and builds only signed local image sources", () => {
  const text =
    "# Title\n> quote\n- **strong**\n```\n<script>\n```\n[unsafe](javascript:alert)\n![external](https://example.org/tracker)\n<img src='https://example.org'>\n*em*\n[site](https://example.org)";
  const legacy = renderToStaticMarkup(createElement(ForumBody, { body: text }));
  expect(legacy).not.toContain("<h2");
  expect(legacy).toContain("# Title");
  const img = { digest: "a".repeat(64), bytes: 2, data: "YWQ=" };
  const packed = packForumBody(
    text +
      `\n![local](mesh-image:${img.digest})\n![duplicate](mesh-image:${img.digest})`,
    true,
    [img],
  );
  const div = document.createElement("div");
  div.innerHTML = renderToStaticMarkup(
    createElement(ForumBody, {
      body: packed.body,
      markdown: true,
      images: packed.data,
    }),
  );
  expect(
    renderToStaticMarkup(createElement(ForumBody, { body: packed.body })),
  ).toContain("mesh-forum-markdown");
  expect(div.querySelectorAll("img")).toHaveLength(1);
  expect(div.querySelector("img")?.getAttribute("src")).toBe(
    "data:image/jpeg;base64,YWQ=",
  );
  for (const sel of [
    "h2",
    "blockquote",
    "ul li strong",
    "pre code",
    "em",
    "button",
  ])
    expect(div.querySelector(sel)).toBeTruthy();
  expect(div.querySelectorAll("script,iframe,a")).toHaveLength(0);
  expect(unpackForumBody(packed.body, packed.data, true).images).toEqual([img]);
  expect(packForumBody("# Removed", true, [img]).data).toEqual([]);
  expect(unpackForumBody(prefix + "bad\n\n# Title").markdown).toBe(false);
});

it("reads dimensions before decoding local files and rejects truncated headers", () => {
  const bytes = new Uint8Array(32);
  bytes.set([137, 80, 78, 71, 13, 10, 26, 10], 0);
  bytes.set([73, 72, 68, 82], 12);
  new DataView(bytes.buffer).setUint32(16, 4096);
  new DataView(bytes.buffer).setUint32(20, 2048);
  expect(forumImageSize(bytes)).toEqual([4096, 2048]);
  expect(forumImageSize(bytes.slice(0, 10))).toBeNull();
  bytes.fill(0);
  bytes.set([255, 216, 255, 224, 255, 255]);
  expect(forumImageSize(bytes)).toBeNull();
});
