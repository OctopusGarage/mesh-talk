import {
  nativeDownloads,
  openDownloadProjection,
  writeDownloadQueue,
} from "./downloadProjection";
import { onIncomingFileDismissed } from "@/lib/incomingFileDismissal";
import { create } from "zustand";
import { chat } from "@/lib/api";
import { effectiveDownloadDir } from "@/lib/download";
import { errorMessage } from "@/lib/error";
import {
  installDownloadPaths,
  clearDownloadPaths,
  rememberSavedDownloadForOwner,
  savedDownloadPath,
  manualRecovery,
} from "@/lib/savedDownloads";
import { captureChatOwnership, useChat, type IncomingFile } from "@/store/chat";
import {
  useFileAvailability,
  watchFileAvailability,
  refreshFileAvailability,
  markUnavailableFileError,
} from "@/store/fileAvailability";

// Native exports outlive React effects. Keep the owner lock and completion signal
// outside a worker so a ready/reconnect transition cannot export the same bytes twice.
const ownerOperations = new Map<string, string>();
const ownerListeners = new Map<
  string,
  Set<(completed?: string, resumeScope?: string) => void>
>();
const notifyOwner = (
  owner: string,
  completed?: string,
  resumeScope?: string,
) => {
  ownerListeners
    .get(owner)
    ?.forEach((listener) => listener(completed, resumeScope));
};

export const useAutomaticDownloads = create<{
  saving: string | null;
  failures: Record<string, string>;
  persistenceError: string | null;
}>(() => ({ saving: null, failures: {}, persistenceError: null }));

export function retryAutomaticDownload(fileConv: string) {
  useAutomaticDownloads.setState((state) => {
    const failures = { ...state.failures };
    delete failures[fileConv];
    return { failures, persistenceError: null };
  });
}

/** The chat session owns this worker, so closed trays and virtualized cards never
 * prevent accepted, verified attachments reaching the download directory. */
