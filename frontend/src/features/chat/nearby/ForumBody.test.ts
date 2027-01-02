// @vitest-environment jsdom
import {
  postSummary,
  postTags,
  titledText,
  splitPostTitle,
} from "./postPresentation";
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

it("presents clipped signed image tokens without exposing their name or digest", () => {
  const token =
    "![IMG_9366-LABALI-acrylic.png](mesh-image:" + "a".repeat(64) + ")";
  for (let end = 2; end <= token.length; end++) {
    expect(postSummary("hello !  " + token.slice(0, end))).toEqual({
      title: "hello !",
      excerpt: "",
      image: true,
    });
  }
  expect(postSummary("# Spring\n\n**New leaves**\n" + token)).toEqual({
    title: "Spring",
    excerpt: "New leaves",
    image: true,
  });
  expect(postSummary(token).title).toBe("");
});

it("keeps at most three distinct preview tags and hides only displayed chips", () => {
  const preview = "#港口\n#港口\t#航线-2 #图_3 #four end#港口";
  const chips = postTags(preview);
  expect(chips).toEqual(["#港口", "#航线-2", "#图_3"]);
  expect(postSummary(preview, chips)).toMatchObject({
    title: "#港口",
    excerpt: "#four end#港口",
  });
  expect(postSummary(preview).excerpt).toBe(
    "#港口\t#航线-2 #图_3 #four end#港口",
  );
});

it("respects Unicode tag boundaries without stripping text beside a chip", () => {
  const longest = "#" + "𠮷".repeat(24);
  expect(postTags("no tags here")).toEqual([]);
  expect(postTags("x#tag (#tag) " + longest + "界")).toEqual([]);
  expect(postTags(longest + " #ok")).toEqual([longest, "#ok"]);
  expect(postSummary("Title\nleft #ok, right", ["#ok"]).excerpt).toBe(
    "left , right",
  );
});

it("round trips optional titles through editing in both post formats", () => {
  for (const markdown of [true, false]) {
    const body = titledText(
      "A body with *literal characters*",
      "春天",
      markdown,
    );
    expect(splitPostTitle(body, markdown)).toEqual({
      title: "春天",
      text: "A body with *literal characters*",
    });
    expect(titledText("Original", "", markdown)).toBe("Original");
  }
});

it("preserves ordered and unordered Markdown boundaries and renders inline code and underscore emphasis", () => {
  const packed = packForumBody(
    "1. First\n2. `code`\n- _note_\n[invalid](relative)",
    true,
    [],
  );
  const div = document.createElement("div");
  div.innerHTML = renderToStaticMarkup(
    createElement(ForumBody, { body: packed.body, markdown: true }),
  );
  expect(div.querySelectorAll("ol li")).toHaveLength(2);
  expect(div.querySelector("ol code")?.textContent).toBe("code");
  expect(div.querySelector("ul em")?.textContent).toBe("note");
  expect(div.querySelector("button")).toBeNull();
});

it("rejects incomplete, excessive and oversized manifests without discarding legacy text", () => {
  const digest = "a".repeat(64);
  for (const manifest of [
    "bad",
    digest + " 196609\n\nbody",
    Array(3)
      .fill(digest + " 2")
      .join("\n") + "\n\nbody",
  ]) {
    const body = prefix + manifest;
    expect(unpackForumBody(body, [], true)).toEqual({
      text: body,
      markdown: false,
      images: [],
    });
  }
});
