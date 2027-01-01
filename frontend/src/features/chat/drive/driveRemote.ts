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

interface Listing {
  archive_waiting?: string[];
  entries: Entry[];
  more: boolean;
  bytes: number;
  sharing_disabled?: boolean;
}

export function listRemote(
  owner: string,
  source: string,
  device: string,
  offset: number,
  group?: string,
) {
  return invoke<Listing>("owner_drive_remote", {
    owner,
    source,
    device,
    action: { op: "list", offset, ...(group ? { group } : {}) },
  });
}

export function listArchive(owner: string, group: string, offset: number) {
  return invoke<Listing>("owner_drive", {
    owner,
    action: { op: "archiveList", group, offset },
  });
}
