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
