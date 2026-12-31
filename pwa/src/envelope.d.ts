import type { Bytes } from "./wire.js";
export function u64(value: number): Bytes;
export function signEvent(fields: Bytes, key: CryptoKey): Promise<Bytes>;
export function verifyEvent(
  id: Bytes,
  fields: Bytes,
  author: Bytes,
  signature: Bytes,
): Promise<boolean>;
export function verifyCertificate(
  account: Bytes,
  device: Bytes,
  signature: Bytes,
): Promise<boolean> | false;
export function receiptIsLive(
  now: number,
  expires: number,
): boolean | Promise<boolean>;

export interface OutboxPolicy {
  canSubmit(
    row: {
      route: "desktop" | "office";
      officeKey?: string;
      fallbackKey?: string;
      alternates?: string[];
      officeSet?: string[];
      custody?: { office: string };
    },
    office?: { key: string },
    transfer?: boolean,
  ): boolean;
  retryAction(
    live: boolean,
    transfer: boolean,
    paused: boolean,
    recovery: boolean,
    explicit: boolean,
  ): "Skip" | "StopRecovery" | "RequireRetry" | "Submit";
  recoveryPaused(temporary: boolean, failures: number): boolean;
}
export function outboxPolicy(): Promise<OutboxPolicy>;

export interface RatchetProfile {
  readonly maxGap: number;
  readonly maxSkipped: number;
  header(key: Bytes, previous: number, number: number): Bytes | undefined;
  counters(header: Bytes): Uint32Array | undefined;
}
export function ratchetProfile(): Promise<RatchetProfile>;
export function availabilityChecks(): Promise<{
  notesWriter(now: bigint, account:string, device:string, mailbox:string, write:boolean, permit:string, proof:string): string|undefined;
  participant(now: bigint, message: string, proof: string): boolean;
  participantReference(owner: string, viewer: string, through: bigint): string;
  grant(now: bigint, message: string, proof: string): boolean;
  lease(now: bigint, message: string, proof: string): boolean;
  reference(owner: string, viewer: string, through: bigint): string;
}>;
