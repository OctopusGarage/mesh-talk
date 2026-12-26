import { openUrl } from "@tauri-apps/plugin-opener";
import { describe, it, expect, vi } from "vitest";
import {
  mentionIndex,
  messageSegments,
  mentionsName,
  renderWithMentions,
} from "./mentions";

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
}));

it("treats a history entry without text as a non-mention", () => {
  expect(mentionsName(undefined, "Alice")).toBe(false);
});

describe("messageSegments", () => {
  it("splits a mention out of surrounding text", () => {
    expect(messageSegments("hi @alice there")).toEqual([
      { text: "hi ", kind: "plain" },
      { text: "@alice", kind: "mention" },
      { text: " there", kind: "plain" },
    ]);
  });
  it("uses the longest complete roster name and leaves URLs and emails intact", () => {
    const names = mentionIndex(["Alex", "Alex Chen", "Alex Chen Jr", "A.B"]);
    const source = "mail@alex.org @Alex Chen Jr, @A.B https://x/@Alex";
    const segments = messageSegments(source, names);
    expect(
      segments.filter((row) => row.kind === "mention").map((row) => row.text),
    ).toEqual(["@Alex Chen Jr", "@A.B"]);
    expect(segments.map((row) => row.text).join("")).toBe(source);
    expect(segments[segments.length - 1]?.kind).toBe("link");
  });
  it("plain text is one plain segment", () => {
    expect(messageSegments("just text")).toEqual([
      { text: "just text", kind: "plain" },
    ]);
  });
  it("handles adjacent mentions without empty segments", () => {
    expect(messageSegments("@a @b")).toEqual([
      { text: "@a", kind: "mention" },
      { text: " ", kind: "plain" },
      { text: "@b", kind: "mention" },
    ]);
  });
  it("detects a URL as a link segment", () => {
    expect(messageSegments("see https://example.com/x now")).toEqual([
      { text: "see ", kind: "plain" },
      { text: "https://example.com/x", kind: "link" },
      { text: " now", kind: "plain" },
    ]);
  });
  it("handles a mention and a link together", () => {
    expect(messageSegments("@bob http://a.io")).toEqual([
      { text: "@bob", kind: "mention" },
      { text: " ", kind: "plain" },
      { text: "http://a.io", kind: "link" },
    ]);
  });
});

describe("mentionsName", () => {
  it("uses the longest available roster match for a shared prefix", () => {
    const names = mentionIndex(["Alex", "Alex Chen"]);
    expect(mentionsName("@Alex Chen!", "Alex", names)).toBe(false);
    expect(mentionsName("@Alex Chen!", "Alex Chen", names)).toBe(true);
    expect(mentionsName("@Alex Chen! @Alex", "Alex", names)).toBe(true);
  });
  it("ignores names embedded in links, preserving a separate mention", () => {
    expect(mentionsName("https://example.com/@alice", "alice")).toBe(false);
    expect(mentionsName("https://example.com/@bob @alice", "alice")).toBe(true);
  });
  it("matches a whole-word mention", () => {
    expect(mentionsName("hey @alice!", "alice")).toBe(true);
  });
  it("is case-insensitive", () => {
    expect(mentionsName("@Alice", "alice")).toBe(true);
  });
  it("respects a word boundary (no partial match)", () => {
    expect(mentionsName("@aliced", "alice")).toBe(false);
  });
  it("empty name never matches", () => {
    expect(mentionsName("@x", "")).toBe(false);
  });
  it("escapes regex metacharacters in the name", () => {
    expect(mentionsName("@a.b", "a.b")).toBe(true);
    expect(mentionsName("@axb", "a.b")).toBe(false);
  });
});

describe("renderWithMentions", () => {
  it("opens a clicked URL through the native opener", () => {
    const link = renderWithMentions("https://example.com")[0];
    const preventDefault = vi.fn();

    link.props.onClick({ preventDefault });

    expect(preventDefault).toHaveBeenCalledOnce();
    expect(openUrl).toHaveBeenCalledWith("https://example.com");
  });

  it("uses the regular primary link color outside own bubbles", () => {
    const parts = renderWithMentions("see https://example.com");
    const link = parts.find((part) => part.type === "a");

    expect(link?.props.className).toContain("text-[hsl(var(--message-link))]");
  });

  it("uses own-bubble foreground color for sent links", () => {
    const parts = renderWithMentions("see https://example.com", {
      ownBubble: true,
    });
    const link = parts.find((part) => part.type === "a");

    expect(link?.props.className).toContain(
      "text-[hsl(var(--bubble-own-link))]",
    );
    expect(link?.props.className).not.toContain("var(--message-link)");
  });
});

it("matches Chinese and spaced display names without matching longer names or emails", () => {
  expect(mentionsName("@亏麻了 !!!", "亏麻了")).toBe(true);
  expect(mentionsName("hi @Alice Smith!", "Alice Smith")).toBe(true);
  expect(mentionsName("@亏麻了啊", "亏麻了")).toBe(false);
  expect(mentionsName("@alice_2", "alice")).toBe(false);
  expect(mentionsName("mail@alice.com", "alice")).toBe(false);
});

it("uses Unicode case folding and numeric mention boundaries", () => {
  expect(mentionsName("@ſ", "s")).toBe(true);
  expect(mentionsName("@alice²", "alice")).toBe(false);
});

it("does not treat code literals as channel mentions", () => {
  expect(mentionsName("```python\n@alice\n```", "alice")).toBe(false);
  expect(mentionsName("hello @alice", "alice")).toBe(true);
});

it("keeps code URLs literal for shared renderers and history link classification", () => {
  const text = "```bash\nhttps://example.com @alice\n```";
  expect(messageSegments(text)).toEqual([{ text, kind: "plain" }]);
});
