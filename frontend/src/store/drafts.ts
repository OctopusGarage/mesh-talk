import { create } from "zustand";
import { readWithDeadline } from "@/lib/readDeadline";
import { draftsApi } from "@/lib/api/drafts";
import type { DraftChange, DraftVersion } from "@/lib/api/drafts";
import type { MessageProtection } from "@/lib/types";
import { captureRuntimeOwner, currentRuntimeAccountId } from "./ownership";

type Scope = [owner: string, generation: number, key: string];
interface DraftAdmissionResult {
  accepted: boolean;
  applyClear?: () => boolean;
}
// Renderer-only. Never serialize file handles, unaccepted text or in-flight work.
export interface ComposerRecovery {
  files: { file: File; key: number; capture?: boolean }[];
  rejected: { text: string; protection?: MessageProtection }[];
  sendFailed?: boolean;
  transfer?: symbol;
  fileFailure?: {
    reason?: import("@/features/chat/attachments/attachmentBatch").AttachmentBatchError["reason"];
    partial: boolean;
    keys: number[];
  };
}
export function retainRejected(
  old: ComposerRecovery["rejected"],
  text: string,
  protection?: MessageProtection,
) {
  return old.length >= 4 ||
    old.some((copy) => copy.text === text && copy.protection === protection)
    ? old
    : [...old, { text, protection }];
}
export const emptyRecovery: ComposerRecovery = { files: [], rejected: [] };
interface DraftState {
  recovery: ReadonlyMap<string, ComposerRecovery>;
  updateRecovery: (
    ...args: [...Scope, edit: (previous: ComposerRecovery) => ComposerRecovery]
  ) => void;
  owner: string | null;
  generation: number;
  texts: Record<string, string>;
  protections: Record<string, MessageProtection>;
  pending: Record<string, boolean>;
  loaded: boolean;
  error: "load" | "save" | "conflict" | null;
  start: (
    owner: string,
    generation: number,
    accountId?: string,
  ) => Promise<void>;
  refresh: () => Promise<void>;
  reset: () => void;
  discard: (...args: Scope) => void;
  edit: (...args: [...Scope, text: string]) => void;
  setProtection: (
    ...args: [...Scope, protection: MessageProtection | undefined]
  ) => void;
  captureRevision: (...args: Scope) => () => boolean;
  touch: (...args: Scope) => void;
  captureProtection: (...args: Scope) => {
    protection?: MessageProtection;
    stage: () => void;
    accept: () => (() => boolean) | undefined;
  };
  admit: (
    ...args: [...Scope, text: string, submit: () => Promise<boolean>]
  ) => Promise<DraftAdmissionResult> | null;
  flush: (resolve?: "keep-local") => Promise<void>;
  /** Recheck an awaited write at the synchronous session handoff. */
  isFlushCurrent: (acknowledged: Promise<void>) => boolean;
}

