import { Channel, invoke } from "@tauri-apps/api/core";

export interface NearbyPost {
  digest?: string;
  carry?: boolean | null;
  id: string;
  device: string;
  author: string;
  revision: number;
  preview: string;
  owned: boolean;
  cached: boolean;
  stale?: boolean;
  carrier?: string | null;
  updated: number;
}
export type ForumScope = "off" | "lan" | "all_eligible";
export interface NearbyFavorite {
  post: NearbyPost;
  withdrawn: boolean;
  note?: string;
  current?: boolean;
  saved_revision: number | null;
  saved_digest: string | null;
  images?: string[];
  markdown?: boolean;
  body: string | null;
}
export interface NearbyBoardQuery {
  post?: string;
  recent: boolean;
  author: string | null;
}
export interface NearbyBoard {
  hosting?: boolean;
  workspace?: {
    draft: string | null;
    seen: [string, string, number][];
    history: boolean;
  };
  scope?: ForumScope;
  more: boolean;
  sharing: boolean;
  peers: string[];
  posts: NearbyPost[];
}

export function nearbyApi(owner: string, view: string) {
  return {
    board: (open: boolean, offset: number, query?: NearbyBoardQuery) =>
      invoke<NearbyBoard>("nearby_board", {
        owner,
        view,
        open,
        offset,
        ...(query ? { query } : {}),
      }),
    replaceDraft: (previous: string | null, draft: string | null) =>
      invoke<void>("nearby_personal", {
        owner,
        view,
        change: { kind: "draft", previous, draft },
      }),
    carry: (device: string, id: string, revision: number, enabled: boolean) =>
      invoke<void>("nearby_personal", {
        owner,
        view,
        change: { kind: "carry", device, id, revision, enabled },
      }),
    markRead: (author: string, id: string, revision: number) =>
      invoke<void>("nearby_personal", {
        owner,
        view,
        change: { kind: "read", author, id, revision },
      }),
    refresh: (device: string, before: number | null = null) =>
      invoke<{ next: number | null }>("nearby_refresh", {
        owner,
        view,
        device,
        before,
      }),
    read: (device: string, id: string, author?: string) =>
      invoke<{
        body: string;
        revision: number;
        digest?: string | null;
        images?: string[];
        markdown?: boolean;
      }>("nearby_read", {
        owner,
        view,
        device,
        author,
        id,
      }),
    write: (
      id: string,
      revision: number,
      body: string | null,
      images: string[] = [],
      markdown = false,
    ) =>
      invoke<void>("nearby_write", {
        owner,
        id,
        revision,
        body,
        ...(images.length ? { images } : {}),
        ...(markdown ? { markdown } : {}),
      }),
    droppedImage: (path: string) =>
      invoke<ArrayBuffer>("nearby_dropped_image", { owner, view, path }),
    share: (enabled: boolean) =>
      invoke<void>("nearby_share", { owner, enabled }),
    watch: async (onChange: (device: string | null) => void) => {
      const updates = new Channel<string | null>();
      updates.onmessage = onChange;
      await invoke<void>("nearby_watch", { owner, view, updates });
    },
    hosting: (scope: ForumScope, hosting: boolean) =>
      invoke<void>("nearby_scope", { owner, scope, hosting }),
    scope: (scope: ForumScope) =>
      invoke<void>("nearby_scope", { owner, scope }),
    bookmark: (device: string, id: string) =>
      invoke<void>("nearby_bookmark", { owner, device, id }),
    saveNote: (author: string, id: string, note: string, expected: string) =>
      invoke<boolean>("nearby_set_saved_note", {
        owner,
        author,
        id,
        note,
        expected,
      }),
    stopSavedCarry: (author: string, id: string) =>
      invoke<void>("nearby_stop_saved_carry", { owner, author, id }),
    removeBookmark: (
      author: string,
      id: string,
      expectedNote: string,
      expectedCopy: [number, string] | null,
    ) =>
      invoke<boolean>("nearby_remove_bookmark", {
        owner,
        author,
        id,
        expectedNote,
        expectedCopy,
      }),
    cacheBytes: () => invoke<number>("nearby_cache_bytes", { owner }),
    clearCache: () => invoke<void>("nearby_clear_cache", { owner }),
    favorites: (offset: number) =>
      invoke<[NearbyFavorite[], boolean]>("nearby_favorites", {
        owner,
        offset,
      }),
    favorite: (author: string, id: string) =>
      invoke<NearbyFavorite | null>("nearby_favorite", { owner, author, id }),
    conflicts: (id: string) =>
      invoke<{ head: string; body: string; markdown: boolean }[]>(
        "nearby_conflicts",
        {
          owner,
          id,
        },
      ),
    conflictImages: (id: string, head: string) =>
      invoke<string[]>("nearby_conflict_images", { owner, id, head }),
    resolve: (
      id: string,
      heads: string[],
      body: string,
      markdown = false,
      images: string[] = [],
    ) =>
      invoke<void>("nearby_resolve", {
        owner,
        id,
        heads,
        body,
        markdown,
        ...(images.length ? { images } : {}),
      }),
    close: () => invoke<void>("nearby_close", { owner, view }),
  };
}
