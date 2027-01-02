import type { PublicDevice } from "./device.js";
export function federatedMailbox(
  device: { signing: CryptoKeyPair; exchange: CryptoKeyPair },
  peer: { public: PublicDevice },
): Promise<{ id: Uint8Array }>;
export function newMessageId(): Uint8Array<ArrayBuffer>;
export function requestsQuiet(id: string): boolean;
export function deliveryFrame(quiet: boolean): Uint8Array<ArrayBuffer>;
type Box = Awaited<ReturnType<typeof federatedMailbox>>;
export function wrapMail(
  box: Box,
  event: Uint8Array,
): Promise<Uint8Array<ArrayBuffer>>;
export function openMail(
  box: Box,
  event: Uint8Array,
): Promise<Uint8Array<ArrayBuffer>>;
export function federatedMailboxId(
  ...args: Parameters<typeof federatedMailbox>
): Promise<Uint8Array>;