/** Owns durable text/policy and transient admission; none of its callbacks cross sessions. */
export function createDraftStore(api: Pick<typeof draftsApi, "load" | "save">) {
  let epoch = 0;
  let session = "";
  const admissions = new Map<string, { edited: boolean }>();
  const conflicts = new Set<string>();
  let dirty = false;
  let revisions: Record<string, number> = {};
  // File edits invalidate editor callbacks but never cancel a queued text write.
  let writeRevisions: Record<string, number> = {};
  let versions: Record<string, DraftVersion> = {};
  let dirtyKeys = new Set<string>();
  let accountId: string | undefined;
  let refreshRequest = 0;
  let idle: ReturnType<typeof setTimeout> | undefined;
  let writes = Promise.resolve();
  const cancelTimers = () => {
    clearTimeout(idle);
    idle = undefined;
  };
  return create<DraftState>((set, get) => {
    const current = (owner: string, generation: number) => {
      const state = get();
      return (
        state.loaded && state.owner === owner && state.generation === generation
      );
    };
    const touch = (key: string, persisted = true) => {
      revisions[key] = (revisions[key] ?? 0) + 1;
      if (persisted) writeRevisions[key] = revisions[key];
    };
    const captureRevision = (
      owner: string,
      generation: number,
      key: string,
    ) => {
      const run = epoch;
      const revision = revisions[key] ?? 0;
      return () =>
        epoch === run &&
        current(owner, generation) &&
        (revisions[key] ?? 0) === revision;
    };
    const clearedDraft = (owner: string, generation: number, key: string) => {
      const unchanged = captureRevision(owner, generation, key);
      return () => unchanged() && !get().texts[key] && !get().protections[key];
    };
    const clearRejection = (owner: string, generation: number, key: string) => {
      if (get().recovery.get(key)?.sendFailed)
        get().updateRecovery(owner, generation, key, (old) => ({
          ...old,
          sendFailed: false,
        }));
    };
    const locallyChanged = (key: string) => {
      const admission = admissions.get(key);
      if (admission) admission.edited = true;
      touch(key);
      dirtyKeys.add(key);
    };
    const changed = (immediate = false) => {
      dirty = true;
      cancelTimers();
      idle = setTimeout(() => void get().flush(), 10000);
      if (immediate) void get().flush();
    };
    return {
      recovery: new Map(),
      updateRecovery: (owner, generation, key, edit) => {
        if (!current(owner, generation)) return;
        const previous = get().recovery.get(key) ?? emptyRecovery;
        const next = edit(previous);
        if (previous === next) return;
        const recovery = new Map(get().recovery);
        if (
          next.files.length ||
          next.rejected.length ||
          next.sendFailed ||
          next.transfer
        )
          recovery.set(key, next);
        else recovery.delete(key);
        set({ recovery });
      },
      owner: null,
      generation: 0,
      texts: {},
      protections: {},
      pending: {},
      loaded: false,
      error: null,
      discard: (owner, generation, key) => {
        if (get().owner !== owner || get().generation !== generation) return;
        touch(key);
        admissions.delete(key);
        dirtyKeys.delete(key);
        if (
          conflicts.delete(key) &&
          !conflicts.size &&
          get().error === "conflict"
        )
          set({ error: null });
        const { texts, protections, pending } = get();
        const recovery = new Map(get().recovery);
        recovery.delete(key);
        const nextTexts = { ...texts };
        delete nextTexts[key];
        const nextProtections = { ...protections };
        delete nextProtections[key];
        const nextPending = { ...pending };
        delete nextPending[key];
        set({
          recovery,
          texts: nextTexts,
          protections: nextProtections,
          pending: nextPending,
        });
      },
      reset: () => {
        epoch++;
        admissions.clear();
        conflicts.clear();
        cancelTimers();
        dirty = false;
        revisions = {};
        writeRevisions = {};
        versions = {};
        dirtyKeys = new Set();
        accountId = undefined;
        session = "";
        writes = Promise.resolve();
        set({
          recovery: new Map(),
          owner: null,
          texts: {},
          protections: {},
          pending: {},
          loaded: false,
          error: null,
        });
      },
      start: async (owner, generation, currentAccount) => {
        get().reset();
        accountId = currentAccount;
        const run = epoch;
        set({ owner, generation });
        try {
          const snapshot = await readWithDeadline(() =>
            api.load(owner, currentAccount),
          );
          if (epoch !== run) return;
          if (snapshot.account_id && snapshot.account_id !== currentAccount)
            throw new Error("Draft account changed");
          session = snapshot.session;
          versions = snapshot.versions ?? {};
          const texts = { ...snapshot.drafts };
          const protections = { ...(snapshot.protections ?? {}) };
          for (const key of Object.keys(revisions)) {
            // A touched key belongs to the current local view, including an
            // absent key discarded while this initial snapshot was in flight.
            if (get().texts[key]) texts[key] = get().texts[key];
            else delete texts[key];
            if (get().protections[key])
              protections[key] = get().protections[key];
            else delete protections[key];
          }
          set({ texts, protections, loaded: true });
        } catch {
          if (epoch === run) set({ error: "load" });
        }
      },
      refresh: async () => {
        const run = epoch;
        const request = ++refreshRequest;
        const readRevisions = { ...revisions };
        const dirtyAtRead = [...dirtyKeys];
        const owner = get().owner;
        if (!owner || !get().loaded) return;
        try {
          const snapshot = await readWithDeadline(() =>
            api.load(owner, accountId),
          );
          if (
            epoch !== run ||
            request !== refreshRequest ||
            snapshot.session !== session ||
            (snapshot.account_id && snapshot.account_id !== accountId)
          )
            return;
          const texts = { ...snapshot.drafts };
          const protections = { ...(snapshot.protections ?? {}) };
          const nextVersions = { ...(snapshot.versions ?? {}) };
          for (const key of new Set([
            ...dirtyAtRead,
            ...dirtyKeys,
            ...Object.keys(get().pending),
            ...Object.keys(revisions).filter(
              (key) => revisions[key] !== readRevisions[key],
            ),
          ])) {
            if (get().texts[key]) texts[key] = get().texts[key];
            else delete texts[key];
            if (get().protections[key])
              protections[key] = get().protections[key];
            else delete protections[key];
            if (versions[key]) nextVersions[key] = versions[key];
            else delete nextVersions[key];
          }
          for (const key of new Set([
            ...Object.keys(get().texts),
            ...Object.keys(texts),
            ...Object.keys(get().protections),
            ...Object.keys(protections),
          ])) {
            if (
              get().texts[key] !== texts[key] ||
              get().protections[key] !== protections[key]
            ) {
              // Linked changes retire the inline error, but the rejected
              // local copy still belongs to this conversation and policy.
              const failed = get().texts[key]?.trim();
              const policy = get().protections[key];
              if (failed && get().recovery.get(key)?.sendFailed)
                get().updateRecovery(owner, get().generation, key, (old) => ({
                  ...old,
                  sendFailed: false,
                  rejected: retainRejected(old.rejected, failed, policy),
                }));
              else clearRejection(owner, get().generation, key);
              touch(key);
            }
          }
          versions = nextVersions;
          set({ texts, protections });
        } catch {
          /* Retain the last readable snapshot and all local edits. */
        }
      },
      edit: (owner, generation, key, text) => {
        if (!current(owner, generation) || (get().texts[key] ?? "") === text)
          return;
        clearRejection(owner, generation, key);
        const texts = { ...get().texts };
        if (text) texts[key] = text;
        else delete texts[key];
        locallyChanged(key);
        set({ texts });
        changed(!text);
      },
      setProtection: (owner, generation, key, protection) => {
        if (
          !current(owner, generation) ||
          get().protections[key] === protection
        )
          return;
        const protections = { ...get().protections };
        if (protection) protections[key] = protection;
        else delete protections[key];
        locallyChanged(key);
        set({ protections });
        changed(!protection);
      },
      captureRevision,
      touch: (owner, generation, key) => {
        if (current(owner, generation)) touch(key, false);
      },
      captureProtection: (owner, generation, key) => {
        let unchanged = captureRevision(owner, generation, key);
        const protection = current(owner, generation)
          ? get().protections[key]
          : undefined;
        return {
          protection,
          stage: () => {
            // The capture's own insertion invalidates older completions. It
            // cannot adopt a draft already edited since capture began.
            const original = unchanged();
            if (!current(owner, generation)) return;
            touch(key, false);
            if (original) unchanged = captureRevision(owner, generation, key);
          },
          accept: () => {
            if (!unchanged() || get().texts[key]) return undefined;
            get().setProtection(owner, generation, key, undefined);
            // This completion only resets the mounted protection selection.
            // Later text edits do not reinstall protection; a new policy or session does.
            const run = epoch;
            return () =>
              epoch === run &&
              current(owner, generation) &&
              !get().protections[key];
          },
        };
      },
      admit: (owner, generation, key, text, submit) => {
        if (
          !current(owner, generation) ||
          get().pending[key] ||
          !text.trim() ||
          (get().texts[key] ?? "").trim() !== text.trim()
        )
          return null;
        const run = epoch;
        const revision = revisions[key] ?? 0;
        const protection = get().protections[key];
        const ticket = { edited: false };
        admissions.set(key, ticket);
        clearRejection(owner, generation, key);
        set({ pending: { ...get().pending, [key]: true } });
        const finish = (accepted: boolean): DraftAdmissionResult => {
          if (epoch !== run || !current(owner, generation)) return { accepted };
          if (admissions.get(key) !== ticket) return { accepted };
          admissions.delete(key);
          const pending = { ...get().pending };
          delete pending[key];
          if (
            !accepted &&
            (get().texts[key]?.trim() !== text.trim() ||
              get().protections[key] !== protection)
          ) {
            get().updateRecovery(owner, generation, key, (old) => ({
              ...old,
              rejected: retainRejected(old.rejected, text.trim(), protection),
            }));
          } else if (!accepted && !ticket.edited)
            get().updateRecovery(owner, generation, key, (old) => ({
              ...old,
              sendFailed: true,
            }));
          // Adding a file invalidates the captured image policy but does not
          // turn already accepted text into a new unsent message.
          const cleared = accepted && !ticket.edited;
          if (cleared) {
            const texts = { ...get().texts };
            const protections = { ...get().protections };
            delete texts[key];
            if ((revisions[key] ?? 0) === revision) delete protections[key];
            locallyChanged(key);
            set({ texts, protections, pending });
            changed(true);
          } else set({ pending });
          return {
            accepted,
            applyClear: cleared
              ? clearedDraft(owner, generation, key)
              : undefined,
          };
        };
        try {
          return submit().then(finish, () => finish(false));
        } catch {
          return Promise.resolve(finish(false));
        }
      },
      // A newly admitted send can queue its own clear behind an older
      // flush. The chain also changes on reset. Unqueued edits keep their
      // dirty key until acknowledged, even if the write itself succeeded.
      isFlushCurrent: (acknowledged) =>
        acknowledged === writes &&
        !dirty &&
        dirtyKeys.size === 0 &&
        !get().error,
      flush: (resolve) => {
        cancelTimers();
        const { owner, texts, protections, loaded } = get();
        if (
          (!dirty && !(resolve === "keep-local" && conflicts.size)) ||
          !owner ||
          !loaded
        )
          return writes;
        dirty = false;
        const run = epoch;
        const savedSession = session;
        const savedAccount = accountId;
        if (resolve === "keep-local") conflicts.clear();
        const keys = [...dirtyKeys].filter((key) => !conflicts.has(key));
        const savedRevisions = { ...writeRevisions };
        writes = writes.then(async () => {
          if (epoch !== run) return;
          const currentKeys = keys.filter(
            (key) =>
              !conflicts.has(key) &&
              writeRevisions[key] === savedRevisions[key],
          );
          if (!currentKeys.length) {
            if (conflicts.size) dirty = true;
            return;
          }
          try {
            const changes: Record<string, DraftChange> = Object.fromEntries(
              currentKeys.map((key) => [
                key,
                {
                  text: texts[key] ?? "",
                  ...(protections[key] ? { protection: protections[key] } : {}),
                  expected: versions[key] ?? null,
                },
              ]),
            );
            const snapshot = savedAccount
              ? await api.save(
                  owner,
                  savedSession,
                  texts,
                  protections,
                  savedAccount,
                  changes,
                )
              : await api.save(
                  owner,
                  savedSession,
                  get().texts,
                  get().protections,
                );
            if (epoch === run) {
              if (snapshot?.versions)
                for (const key of currentKeys) {
                  if (snapshot.versions[key])
                    versions[key] = snapshot.versions[key];
                  else delete versions[key];
                }
              for (const key of snapshot?.conflicts ?? [])
                if (dirtyKeys.has(key) && currentKeys.includes(key))
                  conflicts.add(key);
              for (const key of currentKeys)
                if (
                  !conflicts.has(key) &&
                  writeRevisions[key] === savedRevisions[key]
                )
                  dirtyKeys.delete(key);
              if (conflicts.size) {
                dirty = true;
                set({ error: "conflict" });
                return;
              }
              if (get().texts === texts && get().protections === protections)
                dirty = false;
              set({ error: null });
            }
          } catch {
            if (epoch === run) {
              dirty = true;
              set({ error: conflicts.size ? "conflict" : "save" });
            }
          }
        });
        return writes;
      },
    };
  });
}

export const useDrafts = createDraftStore(draftsApi);

/** Explicit kept-source action; ordinary account startup never imports local legacy drafts. */
export async function publishDraftsBeforeLink(owner: string) {
  const lease = captureRuntimeOwner();
  const account = currentRuntimeAccountId();
  const current = () =>
    lease.owner === owner &&
    lease.current() &&
    currentRuntimeAccountId() === account;
  if (!account || !current()) throw new Error("Draft account is not ready");
  await useDrafts.getState().flush();
  if (!current()) throw new Error("Draft account changed");
  if (useDrafts.getState().error)
    throw new Error("Unfinished drafts could not be saved");
  const result = await draftsApi.publishLegacy(owner, account);
  if (!current()) throw new Error("Draft account changed");
  await useDrafts.getState().refresh();
  return result;
}
