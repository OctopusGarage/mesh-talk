import type { MediaRoute } from "./quality";
import { memberMediaAddress } from "./mediaRoute";
import {
  parseTrackControl,
  DISTRIBUTED_CAPACITY,
  type TrackControl,
} from "./trackPacket";
export const DISTRIBUTED_PROTOCOL = "group-voice-3";
export const PROTOCOL = "group-voice-1";
export const CAPACITY = 4;
export const ANNOUNCEMENT_LIMIT = 64;
export type Kind =
  | "track"
  | "announce"
  | "join"
  | "ready"
  | "roster"
  | "repair"
  | "via"
  | "introduce"
  | "assist"
  | "mapped"
  | "route"
  | "offer"
  | "answer"
  | "leave"
  | "end";
export type Packet = {
  extended?: true;
  group: string;
  meeting: string;
} & (
  | { kind: "track"; control: TrackControl }
  | { kind: "announce" | "leave" | "end" }
  | { kind: "join"; supportsDistributed?: boolean }
  | {
      kind: "assist";
      target: string;
      connection: string;
      username: string;
      password: string;
    }
  | {
      kind: "mapped";
      target: string;
      connection: string;
      address: string;
      port: number;
    }
  | {
      kind: "route";
      phase: "select" | "ack" | "keep" | "retire";
      connection: string;
      revision: number;
    }
  | { kind: "introduce"; devices: string[] }
  | {
      kind: "via";
      origin: string;
      target: string;
      sealed: string;
      ending?: true;
    }
  | { kind: "repair"; connection: string; revision: number }
  | { kind: "ready"; revision: number }
  | { kind: "roster"; devices: string[]; revision: number }
  | {
      kind: "offer" | "answer";
      adaptive?: true;
      probe?: MediaRoute;
      recovery?: true;
      replaces?: string;
      sdp: string;
      connection: string;
      revision: number;
    }
);

export function parseGroupVoice(raw: string): Packet | null {
  if (raw.length > 65_536) return null;
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object") return null;
    const {
      protocol,
      group,
      meeting,
      kind,
      devices,
      sdp,
      revision,
      connection,
      adaptive,
      probe,
      recovery,
      replaces,
      origin,
      target,
      sealed,
      ending,
    } = value as Record<string, unknown>;
    const validId = (id: unknown): id is string =>
      typeof id === "string" && id.length > 0 && id.length <= 128;
    const extended = protocol === DISTRIBUTED_PROTOCOL;
    if (
      (!extended && protocol !== PROTOCOL) ||
      !validId(group) ||
      !validId(meeting)
    )
      return null;
    const validRevision =
      typeof revision === "number" &&
      Number.isSafeInteger(revision) &&
      revision > 0;
    if (kind !== "via" && raw.length > 32768) return null;
    if (
      extended &&
      ![
        "announce",
        "join",
        "ready",
        "roster",
        "via",
        "introduce",
        "track",
        "leave",
        "end",
      ].includes(String(kind))
    )
      return null;
    const parse = (): Packet | null => {
      switch (kind) {
        case "track": {
          const control = parseTrackControl(
            (value as Record<string, unknown>).control,
          );
          return extended && control ? { group, meeting, kind, control } : null;
        }
        case "route": {
          const { phase } = value as Record<string, unknown>;
          return validRevision &&
            validId(connection) &&
            (phase === "select" ||
              phase === "ack" ||
              phase === "keep" ||
              phase === "retire")
            ? { group, meeting, kind, connection, revision, phase }
            : null;
        }
        case "introduce":
          return Array.isArray(devices) &&
            devices.length <= ANNOUNCEMENT_LIMIT &&
            devices.every(validId)
            ? { group, meeting, kind, devices }
            : null;
        case "assist": {
          const { username, password } = value as Record<string, unknown>;
          return validId(target) &&
            validId(connection) &&
            typeof username === "string" &&
            /^[a-z0-9+/]{4,256}$/i.test(username) &&
            typeof password === "string" &&
            /^[a-z0-9+/]{22,256}$/i.test(password)
            ? { group, meeting, kind, target, connection, username, password }
            : null;
        }
        case "mapped": {
          const { address, port } = value as Record<string, unknown>;
          const path = memberMediaAddress(address, port);
          return validId(target) && validId(connection) && path
            ? { group, meeting, kind, target, connection, ...path }
            : null;
        }
        case "via":
          return validId(origin) &&
            validId(target) &&
            origin !== target &&
            typeof sealed === "string" &&
            sealed.length > 0 &&
            sealed.length <= 65536
            ? {
                group,
                meeting,
                kind,
                origin,
                target,
                sealed,
                ...(ending === true ? { ending } : {}),
              }
            : null;
        case "join": {
          const { supportsDistributed } = value as Record<string, unknown>;
          return !extended && typeof supportsDistributed === "boolean"
            ? { group, meeting, kind, supportsDistributed }
            : { group, meeting, kind };
        }
        case "announce":
        case "leave":
        case "end":
          return { group, meeting, kind };
        case "repair":
          return validRevision && validId(connection)
            ? { group, meeting, kind, revision, connection }
            : null;
        case "ready":
          return validRevision ? { group, meeting, kind, revision } : null;
        case "roster":
          return validRevision &&
            Array.isArray(devices) &&
            devices.length <= (extended ? DISTRIBUTED_CAPACITY : CAPACITY) &&
            devices.every(validId) &&
            new Set(devices).size === devices.length
            ? { group, meeting, kind, devices, revision }
            : null;
        case "offer":
        case "answer": {
          const sections =
            typeof sdp === "string" ? sdp.match(/^m=.*$/gm) : null;
          return validRevision &&
            validId(connection) &&
            typeof sdp === "string" &&
            sections?.length === 1 &&
            sections[0].startsWith("m=audio ") &&
            (probe === undefined ||
              (kind === "offer" &&
                adaptive === true &&
                validId(replaces) &&
                (probe === "turn" ||
                  probe === "member" ||
                  probe === "direct"))) &&
            (replaces === undefined ||
              (kind === "offer" &&
                recovery === true &&
                validId(replaces) &&
                replaces !== connection))
            ? {
                group,
                meeting,
                kind,
                sdp,
                connection,
                revision,
                ...(adaptive === true ? { adaptive: true as const } : {}),
                ...(probe === "turn" || probe === "member" || probe === "direct"
                  ? { probe }
                  : {}),
                ...(recovery === true ? { recovery: true as const } : {}),
                ...(validId(replaces) ? { replaces } : {}),
              }
            : null;
        }
        default:
          return null;
      }
    };
    const packet = parse();
    return packet && extended ? { ...packet, extended: true } : packet;
  } catch {
    return null;
  }
}
