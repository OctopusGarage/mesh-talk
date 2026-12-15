import { invoke } from "@tauri-apps/api/core";

export interface DeviceLabel {
  label: string;
  shareLabel: boolean;
}
export function deviceSettings(owner: string, device: string) {
  const call = <T>(action: object) =>
    invoke<T>("owner_device_setting", { owner, device, action });
  return {
    label: () => call<DeviceLabel>({ kind: "label" }),
    rename: (value: DeviceLabel) =>
      call<DeviceLabel>({ kind: "rename", value }),
    downloadLimit: () => call<number | null>({ kind: "downloadLimit" }),
    setDownloadLimit: (mib: number | null) =>
      call<number | null>({ kind: "setDownloadLimit", mib }),
  };
}
