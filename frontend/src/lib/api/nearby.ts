import { invoke } from "@tauri-apps/api/core";

export interface NearbyPost {
  id: string;
  device: string;
  author: string;
  revision: number;
  preview: string;
  owned: boolean;
  cached: boolean;
  updated: number;
}
export interface NearbyBoard {
  more: boolean;
  sharing: boolean;
  peers: string[];
  posts: NearbyPost[];
}

export function nearbyApi(owner: string, view: string) {
  return {
    board: (open: boolean, offset: number) =>
      invoke<NearbyBoard>("nearby_board", { owner, view, open, offset }),
    refresh: (device: string, before: number | null = null) =>
      invoke<{ next: number | null }>("nearby_refresh", {
        owner,
        view,
        device,
        before,
      }),
    read: (device: string, id: string) =>
      invoke<{ body: string; revision: number }>("nearby_read", {
        owner,
        view,
        device,
        id,
      }),
    write: (id: string, revision: number, body: string | null) =>
      invoke<void>("nearby_write", { owner, id, revision, body }),
    share: (enabled: boolean) =>
      invoke<void>("nearby_share", { owner, enabled }),
    close: () => invoke<void>("nearby_close", { owner, view }),
  };
}
