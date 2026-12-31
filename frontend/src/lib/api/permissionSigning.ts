import { invoke } from "@tauri-apps/api/core";

export type SigningState =
  "off" | "on" | "repair" | "restart" | "cleanup" | "unavailable";

export const permissionSigning = {
  status: () => invoke<SigningState>("permission_signing_status"),
  change: (enable: boolean) =>
    invoke<"restart" | "cleanup">("change_permission_signing", { enable }),
  restart: () => invoke<void>("restart_after_signing"),
};
