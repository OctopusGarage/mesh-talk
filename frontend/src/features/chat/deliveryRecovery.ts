import { createContext, useContext } from "react";

export type DeliveryRecoveryTarget = "settings" | "diagnostics" | "tailscale";
export const DeliveryRecoveryContext = createContext<
  ((target: DeliveryRecoveryTarget, origin: HTMLElement | null) => void) | null
>(null);

export function useDeliveryRecovery() {
  return useContext(DeliveryRecoveryContext);
}
