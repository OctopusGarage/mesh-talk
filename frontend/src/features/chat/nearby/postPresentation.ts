// The signed index contains at most the first 96 characters. An image token or
// link may end halfway through its label or destination.
export function postSummary(preview: string) {
  const image = /!\[|mesh-image:/i.test(preview);
  const lines = preview
    .replace(/!\[[^\]\n]*(?:\]\([^\n)]*(?:\)|$)|\]?$)/gm, "")
    .replace(/mesh-image:[a-f0-9]*/gi, "")
    .replace(/\[([^\]\n]+)\]\([^\n)]*(?:\)|$)/gm, "$1")
    .split(/\r?\n/)
    .map((line) =>
      line
        .replace(/^\s*(?:#{1,6}\s+|>\s*|[-*]\s+)/, "")
        .replace(/(\*\*|__|\x60)(.+?)\1/g, "$2")
        .trim(),
    )
    .filter(Boolean);
  const first = lines.shift() ?? "";
  return { title: first, excerpt: lines.join(" "), image };
}

// Titles travel in the existing signed text, readable by older clients.
export function splitPostTitle(text: string, markdown: boolean) {
  const firstBreak = text.indexOf("\n\n");
  if (firstBreak < 0) return { title: "", text };
  const first = text.slice(0, firstBreak);
  if (markdown && !first.startsWith("# ")) return { title: "", text };
  const title = markdown ? first.slice(2) : first;
  if (!title.trim() || title.includes("\n") || title.length > 80)
    return { title: "", text };
  return { title, text: text.slice(firstBreak + 2) };
}

export function titledText(text: string, title: string, markdown: boolean) {
  return title.trim()
    ? (markdown ? "# " : "") + title.trim() + "\n\n" + text
    : text;
}

export function unavailableAuthor(message: string) {
  return /^(?:authorization:\s*)?Nearby author is unavailable or this connection is ineligible[.]?$/i.test(
    message,
  );
}

export function unavailablePost(message: string) {
  return (
    unavailableAuthor(message) ||
    /^(?:invalid input:\s*)?Post body unavailable[.]?$/i.test(message.trim())
  );
}
