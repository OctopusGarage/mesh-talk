import { AVATAR_URL_LIMIT, presetToAvatarDataUrl } from "@/lib/avatarImage";
import { create } from "zustand";
import { avatars as avatarsApi } from "@/lib/api";
import { captureRuntimeOwner } from "./ownership";
import { useAuth } from "./auth";
import { readWithDeadline } from "@/lib/readDeadline";

/**
 * Custom avatars slice. A user can set a profile photo for themselves or any contact,
 * replacing the deterministic IdentityGlyph wherever that identity renders.
 *
 * Two sources, by id (account_id / channel_id):
 * - `local`: private photos the user chose, synchronized within the account. These are
 *   local overrides — a contact photo you chose for someone, or your own photo.
 * - `received`: avatars peers PROPAGATED to us via signed profiles (persisted by the node,
 *   keyed by account id). These let `useAvatar(account_id)` show a contact's chosen photo.
 *
 * PRECEDENCE: a `local` override wins for contacts. A signed update from a linked
 * device replaces the old local copy of our own avatar.
 */

interface AvatarsState {
  owner: string | null;
  setOwner: (owner: string | null) => void;
  /** Locally-set overrides: id -> data-URL. */
  local: Record<string, string>;
  /** Received peer avatars: account_id -> data-URL. */
  received: Record<string, string>;
  /** A durable signed profile exists for our account, including a clear tombstone. */
  ownProfileSeen: boolean;
  /** This user's own account id, so `setAvatar` knows when to publish to peers. */
  ownId: string;
  /** Tell the store which id is "us" (set once the node resolves the account id). */
  setOwnId: (id: string) => void;
  /** Load the persisted LOCAL avatar table from the backend (called on app start). */
  load: (current?: () => boolean) => Promise<boolean>;
  /** Resolve our current signed profile before migrating an old local photo. */
  loadPeers: (current?: () => boolean) => Promise<boolean>;
  /** Merge one received peer avatar (from the live `profile-received` event). */
  mergeReceived: (id: string, dataUrl: string | null) => void;
  /**
   * Set (dataUrl) or clear (null) the LOCAL avatar for an id — optimistic + persist. When
   * the id is our own account id, also publish the change to peers as a signed profile.
   */
  setAvatar: (id: string, dataUrl: string | null) => Promise<void>;
  /**
   * Re-publish our persisted own avatar to peers on login. The node only re-broadcasts a
   * profile to freshly-discovered peers if it's holding our current one in memory, and that
   * cache is empty after a restart — so without this, a contact discovered after we relaunch
   * never gets our photo until we manually re-set it. Re-asserting on boot fixes that.
   */
  reassertOwn: (
    current?: () => boolean,
    peersLoaded?: boolean,
  ) => Promise<void>;
}

/** Stable empty map so a "no avatars yet" load keeps a constant ref. */
const EMPTY: Record<string, string> = {};
// Current-value cache budgets match the core's admitted profile cohort. UTF-16
// is charged before insertion; completed receipt pages never accumulate payloads
// beyond this cache even if a producer supplies a larger sequence of identities.
const MAX_RECEIVED_AVATARS = 1024;
const MAX_RECEIVED_AVATAR_BYTES = 64 * 1024 * 1024;
function boundedReceived(values: Record<string, string>, ownId: string) {
  const ids = Object.keys(values);
  let bytes = ids.reduce((total, id) => total + values[id].length * 2, 0);
  let rows = ids.length;
  for (const id of ids) {
    if (rows <= MAX_RECEIVED_AVATARS && bytes <= MAX_RECEIVED_AVATAR_BYTES)
      break;
    if (id === ownId && values[id].length * 2 <= MAX_RECEIVED_AVATAR_BYTES)
      continue;
    bytes -= values[id].length * 2;
    rows--;
    delete values[id];
  }
  return values;
}
let localRevision = 0;
let receivedRevision = 0;
let pendingWrite: Promise<void> = Promise.resolve();
const latestIntents = new Map<string, number>();
const pendingEdits = new Map<
  string,
  { revision: number; dataUrl: string | null; current: () => boolean }
>();

/** Finishing a write also invalidates snapshots captured while it was pending. */
function finishEdit(id: string, revision: number) {
  if (pendingEdits.get(id)?.revision !== revision) return;
  pendingEdits.delete(id);
  localRevision++;
}