export function startAutomaticDownloads() {
  const lease = captureChatOwnership();
  let stopped = false;
  let busy = false;
  const completed = new Set<string>();
  const watches = new Map<string, () => void>();
  const current = () => !stopped && lease.current();
  const pending = new Map<string, IncomingFile>();
  const queueKey = `mesh-talk-pending-downloads:${lease.owner}`;
  const native = nativeDownloads();
  let scope: string | undefined;
  const resumable = new Set<string>();
  const restore = (restored: unknown) => {
    if (current() && Array.isArray(restored)) {
      const incoming = useChat.getState().incomingFiles;
      const known = new Set(incoming.map((file) => file.fileConv));
      const valid = restored.filter(
        (file): file is IncomingFile =>
          file &&
          typeof file.fileConv === "string" &&
          typeof file.name === "string" &&
          typeof file.mime === "string" &&
          typeof file.fromName === "string" &&
          typeof file.size === "number" &&
          !file.protection &&
          typeof file.media === "boolean" &&
          !known.has(file.fileConv),
      );
      valid.forEach((file) => pending.set(file.fileConv, file));
      useChat.setState({
        incomingFiles: [...incoming, ...valid].slice(0, 300),
      });
    }
  };
  if (!native) {
    try {
      restore(JSON.parse(localStorage.getItem(queueKey) || "[]"));
    } catch {
      /* Browser preview storage can be unavailable. */
    }
  }
  let writing: Promise<void> | undefined;
  let persistedQueue: string | undefined;
  const persist = (files: IncomingFile[]) => {
    try {
      const serialized = JSON.stringify(files);
      if (serialized === persistedQueue) return writing;
      if (scope) {
        persistedQueue = serialized;
        writing = writeDownloadQueue(lease.owner!, scope, files);
        return writing;
      }
      localStorage.setItem(queueKey, serialized);
      persistedQueue = serialized;
      if (current() && useAutomaticDownloads.getState().persistenceError)
        useAutomaticDownloads.setState({ persistenceError: null });
    } catch (error) {
      // Avoid retrying a rejected write on every poll. Keep the queue in memory
      // and make the loss of restart persistence visible for this session.
      persistedQueue = JSON.stringify(files);
      if (current())
        useAutomaticDownloads.setState({
          persistenceError: errorMessage(error),
        });
    }
  };
  useAutomaticDownloads.setState({
    saving: ownerOperations.get(lease.owner!) ?? null,
    failures: {},
    persistenceError: null,
  });

  const candidates = () => {
    for (const file of useChat.getState().incomingFiles) {
      if (!file.protection && (!file.media || !file.mime.startsWith("image/")))
        pending.set(file.fileConv, file);
    }
    for (const fileConv of pending.keys()) {
      const status = useFileAvailability.getState().statuses[fileConv];
      if (
        completed.has(fileConv) ||
        manualRecovery(fileConv) ||
        savedDownloadPath(fileConv) ||
        (!resumable.has(fileConv) && status?.unavailable) ||
        (!resumable.has(fileConv) &&
          status?.total === 0 &&
          !status.ready &&
          !status.consent)
      )
        pending.delete(fileConv);
    }
    return [...pending.values()];
  };
  const pump = async () => {
    if (!current() || (native && !scope)) return;
    const files = candidates();
    const write = persist(files);
    if (write) {
      try {
        await write;
      } catch (error) {
        if (
          current() &&
          useAutomaticDownloads.getState().persistenceError !==
            errorMessage(error)
        )
          useAutomaticDownloads.setState({
            persistenceError: errorMessage(error),
          });
        return;
      }
      if (!current() || writing !== write) return;
    }
    const keys = new Set(files.map((file) => file.fileConv));
    for (const [key, stop] of watches) {
      if (!keys.has(key)) {
        stop();
        watches.delete(key);
      }
    }
    for (const key of keys) {
      if (!watches.has(key)) {
        // Register first: watching may synchronously publish availability.
        watches.set(key, () => {});
        watches.set(key, watchFileAvailability(key));
      }
    }
    if (busy || ownerOperations.has(lease.owner!)) return;
    const file = files.find(({ fileConv }) => {
      const status = useFileAvailability.getState().statuses[fileConv];
      return (
        (resumable.has(fileConv) || status?.ready) &&
        status?.consent !== "pending" &&
        status?.consent !== "declined" &&
        !useAutomaticDownloads.getState().failures[fileConv]
      );
    });
    if (!file) {
      if (useAutomaticDownloads.getState().saving !== null)
        useAutomaticDownloads.setState({ saving: null });
      return;
    }
    busy = true;
    ownerOperations.set(lease.owner!, file.fileConv);
    useAutomaticDownloads.setState({ saving: file.fileConv });
    try {
      const dir = await effectiveDownloadDir();
      if (!current() || completed.has(file.fileConv)) return;
      if (!dir)
        throw new Error(
          "Download folder is unavailable. Choose a download folder and retry.",
        );
      await refreshFileAvailability([file.fileConv]);
      if (!current() || completed.has(file.fileConv)) return;
      const status = useFileAvailability.getState().statuses[file.fileConv];
      if (
        (!resumable.has(file.fileConv) && !status?.ready) ||
        status?.consent === "pending" ||
        status?.consent === "declined"
      )
        return;
      // A lost IPC reply can follow publication and chunk reclamation.
      if (scope) resumable.add(file.fileConv);
      const path = await chat.saveFileToDir(
        file.fileConv,
        dir,
        lease.owner!,
        scope,
      );
      if (native && !current()) {
        notifyOwner(lease.owner!, file.fileConv, scope);
        return;
      }
      await rememberSavedDownloadForOwner(lease.owner!, file.fileConv, path);
      completed.add(file.fileConv);
      pending.delete(file.fileConv);
      notifyOwner(lease.owner!, file.fileConv);
      if (!current()) {
        if (native) return;
        try {
          const queued: IncomingFile[] = JSON.parse(
            localStorage.getItem(queueKey) || "[]",
          );
          persist(queued.filter((entry) => entry.fileConv !== file.fileConv));
        } catch {
          /* Best effort. */
        }
        return;
      }
    } catch (error) {
      if (
        current() &&
        !resumable.has(file.fileConv) &&
        markUnavailableFileError(file.fileConv, error)
      )
        return;
      if (current())
        useAutomaticDownloads.setState((state) => ({
          failures: { ...state.failures, [file.fileConv]: errorMessage(error) },
        }));
    } finally {
      if (current()) useAutomaticDownloads.setState({ saving: null });
      busy = false;
      ownerOperations.delete(lease.owner!);
      notifyOwner(lease.owner!);
    }
  };
  const lateReceipts = new Map<string, string>();
  const onOwnerOperation = (fileConv?: string, resumeScope?: string) => {
    if (!current()) return;
    if (fileConv && resumeScope) {
      if (!scope) lateReceipts.set(fileConv, resumeScope);
      if (scope === resumeScope) resumable.add(fileConv);
    } else if (fileConv) {
      completed.add(fileConv);
      pending.delete(fileConv);
    }
    void pump();
  };
  let listeners = ownerListeners.get(lease.owner!);
  if (!listeners) {
    listeners = new Set();
    ownerListeners.set(lease.owner!, listeners);
  }
  listeners.add(onOwnerOperation);
  const subscriptions = [
    onIncomingFileDismissed((fileConv) => {
      if (!current()) return;
      completed.add(fileConv);
      pending.delete(fileConv);
      void pump();
    }),
    useChat.subscribe(() => void pump()),
    useFileAvailability.subscribe(() => void pump()),
    useAutomaticDownloads.subscribe((state, previous) => {
      if (native && previous.persistenceError && !state.persistenceError) {
        writing = undefined;
        persistedQueue = undefined;
      }
      if (!busy) void pump();
    }),
  ];
  if (native) {
    void Promise.resolve()
      .then(() => openDownloadProjection(lease.owner!))
      .then((value) => {
        if (!current()) return;
        installDownloadPaths(
          lease.owner!,
          value.scope,
          value.paths,
          value.originals,
        );
        value.resumable.forEach((id) => resumable.add(id));
        for (const [id, origin] of lateReceipts)
          if (origin === value.scope) resumable.add(id);
        lateReceipts.clear();
        persistedQueue = JSON.stringify(value.queue);
        restore(value.queue);
        scope = value.scope;
        void pump();
      })
      .catch((error) => {
        if (current())
          useAutomaticDownloads.setState({
            persistenceError: errorMessage(error),
          });
      });
  } else void pump();
  return () => {
    stopped = true;
    if (scope) clearDownloadPaths(lease.owner!, scope);
    listeners.delete(onOwnerOperation);
    if (!listeners.size) ownerListeners.delete(lease.owner!);
    subscriptions.forEach((stop) => stop());
    watches.forEach((stop) => stop());
    useAutomaticDownloads.setState({
      saving: null,
      failures: {},
      persistenceError: null,
    });
  };
}
