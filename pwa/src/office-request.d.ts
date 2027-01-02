import type { Announcement } from "./recipient.js";
import { ConnectionProblem } from "./http.js";
// The browser-facing portion of the shared JS request adapter.
export const pushInbox: string;
export class OfficeUnavailable extends ConnectionProblem {}
export function officeRetryDelay(office: Office | undefined): number;
export interface Office {
  probe?: true;
  pushMail?: boolean;
  key: string;
  url: string;
  presence?: boolean;
  recipient?: import("./message.js").Peer;
  availabilityOnly?: true;
  participantOnly?: true;
  notesOnly?: true;
  transitOnly?: true;
  signal?: AbortSignal;
  lifetimeSignal?: AbortSignal;
  beforeRequest?: () => void;
  capability?: (kind?: "events" | "watch") => void;
  live?: (enabled: boolean) => void;
  confirmAccount?: () => void;
  routeHint?: (mailbox: string, forwarding?: boolean, peerUntil?: number, peerRouteMs?: number) => void;
  inbox?: () => Promise<Iterable<string>>;
  multiplex?: (enabled: boolean) => void;
}

export interface SigningDevice {
  signing: CryptoKeyPair;
  certificate?: { signature: number[] };
}

export interface Subscription {
  account: string;
  device: string;
  mailbox: string;
  nonce: string;
  signature: string;
  packet: string;
  watchFrame?: Uint8Array<ArrayBuffer>;
  watched?: ReadonlySet<string>;
  also?: Subscription[];
}

export function observeOffice<T extends { update(page: unknown): void }>(
  office: Office,
  account: string,
  device: string,
  mailbox: string,
  scope: string,
  create: (current: () => boolean) => T,
): T | undefined;

export function attachOfficeSession(
  office: Office,
  proof: Subscription,
  socket: WebSocket,
  signal: AbortSignal,
  fail: () => void,
  supersede: () => void,
  wake?: (mailbox: string) => void,
): (data: string) => void;

/** One WSS-only visit. The caller supplies ciphertext or a one-use receiver. */
export function liveRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  peer: string,
  visit: string,
  operation: "turn" | Uint8Array | ((sealed: Uint8Array<ArrayBuffer>) => void),
  signal?: AbortSignal,
  role?: "offer" | "answer",
): Promise<string | undefined>;

export function checkOffice(office: Office): Promise<boolean>;
export function mailProof(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "events",
  value: '{"subscribe":true}',
): Promise<Subscription | undefined>;
export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "watch",
  after: number,
): Promise<{ items: unknown[] }>;
export interface MobileReply {
  inbox?: { version: number; revision: string | null; count: number; legacy: boolean };
  id?: string;
  challenge?: string;
  enabled?: boolean;
  ok?: boolean;
  version?: number;
  pushKey?: string;
}
export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "mobile",
  packet: string,
): Promise<MobileReply>;

export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "presence",
  packet: string,
): Promise<{
  expires: number;
  forwarding?: boolean;
  peerRouteMs?: number;
  observation?: import("./availability.js").Observation;
  peer?: { announce: Announcement; expires_at_secs: number };
  peers?: { announce: Announcement; expires_at_secs: number }[];
}>;
export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "directory",
  packet: string,
): Promise<{ revision: number; data?: string; network?: string; enabled?: boolean; connected?: boolean; accountEnabled?: boolean; accountRevision?: number; followsAccount?: boolean }>;
export interface CustodyReceipt {
  id: string;
  cursor: number;
  expires: number;
  signature: string;
}
export interface Page {
  items: { id: string; event: string; cursor: number }[];
  more: boolean;
}
export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "deposit",
  value: Uint8Array,
): Promise<CustodyReceipt>;
export function mailRequest(
  office: Office,
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "read",
  value: number,
): Promise<Page>;

export function mailRequest(
  office: Office & { accountOnly?: true },
  device: SigningDevice,
  account: string,
  mailbox: string,
  action: "apply" | "read",
  value: 0,
): Promise<Page | { pending: boolean } | undefined>;
