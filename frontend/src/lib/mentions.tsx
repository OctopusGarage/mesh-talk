import { decodeCodeBlock } from "./codeBlock";
import { Fragment } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

export const EMOJIS = ["👍", "❤️", "😂", "🎉", "🙏", "🔥", "😮", "😢"];

// Build once per roster. Avoid compiling member-controlled names into a regex.
export function mentionIndex(names: readonly string[]) {
  const byPrefix = new Map<string, string[]>();
  for (const name of names) {
    if (!name || /[\r\n]|https?:\/\//i.test(name)) continue;
    const prefix = name.match(/^[\p{L}\p{N}_-]+/u)?.[0] ?? "";
    if (prefix === name) continue;
    const key = prefix.toLowerCase();
    const bucket = byPrefix.get(key) ?? [];
    bucket.push(name.toLowerCase());
    byPrefix.set(key, bucket);
  }
  for (const bucket of byPrefix.values())
    bucket.sort((a, b) => b.length - a.length);
  return byPrefix;
}

export type Segment = { text: string; kind: "plain" | "mention" | "link" };

/** Split `text` into ordered plain / @mention / URL segments (pure — unit-testable). */
export function messageSegments(
  text: string,
  names?: ReturnType<typeof mentionIndex>,
): Segment[] {
  if (decodeCodeBlock(text)) return [{ text, kind: "plain" }];
  const tokens = /https?:\/\/[^\s]+|(?<![\p{L}\p{N}_@])@[\p{L}\p{N}_-]*/gu;
  const segments: Segment[] = [];
  let offset = 0;
  for (let match; (match = tokens.exec(text));) {
    const token = match[0];
    const mention = token.startsWith("@");
    if (mention) {
      const start = match.index + 1;
      const full = names
        ?.get(token.slice(1).toLowerCase())
        ?.find(
          (name) =>
            text.slice(start, start + name.length).toLowerCase() === name &&
            !/^[\p{L}\p{N}_-]/u.test(
              text.slice(start + name.length, start + name.length + 2),
            ),
        );
      if (full) tokens.lastIndex = start + full.length;
      else if (token === "@") continue;
    }
    if (match.index > offset)
      segments.push({ text: text.slice(offset, match.index), kind: "plain" });
    segments.push({
      text: text.slice(match.index, tokens.lastIndex),
      kind: mention ? "mention" : "link",
    });
    offset = tokens.lastIndex;
  }
  if (offset < text.length)
    segments.push({ text: text.slice(offset), kind: "plain" });
  return segments;
}

function openExternal(url: string) {
  // Open in the OS default browser, never the app webview.
  void openUrl(url).catch(() => {});
}

/** Render `text` with @mentions highlighted and URLs as external links. */
export function renderWithMentions(
  text: string,
  options: {
    ownBubble?: boolean;
    names?: ReturnType<typeof mentionIndex>;
  } = {},
) {
  const linkTone = options.ownBubble
    ? "text-[hsl(var(--bubble-own-link))] decoration-[hsl(var(--bubble-own-link)/0.7)]"
    : "text-[hsl(var(--message-link))] decoration-[hsl(var(--message-link)/0.65)]";

  return messageSegments(text, options.names).map((seg, i) => {
    if (seg.kind === "mention")
      return (
        <span key={i} className="font-bold text-foreground">
          {seg.text}
        </span>
      );
    if (seg.kind === "link")
      return (
        <a
          key={i}
          href={seg.text}
          onClick={(e) => {
            e.preventDefault();
            openExternal(seg.text);
          }}
          className={`break-all ${linkTone} underline underline-offset-2 hover:opacity-80`}
        >
          {seg.text}
        </a>
      );
    return <Fragment key={i}>{seg.text}</Fragment>;
  });
}

/** Does this text @-mention the given display name? */
export function mentionsName(
  text: string | undefined,
  name: string,
  roster?: ReturnType<typeof mentionIndex>,
): boolean {
  if (!text || !name || decodeCodeBlock(text)) return false;
  if (!text.includes("@")) return false;
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  if (roster?.size) {
    const own = new RegExp(`^@${escaped}$`, "iu");
    return messageSegments(text, roster).some(
      (segment) => segment.kind === "mention" && own.test(segment.text),
    );
  }
  const re = new RegExp(
    `(?:^|[^\\p{L}\\p{N}_@])@${escaped}(?![\\p{L}\\p{N}_-])`,
    "iu",
  );
  return re.test(text.replace(/https?:\/\/[^\s]+/giu, " "));
}
