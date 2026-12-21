import type { ChatMessage } from "@/store/conversationModel";
import { decodeCodeBlock } from "@/lib/codeBlock";

export type HistoryReader = (
  limit: number,
) => { outgoing: boolean; text: string; speaker?: number }[];

const TOPIC_GAP_MS = 30 * 60_000;

export function translationRestricted(message: ChatMessage) {
  return (
    !!message.protection ||
    message.expiresAtMs != null ||
    !!message.metadataPending
  );
}

export function precedingText(
  messages: readonly ChatMessage[],
  index: number,
  limit: number,
  concealed: (id: string) => boolean,
  groupAuthor?: (device: string) => string,
) {
  const lines: ReturnType<HistoryReader> = [];
  const target = messages[index];
  if (!target || translationRestricted(target)) return lines;
  // The host labels the target 0 (self) or 1 (incoming). No stable
  // member identifier leaves this per-request map.
  const speakers = groupAuthor ? new Map<string, number>() : undefined;
  if (groupAuthor && !target.fromMe) speakers?.set(groupAuthor(target.who), 1);
  let nextSpeaker = 2;
  let remaining = 3000;
  // Bound inspected positions even when most rows are ineligible.
  for (
    let i = index - 1;
    i >= Math.max(0, index - Math.min(limit, 20)) && remaining;
    i--
  ) {
    const m = messages[i];
    // An explicit reply identifies the topic even across a long pause.
    // Never substitute intervening chat when the parent is unavailable.
    if (target.replyTo) {
      if (m.id !== target.replyTo) continue;
    } else if (
      Math.abs(messages[i + 1].wallClock - m.wallClock) > TOPIC_GAP_MS
    ) {
      break;
    }
    if (
      !m.id ||
      m.pending ||
      m.failed ||
      m.call ||
      m.announcement ||
      m.recalled ||
      translationRestricted(m) ||
      m.file ||
      m.sticker ||
      concealed(m.id) ||
      !eligibleText(m.text) ||
      decodeCodeBlock(m.text)
    )
      continue;
    const chars = Array.from(m.text).slice(0, Math.min(remaining, 500));
    const text = chars.join("");
    if (!text.trim()) continue;
    let speaker: number | undefined;
    if (groupAuthor && speakers) {
      if (m.fromMe) speaker = 0;
      else {
        const author = groupAuthor(m.who);
        speaker = speakers.get(author) ?? nextSpeaker++;
        speakers.set(author, speaker);
      }
    }
    lines.push({
      outgoing: m.fromMe,
      text,
      ...(speaker !== undefined && { speaker }),
    });
    if (target.replyTo) break;
    remaining -= chars.length;
  }
  return lines.reverse();
}

export function eligibleText(text: string) {
  return (
    text.length <= 8000 &&
    [...text].length <= 4000 &&
    !text.includes("\0") &&
    /\p{L}/u.test(text) &&
    !/^(?:https?:\/\/|www\.)\S+$/i.test(text.trim())
  );
}

// One native session at a time across conversation changes. Unmounting a row
// removes its pending work without releasing a running native session early.
export class TranslationQueue {
  private pending = new Map<() => Promise<void>, boolean>();
  private busy = false;
  add(task: () => Promise<void>, priority = false) {
    this.pending.set(task, priority);
    this.next();
    return () => {
      this.pending.delete(task);
    };
  }
  private next() {
    if (this.busy) return;
    // Explicit actions first, then the newest visible messages.
    let task: (() => Promise<void>) | undefined;
    for (const [candidate, priority] of this.pending) {
      task = candidate;
      if (priority) break;
    }
    if (!task) return;
    this.pending.delete(task);
    this.busy = true;
    void task().finally(() => {
      this.busy = false;
      this.next();
    });
  }
}

export function languageName(code: string, locale: string) {
  try {
    return (
      new Intl.DisplayNames([locale], { type: "language" }).of(
        code === "zh" ? "zh-Hans" : code,
      ) ?? code
    );
  } catch {
    return code;
  }
}
