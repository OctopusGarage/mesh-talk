import type { Binding } from "./device.js";
export function gatewayChallenge(
  binding: Pick<Binding, "gateway" | "source">,
  timeout?: number,
): Promise<{
  nonce: Uint8Array<ArrayBuffer>;
  gatewayKey: Uint8Array<ArrayBuffer>;
  events: boolean;
  conditionalHistory: boolean;
}>;
