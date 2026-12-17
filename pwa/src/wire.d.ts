export interface WrappedExchange {
  wrappingKey: CryptoKey;
  publicBytes: ArrayBuffer;
  iv: Uint8Array<ArrayBuffer>;
  ciphertext: ArrayBuffer;
}

export type Bytes = Uint8Array<ArrayBuffer>;
export function unhex(text: string, size: number): Bytes;
export function hex(data: Uint8Array | number[]): string;
export function bytes(data: unknown, size: number): Uint8Array<ArrayBuffer>;
export function utf8(text: string): Uint8Array<ArrayBuffer>;
export function join(...parts: Uint8Array[]): Uint8Array<ArrayBuffer>;
export function fingerprint(domain: string, key: Uint8Array): Promise<string>;
export function createExchangePair(): Promise<
  CryptoKeyPair & { storage: WrappedExchange }
>;
export function restoreExchangePair(
  record?: WrappedExchange | CryptoKeyPair,
): Promise<CryptoKeyPair | undefined>;
export function verify(
  publicKey: Bytes,
  signature: Bytes,
  message: Bytes,
): Promise<boolean>;
