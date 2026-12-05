import { invoke } from "@tauri-apps/api/core";
import {
  captureRuntimeOwner,
  currentRuntimeAccountId,
} from "@/store/ownership";
import type { ChatMessage } from "@/store/conversationModel";
import type { ChannelMetadataValue } from "./types";

const listeners = new Set<() => void>();
const sessionFallback = new Map<string, Record<string, string>>();
const storageKey = (owner: string, account: string) =>
  `mesh-talk-announcement-seen:${JSON.stringify([owner, account])}`;
function desktop() {
  return (
    typeof window !== "undefined" &&
    "isTauri" in window &&
    window.isTauri === true
  );
}
type Markers = [string, string][];
type Request =
  | { kind: "load"; legacy?: Markers }
  | { kind: "dismiss"; channel: string; revision: string };
type Session = {
  key: string;
  current: () => boolean;
  failed?: boolean;
  pending: number;
  markers?: Map<string, string>;
  loading?: Promise<void>;
  writes: Promise<void>;
};
let active: Session | undefined;
function session(owner: string, account: string) {
  const lease = captureRuntimeOwner();
  if (
    !owner ||
    !account ||
    lease.owner !== owner ||
    currentRuntimeAccountId() !== account
  )
    throw new Error("Announcement account changed");
  const key = storageKey(owner, account);
  if (!active || active.key !== key || !active.current()) {
    active = {
      key,
      current: () => lease.current() && currentRuntimeAccountId() === account,
      pending: 0,
      writes: Promise.resolve(),
    };
  }
  return active;
}
function requireCurrent(slot: Session) {
  if (slot !== active || !slot.current())
    throw new Error("Announcement account changed");
}
function command(owner: string, account: string, request: Request) {
  return invoke<Markers | null>("local_announcement_reminders", {
    owner,
    account,
    request,
  });
}
function publish(slot: Session, markers: Markers) {
  requireCurrent(slot);
  slot.markers = new Map(markers);
  for (const listener of listeners) listener();
}
async function restore(owner: string, account: string, slot: Session) {
  let markers = await command(owner, account, { kind: "load" });
  requireCurrent(slot);
  if (markers === null) {
    // A read failure must leave first-time migration retryable.
    const raw = localStorage.getItem(slot.key);
    const parsed: unknown = raw === null ? {} : JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed))
      throw new Error("Invalid announcement reminder data");
    const legacy = Object.entries(parsed)
      .filter((pair): pair is [string, string] => typeof pair[1] === "string")
      .slice(-256);
    markers = await command(owner, account, { kind: "load", legacy });
    requireCurrent(slot);
  }
  if (markers === null) throw new Error("Announcement reminders unavailable");
  try {
    localStorage.removeItem(slot.key);
  } catch {
    /* Native rows already own this scope. Retry cleanup on the next load. */
  }
  publish(slot, markers);
}
export async function loadAnnouncementSeen(owner: string, account: string) {
  if (!desktop() || !owner || !account) return;
  const slot = session(owner, account);
  if (slot.markers) return;
  if (!slot.loading)
    slot.loading = restore(owner, account, slot)
      .catch((error: unknown) => {
        if (active === slot && slot.current()) {
          slot.failed = true;
          for (const listener of listeners) listener();
        }
        throw error;
      })
      .finally(() => {
        slot.loading = undefined;
      });
  await slot.loading;
}
function read(owner: string, account: string): Record<string, string> {
  const key = storageKey(owner, account);
  const fallback = sessionFallback.get(key);
  if (fallback) return fallback;
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "{}");
    if (value && typeof value === "object" && !Array.isArray(value))
      return Object.fromEntries(
        Object.entries(value)
          .filter(
            (entry): entry is [string, string] => typeof entry[1] === "string",
          )
          .slice(-256),
      );
  } catch {
    /* Private reminders still work for this session when storage is unavailable. */
  }
  return sessionFallback.get(key) ?? {};
}
/** Only version IDs are stored; no announcement text or public read receipt. */
export function announcementSeen(
  owner: string,
  account: string,
  channel: string,
): string | null {
  if (desktop()) {
    if (active?.key !== storageKey(owner, account) || !active.current())
      return null;
    return active.markers
      ? (active.markers.get(channel) ?? "")
      : active.failed
        ? ""
        : null;
  }
  return read(owner, account)[channel] ?? "";
}
export async function dismissAnnouncement(
  owner: string,
  account: string,
  channel: string,
  revision: string,
) {
  if (!owner || !account || !channel || !revision) return;
  if (desktop()) {
    const slot = session(owner, account);
    if (slot.pending >= 256)
      throw new Error("Too many pending announcement dismissals");
    slot.pending++;
    const edit = slot.writes.then(async () => {
      requireCurrent(slot);
      await loadAnnouncementSeen(owner, account);
      requireCurrent(slot);
      const markers = await command(owner, account, {
        kind: "dismiss",
        channel,
        revision,
      });
      if (!markers) throw new Error("Announcement reminder was not saved");
      publish(slot, markers);
    });
    slot.writes = edit
      .finally(() => {
        slot.pending--;
      })
      .catch(() => {});
    return edit;
  }
  const records = read(owner, account);
  delete records[channel];
  const bounded = Object.fromEntries([
    ...Object.entries(records).slice(-255),
    [channel, revision],
  ]);
  const key = storageKey(owner, account);
  try {
    localStorage.setItem(key, JSON.stringify(bounded));
    sessionFallback.delete(key);
  } catch {
    if (sessionFallback.size >= 16) sessionFallback.clear();
    sessionFallback.set(key, bounded);
  }
  for (const listener of listeners) listener();
}
export function subscribeAnnouncementSeen(listener: () => void) {
  listeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    listeners.delete(listener);
    if (!listeners.size) active = undefined;
    window.removeEventListener("storage", listener);
  };
}
/** Presentation only: never insert publications into message delivery/unread ledgers. */
export function withAnnouncementPublications(
  history: ChatMessage[],
  publications: ChannelMetadataValue[],
  ownAccount: string,
): ChatMessage[] {
  const unique = new Map(publications.map((entry) => [entry.revision, entry]));
  if (!unique.size) return history;
  const notices: ChatMessage[] = [...unique.values()]
    .map((entry) => ({
      id: `announcement:${entry.revision}`,
      fromMe: entry.author === ownAccount,
      who: entry.author,
      text: "",
      wallClock: entry.authored_at,
      replyTo: null,
      announcement: entry,
    }))
    .sort(
      (a, b) =>
        a.wallClock - b.wallClock || (a.id ?? "").localeCompare(b.id ?? ""),
    );
  const merged: ChatMessage[] = [];
  let cursor = 0;
  for (const message of history) {
    while (
      cursor < notices.length &&
      notices[cursor].wallClock <= message.wallClock
    )
      merged.push(notices[cursor++]);
    merged.push(message);
  }
  return [...merged, ...notices.slice(cursor)];
}