export const useAvatars = create<AvatarsState>((set, get) => ({
  owner: null,
  setOwner: (owner) => {
    if (get().owner === owner) return;
    localRevision++;
    receivedRevision++;
    pendingEdits.clear();
    latestIntents.clear();
    set({
      owner,
      local: EMPTY,
      received: EMPTY,
      ownId: "",
      ownProfileSeen: false,
    });
  },
  local: EMPTY,
  received: EMPTY,
  ownProfileSeen: false,
  ownId: "",

  setOwnId: (id) => {
    if (get().ownId !== id) {
      localRevision++;
      receivedRevision++;
      pendingEdits.clear();
      latestIntents.clear();
      set({ ownId: id, local: EMPTY, received: EMPTY, ownProfileSeen: false });
    }
  },

  load: async (current = () => true) => {
    const lease = captureRuntimeOwner();
    const revision = localRevision;
    if (!lease.current() || !current()) return false;
    try {
      const local =
        (await readWithDeadline(() =>
          avatarsApi.get(lease.owner!, get().ownId || undefined),
        )) ?? EMPTY;
      if (
        lease.current() &&
        current() &&
        get().owner === lease.owner &&
        revision === localRevision
      ) {
        const merged = { ...local };
        for (const [id, edit] of pendingEdits) {
          if (!edit.current()) continue;
          if (edit.dataUrl) merged[id] = edit.dataUrl;
          else delete merged[id];
        }
        if (
          get().ownProfileSeen &&
          get().ownId &&
          !pendingEdits.has(get().ownId)
        )
          delete merged[get().ownId];
        set({ local: merged });
        return true;
      }
    } catch {
      // avatars are local UI personalization; a load failure is non-fatal.
    }
    return false;
  },

  loadPeers: async (current = () => true) => {
    const lease = captureRuntimeOwner();
    const revision = localRevision;
    const peerRevision = receivedRevision;
    if (!lease.current() || !current()) return false;
    try {
      const ownId = get().ownId;
      if (!ownId) return false;
      const profile = await readWithDeadline(() =>
        avatarsApi.peer(lease.owner!, ownId),
      );
      if (
        lease.current() &&
        current() &&
        get().owner === lease.owner &&
        revision === localRevision &&
        peerRevision === receivedRevision
      ) {
        if (get().ownId !== ownId) return false;
        if (profile?.account_id === ownId)
          get().mergeReceived(ownId, profile.avatar);
        return true;
      }
    } catch {
      // the node may not be ready yet; the live event still fills `received`.
    }
    return false;
  },

  mergeReceived: (id, dataUrl) => {
    receivedRevision++;
    const expectedAccount = get().ownId;
    const lease = captureRuntimeOwner();
    const own =
      id === get().ownId && lease.current() && get().owner === lease.owner;
    const replaceOwn = own && !pendingEdits.has(id);
    set((s) => {
      const next = { ...s.received };
      if (dataUrl) next[id] = dataUrl;
      else delete next[id];
      boundedReceived(next, s.ownId);
      if (!replaceOwn) return { received: next };
      const local = { ...s.local };
      delete local[id];
      return { received: next, local, ownProfileSeen: true };
    });
    if (!replaceOwn) return;
    const revision = ++localRevision;
    pendingEdits.set(id, { revision, dataUrl: null, current: lease.current });
    const task = pendingWrite.then(async () => {
      if (!lease.current()) return;
      try {
        await avatarsApi.set(
          lease.owner!,
          id,
          null,
          expectedAccount || undefined,
        );
      } finally {
        finishEdit(id, revision);
      }
    });
    pendingWrite = task.catch(() => {});
  },

  setAvatar: async (id, dataUrl) => {
    const lease = captureRuntimeOwner();
    const ownId = get().ownId;
    if (!lease.current() || get().owner !== lease.owner) return;
    if (
      id === ownId &&
      dataUrl &&
      (dataUrl.length > AVATAR_URL_LIMIT ||
        new TextEncoder().encode(dataUrl).length > AVATAR_URL_LIMIT)
    )
      throw new Error("Avatar exceeds the profile transfer limit");
    const revision = ++localRevision;
    pendingEdits.set(id, { revision, dataUrl, current: lease.current });
    latestIntents.set(id, revision);
    if (id === ownId) {
      receivedRevision++;
      set((s) => {
        const received = { ...s.received };
        delete received[id];
        return { received, ownProfileSeen: false };
      });
    }
    // Optimistic: update the local mirror immediately so every identity spot re-renders.
    set((s) => {
      const next = { ...s.local };
      if (dataUrl) next[id] = dataUrl;
      else delete next[id];
      return { local: next };
    });
    const currentEdit = () =>
      lease.current() && pendingEdits.get(id)?.revision === revision;
    // Native writes snapshot the full avatar table. Keep their completion order aligned
    // with the user's edits, including changes to different contacts.
    const task = pendingWrite.then(async () => {
      if (!lease.current()) return;
      let publishingOwn = false;
      try {
        await avatarsApi.set(lease.owner!, id, dataUrl, ownId || undefined);
        // Setting/clearing OUR OWN avatar propagates it to peers (signed profile).
        if (currentEdit() && id === ownId) {
          publishingOwn = true;
          await avatarsApi.publish(lease.owner!, ownId, dataUrl);
        }
      } catch (error) {
        // Reconcile a current failure before reporting it. An older request
        // cannot roll back or report an error over a newer user intent.
        if (currentEdit()) {
          finishEdit(id, revision);
          // The mirror already contains the attempted photo when publishing
          // fails. Only the signed profile knows whether that edit committed.
          const latest = () =>
            lease.current() && latestIntents.get(id) === revision;
          if (publishingOwn) await get().loadPeers(latest);
          else await get().load(latest);
          if (latest()) throw error;
        }
      } finally {
        finishEdit(id, revision);
      }
    });
    pendingWrite = task.catch(() => {});
    await task;
  },

  reassertOwn: async (current = () => true, peersLoaded = false) => {
    const lease = captureRuntimeOwner();
    const ownId = get().ownId;
    const active = () => lease.current() && current();
    if (!active()) return;
    // Ensure the persisted local table is loaded, then re-publish our own avatar (if any)
    // so the node holds it again and propagates it to peers (including ones we discover
    // later this session).
    await get().load(active);
    if (!active()) return;
    const revision = localRevision;
    if (!peersLoaded && !(await get().loadPeers(active))) return;
    // Applying a signed snapshot queues removal of the old private mirror.
    // Let that write finish before capturing the repair's revision.
    if (
      get().ownProfileSeen &&
      (get().received[ownId]?.length ?? 0) > AVATAR_URL_LIMIT
    )
      await pendingWrite;
    if (!active() || get().ownId !== ownId) return;
    const signed = get().ownProfileSeen;
    if (!signed && revision !== localRevision) return;
    const repairRevision = localRevision;
    const mine = signed ? get().received[ownId] : get().local[ownId];
    if (!ownId || !mine || pendingEdits.has(ownId)) return;
    const oversized = mine.length > AVATAR_URL_LIMIT;
    if (signed && !oversized) return;
    // Repair only our own oversized legacy image, once on identity load.
    // Never fetch a remote URL from a received profile or overwrite a new edit.
    const unchanged = () =>
      active() &&
      repairRevision === localRevision &&
      get().ownId === ownId &&
      signed === get().ownProfileSeen &&
      !pendingEdits.has(ownId) &&
      (signed ? get().received[ownId] : get().local[ownId]) === mine;
    const task = pendingWrite.then(async () => {
      if (unchanged()) {
        try {
          if (oversized && !/^data:image\/(jpeg|png|webp);base64,/i.test(mine))
            return;
          const photo = oversized
            ? await presetToAvatarDataUrl(mine, "cover")
            : mine;
          if (!unchanged()) return;
          await avatarsApi.publish(lease.owner!, ownId, photo);
          if (oversized && unchanged()) get().mergeReceived(ownId, photo);
        } catch {
          // A later startup or edit will retry publication.
        }
      }
    });
    pendingWrite = task.catch(() => {});
    await task;
  },
}));

/**
 * Subscribe to one identity's avatar by id: a LOCAL override wins, else the avatar a peer
 * propagated to us. Returns a stable string|undefined so a component only re-renders when
 * this id's photo actually changes.
 */
export function useAvatar(id: string | undefined): string | undefined {
  const owner = useAuth((s) => s.user?.id);
  return useAvatars((s) =>
    id && s.owner === owner ? (s.local[id] ?? s.received[id]) : undefined,
  );
}
