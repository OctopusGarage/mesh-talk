import { Channel, invoke } from "@tauri-apps/api/core";

export interface NearbyPost {
  signed_revision?: string;
  carry_ticket?: string | null;
  digest?: string;
  carry?: boolean | null;
  id: string;
  device: string;
  author: string;
  author_key?: string;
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
  discussions?: boolean;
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

export type DiscussionScope = Exclude<ForumScope, "off">;
export interface DiscussionChoices {
  participate: boolean;
  advertise: boolean;
}
export type Retention = "cached" | "saved" | "relay";
export type ReviewedPost = { device: string; revision: number; ticket: string };
export type RelayCursor = [string, string | null];
export interface ManagedEntry {
  grant: string;
  target: string | null;
  relay: boolean;
  preview: string | null;
  paused: boolean;
  removed: boolean;
  participate: boolean;
  advertise: boolean;
}
export type RelayPage = {
  status: "page";
  generation: string;
  entries: ManagedEntry[];
  more: boolean;
};
export type PullResult = {
  status: "pulled";
  received: number;
  matched: boolean;
  next: number | null;
};
export interface DiscussionComment {
  retention: Retention;
  id: string;
  actor: string;
  mine: boolean;
  deleted: boolean;
  text: string | null;
  reply_to: string | null;
  parent: { actor: string; deleted: boolean; excerpt: string | null } | null;
}
export type DiscussionState =
  | { status: "absent" }
  | { status: "closed" }
  | { status: "conflict" }
  | {
      status: "active";
      scope: DiscussionScope;
      choices: DiscussionChoices;
      grant: string | null;
      generation: string;
      paused: boolean;
      automatic: boolean;
      comments: DiscussionComment[];
      next: string | null;
    };
export type DiscussionWrite =
  | {
      kind: "retain";
      grant: string;
      target: string;
      generation: string;
      expected: Retention;
      desired: Retention;
      also_post: ReviewedPost | null;
    }
  | { kind: "comment"; text: string; reply_to: string | null }
  | { kind: "delete"; target: string };
export type DiscussionAction =
  | { kind: "join"; device: string }
  | { kind: "pull"; device: string; after: number }
  | { kind: "choices"; generation: string; choices: DiscussionChoices }
  | { kind: "refresh" }
  | (DiscussionWrite & { intent: string });

export function nearbyApi(owner: string, view: string) {
  const readers = new Set<(privacy: boolean) => void>();
  function invalidateDiscussion(privacy = false) {
    for (const reader of readers) reader(privacy);
  }
  const target = (post: Pick<NearbyPost, "id" | "author_key">) => ({
    owner,
    view,
    authorKey: post.author_key,
    id: post.id,
  });
  return {
    view,
    invalidateDiscussion,
    onDiscussion: (read: (privacy: boolean) => void) => {
      readers.add(read);
      return () => {
        readers.delete(read);
      };
    },
    discussion: (
      post: Pick<NearbyPost, "id" | "author_key">,
      after: string | null,
    ) =>
      invoke<DiscussionState>("nearby_discussion", {
        ...target(post),
        action: { kind: "read", after },
      }),
    reviewRelayPost: (post: NearbyPost, reviewed: ReviewedPost) =>
      invoke<{ status: "reviewed"; bytes: number }>("nearby_discussion", {
        ...target(post),
        action: { kind: "review_post", post: reviewed },
      }),
    relayPage: (controls: boolean, after: RelayCursor | null) =>
      invoke<RelayPage>("nearby_relays", {
        owner,
        view,
        action: { kind: "list", controls, after },
      }),
    stopRelay: (row: ManagedEntry, generation: string, forget: boolean) =>
      invoke<{ status: "saved" }>("nearby_relays", {
        owner,
        view,
        action: {
          kind: "stop",
          grant: row.grant,
          target: row.target,
          generation,
          forget,
        },
      }),
    trimComments: () =>
      invoke<{ status: "trimmed"; removed: number }>("nearby_relays", {
        owner,
        view,
        action: { kind: "trim" },
      }),
    actOnDiscussion: (post: NearbyPost, action: DiscussionAction) =>
      invoke<{ status: "saved"; id: string | null } | PullResult>(
        "nearby_discussion",
        {
          ...target(post),
          action,
        },
      ),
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
    carry: (
      device: string,
      id: string,
      revision: number,
      enabled: boolean,
      ticket?: string | null,
    ) =>
      invoke<void>("nearby_personal", {
        owner,
        view,
        change: { kind: "carry", device, id, revision, enabled, ticket },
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
        signed_revision?: string;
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
      discussion?: DiscussionScope,
    ) =>
      invoke<void>("nearby_write", {
        ...(discussion ? { view, discussion } : {}),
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
      const discussion = new Channel<null>();
      discussion.onmessage = () => invalidateDiscussion();
      await invoke<void>("nearby_watch", { owner, view, updates, discussion });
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
