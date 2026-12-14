import type { TemporaryChat } from "@/lib/types";
export const minute = 60_000;
export const day = 1440;
export const limit = 365 * day;
export type Lifetime = {
  mode: "normal" | TemporaryChat["mode"];
  duration: number;
  cap: number;
  until: string;
};
export const defaultLifetime: Lifetime = {
  mode: "normal",
  duration: 3 * day,
  cap: 0,
  until: "",
};

export function toTemporaryChat(
  value: Lifetime,
  now = Date.now(),
): TemporaryChat | null | undefined {
  const { mode, duration, cap, until } = value;
  if (mode === "normal") return undefined;
  if (mode === "until") {
    const at_ms = new Date(until).getTime();
    return at_ms > now && at_ms <= now + limit * minute
      ? { mode, at_ms }
      : null;
  }
  if (!Number.isInteger(duration) || duration < 1 || duration > limit)
    return null;
  const duration_ms = duration * minute;
  if (mode === "duration") return { mode, duration_ms };
  if (cap !== 0 && (!Number.isInteger(cap) || cap < duration || cap > limit))
    return null;
  return {
    mode,
    duration_ms,
    ...(cap ? { max_lifetime_ms: cap * minute } : {}),
  };
}

// Reserved MTTEMP01 channel namespace, including while the summary is absent.
export const isTemporaryId = (id: string) => id.startsWith("4d5454454d503031");
