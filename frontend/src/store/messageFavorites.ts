import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import { create } from "zustand";
import {
  messageFavorites,
  type FavoriteMetadata,
  type FavoriteSource,
  type MessageFavorite,
} from "@/lib/api/messageFavorites";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "./ownership";
import { readWithDeadline } from "@/lib/readDeadline";

interface FavoriteState {
  items: MessageFavorite[];
  query: string;
  loading: boolean;
  error: string | null;
  hasMore: boolean;
  reset: () => void;
  load: (
    query: string,
    append?: boolean,
    refresh?: boolean,
    eligible?: () => boolean,
  ) => Promise<void>;
  refresh: (eligible?: () => boolean) => Promise<void>;
  save: (
    source: FavoriteSource,
    metadata: FavoriteMetadata,
  ) => Promise<MessageFavorite>;
  edit: (
    item: MessageFavorite,
    metadata: FavoriteMetadata,
  ) => Promise<MessageFavorite>;
  remove: (item: MessageFavorite) => Promise<void>;
}
/** The capture dependency makes exact owner/runtime lifetime behavior testable. */
export function createMessageFavoritesStore(
  api: Pick<typeof messageFavorites, "list" | "save" | "edit" | "remove">,
  capture: () => { owner: string | null; current: () => boolean },
) {
  let lifetime = 0;
  let request = 0;
  let loadObserver = 0;
  type ReadOwner = {
    owner: string;
    epoch: number;
    query: string;
    current: () => boolean;
  };
  // A UI watchdog does not retire the native list or release its global slot.
  const actualReads = new Set<ReadOwner>();
  let queuedRefresh: (ReadOwner & { eligible?: () => boolean }) | undefined;
  const empty = {
    items: [] as MessageFavorite[],
    query: "",
    loading: false,
    error: null,
    hasMore: false,
  };
  return create<FavoriteState>((set, get) => {
    const matchingRead = (intent: ReadOwner) =>
      [...actualReads].some(
        (read) =>
          read.owner === intent.owner &&
          read.epoch === intent.epoch &&
          read.query === intent.query &&
          read.current(),
      );
    const drainRefresh = () => {
      const intent = queuedRefresh;
      if (!intent) return;
      if (
        intent.epoch !== lifetime ||
        !intent.current() ||
        get().query !== intent.query
      ) {
        queuedRefresh = undefined;
        return;
      }
      if (matchingRead(intent)) return;
      queuedRefresh = undefined;
      void get()
        .refresh(intent.eligible)
        .catch(() => {});
    };
    const mutate = async <T>(operation: (owner: string) => Promise<T>) => {
      const lease = capture();
      const epoch = lifetime;
      if (!lease.owner || !lease.current())
        throw new Error("Session unavailable");
      const result = await operation(lease.owner);
      if (!lease.current() || epoch !== lifetime)
        throw new Error("Session changed");
      // Invalidate observations started before this durable mutation. The caller
      // owns its editor draft; only a successful result may close that editor.
      request++;
      notifySyncInvalidation({
        owner: lease.owner,
        kind: "state",
        origin: "favorites-store",
      });
      await get().refresh();
      if (!lease.current() || epoch !== lifetime)
        throw new Error("Session changed");
      return result;
    };
    return {
      ...empty,
      reset: () => {
        lifetime++;
        request++;
        loadObserver++;
        queuedRefresh = undefined;
        set(empty);
      },
      refresh: (eligible) => {
        const lease = capture();
        if (!lease.owner || !lease.current() || (eligible && !eligible()))
          return Promise.resolve();
        const intent = {
          owner: lease.owner,
          epoch: lifetime,
          query: get().query,
          current: lease.current,
        };
        if (matchingRead(intent)) {
          // A pending mutation refresh retains its own completion policy.
          if (
            !queuedRefresh ||
            queuedRefresh.eligible ||
            !queuedRefresh.current()
          )
            queuedRefresh = { ...intent, eligible };
          return Promise.resolve();
        }
        return get().load(intent.query, false, true, eligible);
      },
      load: async (query, append = false, refresh = false, eligible) => {
        const lease = capture();
        if (!lease.owner || !lease.current()) return;
        if (append && (get().loading || get().query !== query)) return;
        queuedRefresh = undefined;
        const sequence = ++request;
        const observer = ++loadObserver;
        const epoch = lifetime;
        const offset = append ? get().items.length : 0;
        const wanted = refresh ? Math.max(20, get().items.length) : 20;
        set({
          query,
          loading: true,
          error: null,
          ...(!append && !refresh && get().query !== query
            ? { items: [], hasMore: false }
            : {}),
        });
        try {
          const accumulated: MessageFavorite[] = [];
          let hasMore = false;
          do {
            const page = await readWithDeadline(() => {
              // Invoke before tracking so a synchronous throw cannot leak a record.
              const operation = Promise.resolve(
                api.list(lease.owner!, query, offset + accumulated.length, 20),
              );
              const read = {
                owner: lease.owner!,
                epoch,
                query,
                current: lease.current,
              };
              actualReads.add(read);
              const settled = () => {
                actualReads.delete(read);
                // The deadline owner releases its global slot in its next
                // settlement handler. Admit queued work only after that release.
                queueMicrotask(drainRefresh);
              };
              // Both physical outcomes release ownership, even after UI timeout.
              void operation.then(settled, settled).catch(() => {});
              return operation;
            });
            if (!lease.current() || epoch !== lifetime || sequence !== request)
              return;
            if (eligible && !eligible()) {
              set({ loading: false });
              return;
            }
            accumulated.push(...page.items);
            hasMore = page.has_more;
            if (!page.items.length) break;
          } while (refresh && hasMore && accumulated.length < wanted);
          const result = { items: accumulated, has_more: hasMore };
          set({
            items: append
              ? [...get().items, ...result.items].filter(
                  (item, index, all) =>
                    all.findIndex((other) => other.id === item.id) === index,
                )
              : result.items,
            hasMore: result.has_more,
            loading: false,
          });
        } catch (e) {
          // A mutation invalidates result publication, not the latest load's UI
          // watchdog. A newer load/reset still retires this observer independently.
          if (
            lease.current() &&
            epoch === lifetime &&
            observer === loadObserver
          )
            set({
              error: eligible && !eligible() ? null : errorMessage(e),
              loading: false,
            });
        }
      },
      save: (source, metadata) =>
        mutate((owner) => api.save(owner, source, metadata)),
      edit: (item, metadata) =>
        mutate((owner) =>
          api.edit(owner, item.id, item.revision, item.device_id, metadata),
        ),
      remove: (item) =>
        mutate((owner) =>
          api.remove(owner, item.id, item.revision, item.device_id),
        ),
    };
  });
}
export const useMessageFavorites = createMessageFavoritesStore(
  messageFavorites,
  captureRuntimeOwner,
);
