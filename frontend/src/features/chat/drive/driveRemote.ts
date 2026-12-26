import { invoke } from "@tauri-apps/api/core";
export interface Entry {
  sha256?: string;
  access_mask?: number;
  shared: boolean;
  replicas: number;
  id: string;
  name: string;
  parent: string;
  folder: boolean;
  size: number;
  revision: number;
  modified: number;
}

export function listRemote(
  owner: string,
  source: string,
  device: string,
  offset: number,
  group?: string,
) {
  return invoke<{
    entries: Entry[];
    more: boolean;
    bytes: number;
    sharing_disabled?: boolean;
  }>("owner_drive_remote", {
    owner,
    source,
    device,
    action: { op: "list", offset, ...(group ? { group } : {}) },
  });
}
