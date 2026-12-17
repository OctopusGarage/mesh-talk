import type { PublicDevice } from "./device.js";
export function federatedMailbox(
  device: { signing: CryptoKeyPair; exchange: CryptoKeyPair },
  peer: { public: PublicDevice },
): Promise<{ id: Uint8Array }>;
