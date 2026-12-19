import { DriveNetwork, type Origin } from "./DriveNetwork";
import { listRemote, type Entry } from "./driveRemote";
import { readWithDeadline } from "@/lib/readDeadline";
import { visibleInPane, resumeWorkspaceRow } from "@/lib/chatLayout";
import { useSettings } from "@/store/settings";
import { WorkspacePanel } from "../WorkspacePanel";
import { FeatureStage } from "../FeatureStage";
import { DriveAudience } from "./DriveAudience";
import type { DrivePlacement } from "./drivePlacement";
import { DriveLinks } from "./DriveLinks";
import { DriveBackup } from "./DriveBackup";
import { DriveVersions } from "./DriveVersions";
import { DriveAccess } from "./DriveAccess";
import {
  useCallback,
  useLayoutEffect,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  Folder,
  File,
  ChevronLeft,
  ChevronRight,
  Network,
  HardDrive,
  Send,
  Download,
  UsersRound,
  CircleCheck,
  Search,
  FilePlus2,
  FolderPlus,
  Ellipsis,
  Trash2,
  Users,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { displayName, useChat } from "@/store/chat";
import type { AccountInfo, ChannelInfo } from "@/lib/types";

type NameRange = {
  start: number;
  end: number;
  direction: "forward" | "backward" | "none";
};
function sameFile(candidate: Entry, previous: Entry) {
  return (
    candidate.id === previous.id && candidate.revision === previous.revision
  );
}
interface Page {
  protection?: [string, number][];
  stores?: [string, string][];
  entries: Entry[];
  more: boolean;
  bytes: number;
}
interface Props {
  placement: DrivePlacement;
  uploading?: string;
  owner: string;
  accounts: AccountInfo[];
  channels: ChannelInfo[];
}
type Editor =
  | "versions"
  | "access"
  | "retain"
  | "release"
  | "repair"
  | "grant"
  | "folder"
  | "rename"
  | "send"
  | "revoke"
  | "trash"
  | "purge";
function closeDisclosure(e: React.KeyboardEvent<HTMLDetailsElement>) {
  if (
    e.key === "Escape" &&
    !e.defaultPrevented &&
    !e.nativeEvent.isComposing &&
    e.nativeEvent.keyCode !== 229 &&
    e.currentTarget.open
  ) {
    e.preventDefault();
    e.currentTarget.open = false;
    e.currentTarget.querySelector("summary")?.focus();
  }
}
export default function Contents({
  owner,
  accounts,
  channels,
  placement,
  uploading,
}: Props) {
  const { t, i18n } = useTranslation();
  const sharing = useSettings((s) => s.local.features.driveSharing);
  const [days, setDays] = useState(7);
  const peers = useChat((s) => s.peers);
  const favorites = useChat((s) => s.favorites);
  const ownAccount = useChat((s) => s.myAccountId);
  const ownDevice = useChat((s) => s.myId);
  const [pin, setPin] = useState("");
  const [linkMode, setLinkMode] = useState<"create" | "open">();
  const [backup, setBackup] = useState(false);
  const [myShares, setMyShares] = useState(false);
  const [archive, setArchive] = useState(false);
  const [group, setGroup] = useState("");
  const [network, setNetwork] = useState(false);
  const [remote, setRemote] = useState("");
  const [source, device] = remote.split("/");
  const sibling = !!remote && source === ownAccount;
  const step = remote ? 20 : 100;
  const [trail, setTrail] = useState<Entry[]>([]);
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [trash, setTrash] = useState(false);
  const [offset, setOffset] = useState(0);
  const [refresh, reload] = useState(0);
  const [page, setPage] = useState<Page>();
  const [removeStore, confirmStore] = useState<string>();
  const storeTrigger = useRef<HTMLButtonElement | null>(null);
  const cancelStore = () => {
    confirmStore(undefined);
    storeTrigger.current?.focus();
  };
  useLayoutEffect(() => {
    confirmStore(undefined);
  }, []);
  const [stores, setStores] = useState<[string, string][]>([]);
  const [actionError, fail] = useState("");
  const [listingError, failListing] = useState("");
  const error = listingError || actionError;
  const openLinkTrigger = useRef<HTMLButtonElement>(null);
  const returnToLink = useRef(false);
  const folderTrigger = useRef<HTMLButtonElement>(null);
  const returnToFolder = useRef(false);
  const [pendingNames, updateNames] = useState(
    () => new Map<string, { name: string; range: NameRange | null }>(),
  );
  const [discardName, confirmName] = useState<string>();
  const discardTrigger = useRef<HTMLButtonElement | null>(null);
  function cancelDiscard() {
    confirmName(undefined);
    discardTrigger.current?.focus();
  }
  const namesMenu = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    confirmName(undefined);
  }, []);
  function changeName(
    key: string,
    name?: string,
    range: NameRange | null = null,
  ) {
    updateNames((old) => {
      const next = new Map(old);
      if (name === undefined) next.delete(key);
      else next.set(key, { name, range });
      return next;
    });
    confirmName(undefined);
  }
  const [placing, setPlacing] = useState<Set<string>>();
  const [busy, working] = useState(false);
  const [accessReady, setAccessReady] = useState(false);
  const rows = useRef<HTMLDivElement>(null);
  const retryScroll = useRef<number | null>(null);
  const selectedRow = useRef<HTMLButtonElement>(null);
  const restoreRow = useRef(false);
  const [selected, select] = useState<Entry>();
  const returningFile = useRef<Entry | undefined>(undefined);
  const captureFile = useEffectEvent(() => {
    returningFile.current = selected;
  });
  useLayoutEffect(() => {
    captureFile();
  }, []);
  const openingName = useRef(false);
  const nameRange = useRef<NameRange | null>(null);
  const nameInput = useRef<HTMLInputElement>(null);
  const [moving, move] = useState<
    Entry & {
      visit: symbol;
      origin: {
        op: string;
        parent: string;
        query: string;
        trash: boolean;
        offset: number;
      };
    }
  >();
  useLayoutEffect(() => {
    edit((mode) =>
      mode === "trash" ||
      mode === "purge" ||
      mode === "revoke" ||
      mode === "release"
        ? undefined
        : mode,
    );
  }, []);
  const [editor, edit] = useState<Editor>();
  // Sharing changes are expected after a grant. Only a pending rename
  // requires the user to review the changed audience before submitting.
  const audienceChanged = useRef(false);
  const visitGeneration = useRef(Symbol());
  const renameVisit = useRef<symbol | undefined>(undefined);
  const reviewScroll = useRef(new Map<number, number>());
  const [reviewPosition, rememberReview] = useState({
    offset: 0,
    recipient: "",
  });
  useLayoutEffect(() => {
    if (editor !== "grant" && editor !== "rename") {
      reviewScroll.current.clear();
      rememberReview((old) =>
        old.offset || old.recipient ? { offset: 0, recipient: "" } : old,
      );
    }
  }, [editor]);
  const accessScroll = useRef(new Map<number, number>());
  const [accessPosition, rememberAccess] = useState({
    offset: 0,
    recipient: "",
  });
  useLayoutEffect(() => {
    if (editor !== "access") accessScroll.current.clear();
    if (editor !== "access")
      rememberAccess((old) =>
        old.offset || old.recipient ? { offset: 0, recipient: "" } : old,
      );
  }, [editor]);
  const grantReady = useCallback((ready: boolean) => setAccessReady(ready), []);
  const renameSummary = useRef<string | undefined>(undefined);
  const reviewRename = useCallback(
    (ready: boolean, summary?: string, more?: boolean) => {
      if (
        ready &&
        renameSummary.current !== undefined &&
        (renameSummary.current !== summary ||
          (more && renameVisit.current !== visitGeneration.current))
      ) {
        audienceChanged.current = true;
        select(undefined);
        setAccessReady(false);
        return;
      }
      if (ready) {
        renameSummary.current = summary;
        renameVisit.current = visitGeneration.current;
      }
      setAccessReady(ready);
    },
    [],
  );
  const renameShared = useRef<boolean | undefined>(undefined);
  useLayoutEffect(() => {
    if (
      editor === "rename" &&
      selected &&
      selected.shared !== renameShared.current
    ) {
      audienceChanged.current = true;
      select(undefined);
    }
  }, [editor, selected]);
  useEffect(() => {
    if (!linkMode && !editor && restoreRow.current) {
      restoreRow.current = false;
      const active = document.activeElement;
      if (
        active === document.body ||
        active?.closest("[data-workspace=drive]") ===
          listing.current?.closest("[data-workspace=drive]")
      )
        (returnToLink.current
          ? openLinkTrigger.current
          : returnToFolder.current
            ? folderTrigger.current
            : (selectedRow.current ??
              namesMenu.current ??
              folderTrigger.current)
        )?.focus();
    }
    returnToLink.current = false;
  }, [editor, linkMode]);
  const [value, setValue] = useState("");
  const recipientFilter = useRef({ key: "", query: "" });
  const [previousRecipient, setPreviousRecipient] = useState("");
  const [recipientQuery, setRecipientQuery] = useState("");
  const listing = useRef<HTMLFieldSetElement>(null);
  const [checking, setChecking] = useState(true);
  useLayoutEffect(() => {
    notify("");
    // A child listing does not attest to its ancestors' display names.
    // Keep navigation IDs and mark names from a previous visit as unknown.
    setTrail((previous) =>
      previous.length
        ? previous.map((folder) => ({ ...folder, name: "" }))
        : previous,
    );
    setChecking(true);
  }, []);
  const [queued, setQueued] = useState("");
  const [notice, notify] = useState("");
  const protectedIds = new Map(page?.protection);
  const parent = trail[trail.length - 1]?.id ?? "";
  const sending = useRef(false);
  const savingEditor = useRef(false);
  const revoking = useRef(false);

  useEffect(() => {
    setStores([]);
    working(sending.current || savingEditor.current || revoking.current);
    return () => {
      visitGeneration.current = Symbol();
    };
  }, []);
  useEffect(() => {
    if (network) {
      setChecking(false);
      return;
    }
    let active = true;
    setChecking(true);
    setPlacing(undefined);
    let cancelWaiting: (() => void) | undefined;
    const readPage = (offset: number) =>
      readWithDeadline<Page>(() =>
        remote
          ? listRemote(owner, source, device, offset, group)
          : invoke<Page>("owner_drive", {
              owner,
              action: archive
                ? { op: "archiveList", group, offset }
                : myShares
                  ? { op: "sharedList", offset }
                  : { op: "list", parent, query, trash, offset },
            }),
      );
    readPage(offset)
      .then(async (result) => {
        if (!active) return;
        const expected = returningFile.current;
        if (
          expected &&
          !result.entries.some((entry) => entry.id === expected.id)
        ) {
          for (const adjacent of [offset + step, offset - step]) {
            if (adjacent < 0 || (adjacent > offset && !result.more)) continue;
            const candidate = await readPage(adjacent);
            if (!active) return;
            if (candidate.entries.some((entry) => sameFile(entry, expected))) {
              returningFile.current = undefined;
              setOffset(adjacent);
              return;
            }
          }
        }
        if (
          expected &&
          !result.entries.some((entry) => sameFile(entry, expected))
        )
          fail(t("workspace.changedFile"));
        returningFile.current = undefined;
        if (moving && moving.visit !== visitGeneration.current) {
          const origin = moving.origin;
          const original =
            origin.parent === parent &&
            origin.query === query &&
            origin.offset === offset &&
            origin.trash === trash &&
            !remote &&
            !archive &&
            !myShares
              ? result
              : await readWithDeadline(() =>
                  invoke<Page>("owner_drive", { owner, action: origin }),
                );
          if (!active) return;
          let sourceFile = original.entries.find(
            (entry) => entry.id === moving.id,
          );
          if (!sourceFile) {
            // Move sources are always local library entries, 100 per page.
            for (const adjacent of [origin.offset + 100, origin.offset - 100]) {
              if (adjacent < 0 || (adjacent > origin.offset && !original.more))
                continue;
              const candidate = await readWithDeadline(() =>
                invoke<Page>("owner_drive", {
                  owner,
                  action: { ...origin, offset: adjacent },
                }),
              );
              if (!active) return;
              sourceFile = candidate.entries.find(
                (entry) => entry.id === moving.id,
              );
              if (sourceFile) break;
            }
          }
          if (
            !sourceFile ||
            !sameFile(sourceFile, moving) ||
            sourceFile.name !== moving.name ||
            sourceFile.shared !== moving.shared
          ) {
            move(undefined);
            fail(t("workspace.changedFile"));
          }
        }
        setChecking(false);
        failListing("");
        setPage(result);
        select(
          (previous) =>
            previous && result.entries.find((e) => sameFile(e, previous)),
        );
        if (!remote && !archive) setStores(result.stores ?? []);
        if (
          remote ||
          archive ||
          myShares ||
          trash ||
          !result.protection?.length
        )
          return;
        const jobs = placement.batch(
          result.entries,
          new Map(result.protection),
        );
        if (!jobs.length) return;
        const reserved = new Set(jobs.map((entry) => entry.id));
        setPlacing(reserved);
        cancelWaiting = placement.schedule(async () => {
          try {
            for (const entry of jobs) {
              if (!active) return;
              placement.record(entry.id);
              try {
                await invoke("owner_drive_remote", {
                  owner,
                  source: "office",
                  device: "",
                  action: {
                    op: "place",
                    id: entry.id,
                    revision: entry.revision,
                  },
                });
              } catch (e) {
                if (active) fail(errorMessage(e));
              }
            }
            if (!active) return;
            const updated = await readWithDeadline(() =>
              invoke<Page>("owner_drive", {
                owner,
                action: { op: "list", parent, query, trash, offset },
              }),
            );
            if (active) {
              setPage(updated);
              select(
                (previous) =>
                  previous &&
                  updated.entries.find((e) => sameFile(e, previous)),
              );
            }
          } catch (e) {
            if (active) fail(errorMessage(e));
          } finally {
            if (active) setPlacing(undefined);
          }
        });
      })
      .catch((e) => {
        if (active) {
          setChecking(false);
          if (retryScroll.current === null)
            retryScroll.current = rows.current?.scrollTop ?? 0;
          setPage(undefined);
          setStores([]);
          confirmStore(undefined);
          // Keep the source and its expected revision for an explicit retry.
          notify("");
          failListing(errorMessage(e));
        }
      });
    return () => {
      active = false;
      cancelWaiting?.();
    };
  }, [
    network,
    myShares,
    step,
    moving,
    t,
    placement,
    owner,
    parent,
    query,
    trash,
    offset,
    refresh,
    remote,
    source,
    device,
    group,
    archive,
  ]);
  useEffect(() => {
    if (
      !checking &&
      page &&
      !selected &&
      ((editor && editor !== "folder") || linkMode === "create")
    ) {
      if ((editor === "send" || editor === "grant") && value)
        setPreviousRecipient(value);
      if (editor !== "rename") {
        restoreRow.current = true;
        edit(undefined);
      }
      setLinkMode(undefined);
      fail(
        t(
          editor === "rename" && audienceChanged.current
            ? "workspace.sharingChanged"
            : "workspace.changedFile",
        ),
      );
    }
  }, [checking, page, selected, editor, linkMode, t, value]);
  useLayoutEffect(() => {
    if (
      editor ||
      !page ||
      checking ||
      retryScroll.current === null ||
      !rows.current
    )
      return;
    rows.current.scrollTop = retryScroll.current;
    retryScroll.current = null;
  }, [page, checking, editor]);
  useLayoutEffect(() => {
    if (!checking && !busy && page && listing.current)
      resumeWorkspaceRow(listing.current);
  }, [checking, busy, page]);
  // Restore a remembered search field and its selection in the layout effect
  // above before falling back to a visible selected row after paint.
  useEffect(() => {
    if (
      !checking &&
      !busy &&
      (!editor || editor === "rename" || editor === "folder") &&
      !linkMode &&
      page &&
      (document.activeElement === document.body ||
        (openingName.current &&
          editor &&
          document.activeElement?.closest('[data-workspace="drive"]')) ||
        document.activeElement?.matches(
          '[data-workspace="drive"],[data-workspace="drive"] [data-workspace-panel]',
        ))
    ) {
      openingName.current = false;
      const target = editor ? nameInput.current : selectedRow.current;
      const pane = target?.closest<HTMLElement>('[data-workspace="drive"]');
      if (target && (!pane || visibleInPane(target, pane))) {
        target.focus({ preventScroll: true });
        const range = nameRange.current;
        if (range && target instanceof HTMLInputElement)
          target.setSelectionRange(range.start, range.end, range.direction);
      }
    }
  }, [checking, busy, editor, linkMode, page]);
  const reset = (committedName = false) => {
    if (!committedName && (editor === "rename" || editor === "folder"))
      leaveEditor(true);
    returningFile.current = undefined;
    retryScroll.current = null;
    select(undefined);
    edit(undefined);
    setPage(undefined);
    setPlacing(undefined);
    fail("");
    notify("");
    reload((n) => n + 1);
  };
  const visit = (next: Entry[], bin = false, term = "") => {
    reset();
    setMyShares(false);
    setRemote("");
    setGroup("");
    setArchive(false);
    setTrail(next);
    setTrash(bin);
    setOffset(0);
    setQuery(term);
    setSearch(term);
  };
  const editingKey = useRef("");
  const nameKey = (mode: Editor) =>
    JSON.stringify([mode, parent, mode === "rename" ? selected?.id : null]);
  function leaveEditor(keepName: boolean) {
    if (editor === "folder" || editor === "rename") {
      const unavailable = !page || (editor === "rename" && !selected);
      changeName(
        editingKey.current,
        unavailable ||
          (keepName && value !== (editor === "folder" ? "" : selected?.name))
          ? value
          : undefined,
        nameRange.current,
      );
    }
    if (!page) select(undefined);
    if (editor === "grant" || editor === "access") {
      setChecking(true);
      reload((n) => n + 1);
    }
    returnToFolder.current = editor === "folder";
    restoreRow.current = true;
    edit(undefined);
    fail("");
  }
  const begin = (mode: Editor) => {
    if (
      (mode === "folder" || mode === "rename") &&
      !pendingNames.has(nameKey(mode)) &&
      pendingNames.size >= 16
    ) {
      fail(t("workspace.nameLimit"));
      namesMenu.current?.focus();
      return;
    }
    if (!editor && rows.current) retryScroll.current = rows.current.scrollTop;
    confirmName(undefined);
    audienceChanged.current = false;
    renameSummary.current = undefined;
    setAccessReady(false);
    if (mode === "rename") renameShared.current = selected?.shared;
    openingName.current = mode === "rename" || mode === "folder";
    nameRange.current = pendingNames.get(nameKey(mode))?.range ?? null;
    if (mode === "grant" || mode === "send") {
      const key = JSON.stringify([mode, parent, selected?.id]);
      const query =
        recipientFilter.current.key === key
          ? recipientFilter.current.query
          : "";
      if (recipientFilter.current.key !== key) setPreviousRecipient("");
      recipientFilter.current = { key, query };
      setRecipientQuery(query);
    }
    edit(mode);
    setDays(7);
    editingKey.current = nameKey(mode);
    setValue(
      pendingNames.get(editingKey.current)?.name ??
        (mode === "rename" ? (selected?.name ?? "") : ""),
    );
  };
  async function run(
    op: string,
    item = selected,
    store?: string,
    origin?: Origin,
  ) {
    if (
      checking ||
      (!page && (op === "rename" || op === "folder")) ||
      (op === "rename" && (!item || (item.shared && !accessReady))) ||
      busy ||
      (op === "grant" && (!sharing || !accessReady)) ||
      ((op === "grant" || op === "send") && !validRecipient)
    )
      return;
    const started = visitGeneration.current;
    // The editor stays locked across Activity visits until this write settles.
    const destructive = ["trash", "release", "purge", "revoke"].includes(op);
    const editorWrite =
      op === "move" || op === "rename" || op === "folder" || op === "grant";
    if (editorWrite || destructive) savingEditor.current = true;
    const current = () => editorWrite || started === visitGeneration.current;
    working(true);
    fail("");
    notify("");
    try {
      const ref = item ? { id: item.id, revision: item.revision } : {};
      if (op === "protect" && item) {
        await invoke("owner_drive", {
          owner,
          action: { op, ...ref, enabled: !protectedIds.has(item.id) },
        });
        if (current()) reset();
        return;
      }
      if (op === "addStore" || op === "removeStore") {
        await invoke("owner_drive", {
          owner,
          action:
            op === "addStore" ? { op, pin: pin.trim() } : { op, device: store },
        });
        if (!current()) return;
        if (op === "addStore") setPin("");
        reset();
        return;
      }
      if (op === "sync" && sibling && page) {
        let failures = 0;
        for (const entry of page.entries) {
          if (!current()) return;
          try {
            await invoke("owner_drive_remote", {
              owner,
              source,
              device,
              action: {
                op: "save",
                sync: true,
                id: entry.id,
                revision: entry.revision,
                name: entry.name,
              },
            });
          } catch (e) {
            failures++;
            if (current()) fail(errorMessage(e));
            break;
          }
        }
        if (current() && !failures) notify(t("meshDrive.syncDone"));
        return;
      }
      if (op === "send") {
        setQueued("");
        sending.current = true;
        const [kind, target] = value.split("/");
        await invoke("owner_drive_send_copy", {
          owner,
          ...ref,
          group: kind === "group",
          target,
        });
        recipientFilter.current = { key: "", query: "" };
        edit(undefined);
        setQueued(
          t("meshDrive.queued", {
            file: item?.name,
            recipient:
              targets.find((choice) => choice.id === value)?.label ?? target,
          }),
        );
        return;
      }
      let path: string | null = null;
      if (op === "import" || op === "directory") {
        path = await open({ multiple: false, directory: op === "directory" });
        op = "import";
      }
      if (op === "export") path = await save({ defaultPath: item?.name });
      if (!current() || ((op === "import" || op === "export") && !path)) return;
      if (archive) {
        const action =
          op === "import"
            ? { op: "archiveImport", group, path }
            : op === "export"
              ? { op: "archiveExport", group: item?.parent, id: item?.id, path }
              : { op: "archiveRemove", group: item?.parent, id: item?.id };
        if (!["import", "export", "purge"].includes(op)) return;
        await invoke("owner_drive", { owner, action });
      } else if (op === "resume") {
        await invoke("owner_drive_remote", {
          owner,
          source: "office",
          device: "",
          action: { op, ...ref },
        });
      } else if (["retain", "repair", "release"].includes(op)) {
        await invoke("owner_drive_remote", {
          owner,
          source: "office",
          device: value,
          action: { op: "replica", operation: op, ...ref },
        });
      } else if (remote || origin) {
        if (op !== "export" && op !== "save" && op !== "pin") return;
        const remoteRef = {
          ...ref,
          ...(item?.sha256
            ? { sha256: item.sha256, alternatives: origin?.alternatives ?? [] }
            : {}),
        };
        await invoke("owner_drive_remote", {
          owner,
          source: origin?.source ?? source,
          device: origin?.device ?? device,
          action:
            op === "pin"
              ? {
                  op: "save",
                  ...remoteRef,
                  name: item?.name,
                  group: origin ? item?.parent : group,
                }
              : op === "save"
                ? {
                    op,
                    ...remoteRef,
                    name: item?.name,
                    ...((origin ? origin.source === ownAccount : sibling)
                      ? { sync: true }
                      : {}),
                  }
                : { op: "download", ...remoteRef, path },
        });
      } else
        await invoke("owner_drive", {
          owner,
          action: {
            op,
            ...ref,
            parent,
            name: value,
            path,
            account: value.split("/")[1],
            expires:
              days === 0
                ? Number.MAX_SAFE_INTEGER
                : Date.now() + days * 86400000,
          },
        });
      if (!current()) return;
      if (op === "rename" || op === "folder") changeName(editingKey.current);
      if (op === "grant") recipientFilter.current = { key: "", query: "" };
      if (op === "move") move(undefined);
      if (!origin) reset(op === "rename" || op === "folder");
      if (op !== "export" && op !== "save" && op !== "pin" && op !== "grant")
        setOffset(0);
      if (["trash", "restore", "purge"].includes(op) && item)
        notify(
          t("common.done") + " · " + t("meshDrive." + op) + " · " + item.name,
        );
      if (op === "grant" && item) {
        select(item);
        edit("access");
        notify(
          t("meshDrive.grantDone", {
            recipient: value.startsWith("public/")
              ? t(
                  value.endsWith(":lan")
                    ? "meshDrive.publicLan"
                    : "meshDrive.publicReachable",
                )
              : (targets.find((target) => target.id === value)?.label ??
                value.split("/")[1]),
          }),
        );
      } else if (op === "import" && !archive) notify(t("meshDrive.importDone"));
      else if (op === "export") notify(t("meshDrive.exportDone", { path }));
      else if (op === "save" || op === "pin") notify(t("meshDrive.saved"));
    } catch (e) {
      if (destructive && item)
        fail([t("meshDrive." + op), item.name, errorMessage(e)].join(" · "));
      else if (current() || op === "send") fail(errorMessage(e));
    } finally {
      if (editorWrite || destructive) savingEditor.current = false;
      if (op === "send") sending.current = false;
      if (current() || op === "send") working(false);
      else {
        if (destructive) working(false);
        reload((n) => n + 1);
      }
    }
  }
  const inspecting = editor === "access" || editor === "versions";
  const choosingRecipient = editor === "send" || editor === "grant";
  const targets = [
    ...(ownAccount
      ? [{ id: "account/" + ownAccount, label: t("meshDrive.linked") }]
      : []),
    ...accounts
      .filter((a) => a.account_id !== ownAccount)
      .map((a) => ({
        id: "account/" + a.account_id,
        label: displayName(favorites, a.account_id, a.names[0] || a.account_id),
      })),
    ...channels
      .filter(
        (c) =>
          !c.legacy_membership &&
          !c.previous_account &&
          !c.shared_reference &&
          !c.dissolved &&
          !c.left &&
          !c.archived &&
          !c.pending_invite,
      )
      .map((c) => ({
        id: "group/" + c.channel_id,
        label: t("meshDrive.group") + " · " + c.name,
      })),
  ];
  const audiences = [
    ...(editor === "grant"
      ? [
          {
            id: "public/public:lan",
            label: t("meshDrive.publicLan"),
          },
          {
            id: "public/public:reachable",
            label: t("meshDrive.publicReachable"),
          },
        ]
      : []),
    ...targets.filter((a) =>
      editor === "send"
        ? a.id !== "account/" + ownAccount
        : a.id.startsWith("account/") ||
          channels.some(
            (c) => c.owner_account_id && a.id === "group/" + c.channel_id,
          ),
    ),
  ];
  const validRecipient = audiences.some((choice) => choice.id === value);
  if (linkMode && (linkMode === "open" || selected))
    return (
      <DriveLinks
        key={JSON.stringify([
          owner,
          linkMode,
          selected?.id,
          selected?.revision,
        ])}
        listing={
          linkMode === "create" && (checking || !page)
            ? {
                error: checking ? "" : listingError,
                retry: () => reload((n) => n + 1),
              }
            : undefined
        }
        owner={owner}
        targets={targets}
        sharing={sharing}
        entry={linkMode === "create" ? selected : undefined}
        close={(outcome) => {
          if (outcome === "cancel" || outcome === "saved") {
            returnToLink.current = linkMode === "open";
            restoreRow.current = true;
            returnToFolder.current = false;
          }
          setLinkMode(undefined);
          if (linkMode === "create" && outcome === "cancel") {
            setChecking(true);
            reload((n) => n + 1);
          }
          if (outcome === "created" && selected) {
            edit("access");
            reload((n) => n + 1);
          } else if (outcome === "saved") {
            reset();
            notify(t("meshDrive.saved"));
          }
        }}
      />
    );
  if (network)
    return (
      <DriveNetwork
        channels={channels}
        owner={owner}
        busy={busy}
        error={actionError}
        notice={notice}
        transfer={(op, file, origin) => void run(op, file, undefined, origin)}
        leave={(origin) => {
          setNetwork(false);
          visit([]);
          if (origin) setRemote(origin.source + "/" + origin.device);
        }}
      />
    );
  if (backup)
    return (
      <WorkspacePanel
        frame="wide"
        onEscapeKeyDown={(event) => {
          event.preventDefault();
          if (!busy) setBackup(false);
        }}
        className="mx-auto max-w-2xl overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>{t("meshDrive.backupMenu")}</DialogTitle>
          <DialogDescription>{t("meshDrive.title")}</DialogDescription>
        </DialogHeader>
        <fieldset disabled={busy}>
          <DriveBackup
            owner={owner}
            working={working}
            onClose={() => setBackup(false)}
            onDone={() => {
              setBackup(false);
              visit([]);
              notify(t("meshDrive.backupDone"));
            }}
          />
        </fieldset>
      </WorkspacePanel>
    );
  return (
    <WorkspacePanel
      frame="workspace"
      onEscapeKeyDown={(event) => {
        if (!editor && moving) {
          event.preventDefault();
          if (!checking && !busy) move(undefined);
          return;
        }
        if (!editor) return;
        event.preventDefault();
        if (!checking && !busy) leaveEditor(true);
      }}
      className="flex flex-col gap-0 overflow-hidden p-0 [scrollbar-gutter:auto]"
    >
      <DialogHeader className="shrink-0 border-b py-4 pl-5 pr-12">
        <DialogTitle className="flex items-center gap-2">
          {editor === "send" ? (
            <Send size={19} className="text-primary" />
          ) : editor === "grant" || editor === "access" ? (
            <UsersRound size={19} className="text-primary" />
          ) : (
            <HardDrive size={19} className="text-primary" />
          )}
          {t(
            editor === "send"
              ? "meshDrive.send"
              : editor === "grant"
                ? "meshDrive.grant"
                : inspecting
                  ? "meshDrive." + editor
                  : "meshDrive.title",
          )}
          {!editor && <FeatureStage feature="drive" />}
        </DialogTitle>
        {!sharing && (
          <p role="status" className="text-xs text-muted-foreground">
            {t("earlyAccess.paused")}
          </p>
        )}
        <DialogDescription className="break-words">
          {checking || (!!listingError && !page) ? (
            t(checking ? "meshDrive.loading" : "common.loadFailed")
          ) : choosingRecipient || inspecting ? (
            <span className="inline-flex max-w-full items-center gap-2">
              <File className="size-4 shrink-0" />
              <span className="truncate" title={selected?.name}>
                {selected?.name}
              </span>
              {selected && (
                <span className="shrink-0">· {humanSize(selected.size)}</span>
              )}
            </span>
          ) : myShares ? (
            t("meshDrive.myShares")
          ) : remote ? (
            t("meshDrive.incoming")
          ) : archive ? (
            t("meshDrive.archive")
          ) : trash ? (
            t("meshDrive.bin")
          ) : (
            [
              t("meshDrive.local"),
              page && humanSize(page.bytes).replace(/ /g, "\u00a0"),
            ]
              .filter(Boolean)
              .join(" · ")
          )}
        </DialogDescription>
      </DialogHeader>
      <div className="min-h-0 overflow-y-auto overscroll-contain px-4 py-3 sm:px-5">
        {error && (
          <p
            role="alert"
            className="mb-3 break-words rounded-md border px-3 py-2 text-sm text-destructive"
          >
            {error}
          </p>
        )}
        {!editor && pendingNames.size > 0 && (
          <details
            onKeyDown={(event) => {
              if (
                discardName &&
                event.key === "Escape" &&
                !event.defaultPrevented &&
                !event.nativeEvent.isComposing &&
                event.nativeEvent.keyCode !== 229
              ) {
                event.preventDefault();
                event.stopPropagation();
                cancelDiscard();
              } else closeDisclosure(event);
            }}
            className="mb-3 text-sm"
            onToggle={(e) => {
              if (!e.currentTarget.open) confirmName(undefined);
            }}
          >
            <summary ref={namesMenu} className="cursor-pointer">
              {t("workspace.pendingNames")} · {pendingNames.size}
            </summary>
            {Array.from(pendingNames, ([key, proposal]) => {
              const [kind, parentId, fileId] = JSON.parse(key) as string[];
              return (
                <div
                  key={key}
                  className="flex flex-wrap items-center gap-2 py-1"
                >
                  <span className="break-all">
                    {t("meshDrive." + kind)} ·{" "}
                    {(fileId || parentId || "/").slice(-8)}
                  </span>
                  <input
                    className="min-w-0 flex-1 bg-muted p-1"
                    disabled={busy}
                    maxLength={255}
                    onChange={(e) => changeName(key, e.target.value)}
                    aria-label={t("meshDrive." + kind)}
                    value={proposal.name}
                    onDoubleClick={(e) => e.currentTarget.select()}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    data-skip-restore=""
                    disabled={busy}
                    aria-expanded={discardName === key}
                    onClick={(event) => {
                      discardTrigger.current = event.currentTarget;
                      confirmName(key);
                    }}
                  >
                    {t("workspace.discard")}
                  </Button>
                  {discardName === key && (
                    <>
                      <Button
                        autoFocus
                        data-skip-restore=""
                        size="sm"
                        onClick={cancelDiscard}
                      >
                        {t("common.cancel")}
                      </Button>
                      <Button
                        size="sm"
                        variant="destructive"
                        data-skip-restore=""
                        onClick={() => {
                          changeName(key);
                          fail("");
                          namesMenu.current?.focus();
                        }}
                      >
                        {t("nearby.confirmDraft")}
                      </Button>
                    </>
                  )}
                </div>
              );
            })}
          </details>
        )}
        {((editor === "rename" && !selected) ||
          (!page && (editor === "folder" || editor === "rename"))) && (
          <div className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 [overflow-wrap:anywhere]">
              {t("meshDrive." + editor)} · {value}
            </span>
            <Button
              disabled={busy}
              onClick={() => {
                leaveEditor(true);
              }}
            >
              {t("workspace.keepName")}
            </Button>
          </div>
        )}
        {listingError &&
          !page &&
          (editor || selected) &&
          editor !== "folder" &&
          editor !== "rename" && (
            <Button disabled={busy} onClick={() => leaveEditor(false)}>
              {t(editor === "access" ? "common.done" : "common.cancel")}
            </Button>
          )}
        {listingError && !page && moving && (
          <Button onClick={() => move(undefined)}>
            {t("meshDrive.cancel")}
          </Button>
        )}
        {error && !page && (editor || selected || moving) && (
          <Button
            disabled={checking}
            onClick={() => {
              fail("");
              reload((n) => n + 1);
            }}
          >
            {t("common.retry")}
          </Button>
        )}
        {queued && (
          <p role="status" className="mb-2 text-sm [overflow-wrap:anywhere]">
            {queued}{" "}
            <button
              type="button"
              className="underline"
              onClick={() => setQueued("")}
            >
              {t("common.dismiss")}
            </button>
          </p>
        )}
        {notice && !checking && !listingError && (
          <p
            role="status"
            className="mb-3 flex items-start gap-2 rounded-md border bg-muted/40 px-3 py-2 text-sm"
          >
            <CircleCheck size={16} className="mt-0.5 shrink-0 text-primary" />
            <span className="min-w-0 break-words">{notice}</span>
          </p>
        )}
        {(busy || placing || checking) && (
          <p role="status" className="mb-2 text-sm text-muted-foreground">
            {t("meshDrive.loading")}
          </p>
        )}
        <fieldset
          ref={listing}
          data-revalidating-editor={(checking && !!editor) || undefined}
          style={{
            visibility:
              checking ||
              (!!listingError && !page && !!(selected || editor || moving))
                ? "hidden"
                : undefined,
          }}
          disabled={
            busy ||
            (checking && editor !== "rename" && editor !== "folder") ||
            (!!(editor || selected) &&
              !page &&
              editor !== "rename" &&
              editor !== "folder")
          }
          data-inspecting={inspecting || undefined}
          data-recipient-step={
            choosingRecipient ||
            editor === "folder" ||
            editor === "rename" ||
            editor === "trash" ||
            editor === "purge" ||
            editor === "revoke" ||
            editor === "release" ||
            editor === "retain" ||
            editor === "repair" ||
            undefined
          }
          className="grid min-w-0 gap-3 data-[recipient-step]:[&>:not(form)]:hidden data-[inspecting]:[&>:not(section)]:hidden"
        >
          {" "}
          <div className="flex flex-wrap items-center gap-1 border-b pb-3">
            <Button
              size="sm"
              aria-current={
                !myShares && !trash && !remote && !archive ? "page" : undefined
              }
              variant={
                !myShares && !trash && !remote && !archive
                  ? "secondary"
                  : "ghost"
              }
              onClick={() => visit([])}
            >
              <Folder />
              {t("meshDrive.files")}
            </Button>
            {!moving && (
              <Button
                size="sm"
                variant={myShares ? "secondary" : "ghost"}
                aria-current={myShares ? "page" : undefined}
                onClick={() => {
                  visit([]);
                  setMyShares(true);
                }}
              >
                <UsersRound />
                {t("meshDrive.myShares")}
              </Button>
            )}
            {!moving && (
              <Button
                size="sm"
                aria-current={trash ? "page" : undefined}
                variant={trash ? "secondary" : "ghost"}
                onClick={() => visit([], true)}
              >
                <Trash2 />
                {t("meshDrive.bin")}
              </Button>
            )}
            {!moving && (
              <Button
                size="sm"
                aria-current={archive ? "page" : undefined}
                variant={archive ? "secondary" : "ghost"}
                onClick={() => {
                  visit([]);
                  setArchive(true);
                }}
              >
                <Users />
                {t("meshDrive.archive")}
              </Button>
            )}
            {!moving && !archive && (
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  visit([]);
                  setNetwork(true);
                }}
              >
                <Network />
                {t("meshDrive.network")}
              </Button>
            )}
            {!moving && !archive && (
              <select
                aria-label={t("meshDrive.incoming")}
                className="h-8 min-w-0 max-w-full rounded-md border bg-background px-2 text-sm sm:ml-auto"
                value={remote}
                onChange={(e) => {
                  visit([]);
                  setRemote(e.target.value);
                }}
              >
                <option value="">{t("meshDrive.incoming")}</option>
                {source === "office" &&
                  !stores.some(([id]) => id === device) &&
                  !peers.some((p) => p.post_office && p.user_id === device) && (
                    <option value={remote} disabled>
                      {t("meshDrive.incoming")} · {device.slice(-6)}
                    </option>
                  )}
                {stores.map(([id, pin]) => (
                  <option key={id} value={"office/" + id}>
                    {pin.split("@")[1]} · {id.slice(-6)}
                  </option>
                ))}
                {peers
                  .filter(
                    (p) =>
                      (p.post_office &&
                        !stores.some(([id]) => id === p.user_id)) ||
                      (ownAccount &&
                        p.account_id === ownAccount &&
                        p.user_id !== ownDevice) ||
                      (p.account_id && p.account_id !== ownAccount),
                  )
                  .map((p) => (
                    <option
                      key={p.user_id}
                      value={
                        (p.post_office ? "office" : p.account_id) +
                        "/" +
                        p.user_id
                      }
                    >
                      {p.post_office
                        ? "📮 "
                        : ownAccount && p.account_id === ownAccount
                          ? t("meshDrive.linked") + " · "
                          : ""}
                      {p.name} · {p.user_id.slice(-6)}
                    </option>
                  ))}
              </select>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {" "}
            {archive && group && (
              <Button size="sm" onClick={() => void run("import")}>
                {t("meshDrive.publish")}
              </Button>
            )}
            {!myShares && !remote && !trash && !query && !archive && (
              <>
                <Button
                  size="sm"
                  variant="outline"
                  ref={folderTrigger}
                  onClick={() => begin("folder")}
                >
                  <FolderPlus />
                  {t("meshDrive.folder")}
                </Button>
                <Button size="sm" onClick={() => void run("import")}>
                  <FilePlus2 />
                  {t("meshDrive.import")}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void run("directory")}
                >
                  {t("meshDrive.directory")}
                </Button>
              </>
            )}
            {!myShares && !remote && !archive && (
              <form
                className="flex w-full min-w-0 items-center rounded-md border bg-background focus-within:ring-1 focus-within:ring-ring sm:ml-auto sm:w-48"
                onSubmit={(e) => {
                  e.preventDefault();
                  visit(trail, trash, search.trim());
                }}
              >
                <Input
                  className="h-8 min-w-16 flex-1 border-0 bg-transparent shadow-none focus-visible:ring-0"
                  aria-label={t("meshDrive.search")}
                  placeholder={t("meshDrive.search")}
                  type="search"
                  autoComplete="off"
                  spellCheck={false}
                  data-workspace-row="drive-search"
                  value={search}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Escape" &&
                      search &&
                      !e.defaultPrevented &&
                      !e.nativeEvent.isComposing &&
                      e.nativeEvent.keyCode !== 229
                    ) {
                      e.preventDefault();
                      e.stopPropagation();
                      setSearch("");
                      if (query) visit(trail, trash, "");
                    }
                  }}
                  onChange={(e) => {
                    setSearch(e.target.value);
                    if (!e.target.value && query) visit(trail, trash, "");
                  }}
                />
                <Button
                  size="icon"
                  type="submit"
                  variant="ghost"
                  className="size-8"
                  aria-label={t("meshDrive.search")}
                >
                  <Search />
                </Button>
              </form>
            )}
          </div>
          {archive && (
            <p className="text-sm text-muted-foreground">
              {t("meshDrive.archiveHint")}
            </p>
          )}
          {sibling && (
            <div className="flex flex-wrap gap-2 items-center">
              <Button
                size="sm"
                disabled={!page?.entries.length}
                onClick={() => void run("sync")}
              >
                {t("meshDrive.sync")}
              </Button>
              <span className="text-sm text-muted-foreground">
                {t("meshDrive.syncHint")}
              </span>
            </div>
          )}
          {(archive || (remote && !sibling && source !== "office")) && (
            <select
              aria-label={t("meshDrive.group")}
              value={group}
              className="h-8 max-w-full rounded-md border bg-background px-2 text-sm"
              onChange={(event) => {
                reset();
                setOffset(0);
                setGroup(event.target.value);
              }}
            >
              <option value="">
                {t(archive ? "meshDrive.allGroups" : "meshDrive.incoming")}
              </option>
              {targets
                .filter((target) => target.id.startsWith("group/"))
                .map((target) => (
                  <option key={target.id} value={target.id.slice(6)}>
                    {target.label}
                  </option>
                ))}
            </select>
          )}
          {trail.length > 0 && (
            <div className="flex items-center gap-2 truncate">
              <Button
                size="sm"
                variant="ghost"
                onClick={() => visit(trail.slice(0, -1))}
              >
                <ChevronLeft className="size-4" />
                {t("meshDrive.back")}
              </Button>
              <span className="truncate">
                {trail.map((e) => e.name || "… #" + e.id.slice(-8)).join(" / ")}
              </span>
            </div>
          )}
          {moving && (
            <div className="flex items-center gap-2">
              <span className="truncate">{moving.name}</span>
              <Button
                size="sm"
                disabled={!!query}
                onClick={() => void run("move", moving)}
              >
                {t("meshDrive.here")}
              </Button>
              <Button size="sm" variant="ghost" onClick={() => move(undefined)}>
                {t("meshDrive.cancel")}
              </Button>
            </div>
          )}
          <div
            ref={rows}
            className="max-h-[42dvh] min-h-32 overflow-auto rounded-lg border bg-background/40"
          >
            {page?.entries.map((entry) => (
              <button
                type="button"
                key={entry.id}
                data-workspace-row={"file:" + entry.id + ":" + entry.revision}
                ref={entry.id === selected?.id ? selectedRow : null}
                disabled={
                  (!!moving && !entry.folder) ||
                  (!remote &&
                    !archive &&
                    (uploading === entry.id || placing?.has(entry.id)))
                }
                aria-pressed={entry.id === selected?.id}
                className="flex w-full items-center gap-3 border-b px-3 py-2.5 text-left text-sm last:border-0 hover:bg-accent aria-pressed:bg-accent"
                onClick={() => {
                  if (moving) {
                    if (entry.folder) visit([...trail, entry]);
                    return;
                  }
                  select(entry);
                  edit(myShares && !entry.folder ? "access" : undefined);
                  notify("");
                }}
                onDoubleClick={() => {
                  if (entry.folder && !trash) visit([...trail, entry]);
                }}
              >
                {entry.folder ? (
                  <Folder className="size-4 shrink-0 text-primary" />
                ) : (
                  <File className="size-4 shrink-0 text-muted-foreground" />
                )}
                <span className="grid min-w-0 flex-1 gap-0.5">
                  <span className="truncate font-medium" title={entry.name}>
                    {entry.name}
                  </span>
                  <span className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
                    {(archive || remote) && entry.parent?.length === 64 && (
                      <span>
                        {targets.find((t) => t.id === "group/" + entry.parent)
                          ?.label ?? entry.parent.slice(-8)}
                      </span>
                    )}
                    {!remote && entry.replicas > 0 && (
                      <span>
                        {t("meshDrive.copies")} {entry.replicas}
                      </span>
                    )}
                    {!remote && protectedIds.has(entry.id) && (
                      <span>
                        {t("meshDrive.automatic")} {protectedIds.get(entry.id)}
                        /2
                      </span>
                    )}
                    {entry.shared && !remote ? t("meshDrive.shared") : ""}
                  </span>
                </span>
                <span className="text-xs text-muted-foreground">
                  {entry.folder ? "" : humanSize(entry.size)}
                </span>
                <span className="text-xs text-muted-foreground">
                  {entry.modified
                    ? new Date(entry.modified).toLocaleDateString()
                    : ""}
                </span>
              </button>
            ))}
            {!page?.entries.length && (
              <div className="grid min-h-32 place-content-center justify-items-center gap-2 text-sm text-muted-foreground">
                {page && !error && <Folder size={24} aria-hidden="true" />}
                {error
                  ? !page && (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => reload((n) => n + 1)}
                      >
                        {t("common.retry")}
                      </Button>
                    )
                  : t(
                      !page
                        ? "meshDrive.loading"
                        : !myShares &&
                            !remote &&
                            !archive &&
                            !trash &&
                            !query &&
                            !moving &&
                            !offset
                          ? "meshDrive.emptyStart"
                          : "meshDrive.empty",
                    )}
              </div>
            )}
          </div>
          {!selected &&
            !editor &&
            !moving &&
            !remote &&
            !trash &&
            !archive &&
            page?.entries.some((entry) => !entry.folder) && (
              <p className="text-xs text-muted-foreground">
                {t("meshDrive.selectFile")}
              </p>
            )}
          {(offset > 0 || page?.more) && (
            <div className="flex justify-center gap-2">
              <Button
                size="sm"
                disabled={!offset}
                aria-label={t("meshDrive.back")}
                onClick={() => {
                  reset();
                  setOffset(offset - step);
                }}
              >
                <ChevronLeft />
              </Button>
              <Button
                size="sm"
                disabled={!page?.more}
                aria-label={t("meshDrive.next")}
                onClick={() => {
                  reset();
                  setOffset(offset + step);
                }}
              >
                <ChevronRight />
              </Button>
            </div>
          )}
          {selected && !editor && (
            <div className="flex flex-wrap items-center gap-2 rounded-lg border bg-muted/20 p-3">
              <div className="flex basis-full min-w-0 items-center gap-2 pb-1">
                {selected.folder ? (
                  <Folder className="size-4 text-primary" />
                ) : (
                  <File className="size-4 text-primary" />
                )}
                <strong
                  className="min-w-0 truncate text-sm"
                  title={selected.name}
                >
                  {selected.name}
                </strong>
              </div>
              {archive ? (
                <>
                  <Button size="sm" onClick={() => void run("export")}>
                    {t("meshDrive.export")}
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    onClick={() => begin("purge")}
                  >
                    {t("meshDrive.purge")}
                  </Button>
                </>
              ) : remote ? (
                <>
                  {group && (
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => void run("pin")}
                    >
                      {t("meshDrive.pin")}
                    </Button>
                  )}
                  <Button size="sm" onClick={() => void run("save")}>
                    {t("meshDrive.saveIn")}
                  </Button>
                  <Button size="sm" onClick={() => void run("export")}>
                    {t("meshDrive.export")}
                  </Button>
                </>
              ) : trash ? (
                <>
                  {selected.replicas > 0 && (
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => begin("access")}
                    >
                      {t("meshDrive.access")}
                    </Button>
                  )}
                  <Button size="sm" onClick={() => void run("restore")}>
                    {t("meshDrive.restore")}
                  </Button>
                  <Button
                    variant="destructive"
                    size="sm"
                    onClick={() => begin("purge")}
                  >
                    {t("meshDrive.purge")}
                  </Button>
                </>
              ) : (
                <>
                  {selected.folder ? (
                    <Button
                      size="sm"
                      onClick={() => visit([...trail, selected])}
                    >
                      {t("meshDrive.open")}
                    </Button>
                  ) : (
                    <>
                      <Button size="sm" onClick={() => begin("send")}>
                        <Send />
                        {t("meshDrive.send")}
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={!sharing}
                        onClick={() => begin("grant")}
                      >
                        <UsersRound />
                        {t("meshDrive.grant")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => begin("access")}
                      >
                        <Users />
                        {t("meshDrive.access")}
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => void run("export")}
                      >
                        <Download />
                        {t("meshDrive.export")}
                      </Button>
                    </>
                  )}
                  <details
                    key={selected.id}
                    className="min-w-0 basis-full"
                    onKeyDown={closeDisclosure}
                  >
                    <summary className="flex w-fit cursor-pointer list-none items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
                      <Ellipsis size={16} />
                      {t("meshDrive.moreActions")}
                    </summary>
                    <div className="mt-2 grid grid-cols-1 gap-1 rounded-lg border bg-muted/20 p-2 sm:grid-cols-2 [&_button]:h-auto [&_button]:min-h-8 [&_button]:justify-start [&_button]:whitespace-normal [&_button]:text-start">
                      {" "}
                      {!selected.folder && (
                        <>
                          {" "}
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => begin("versions")}
                          >
                            {t("meshDrive.versions")}
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            disabled={!sharing}
                            onClick={() => setLinkMode("create")}
                          >
                            {t("meshDrive.createLink")}
                          </Button>
                          {(stores.length >= 2 ||
                            protectedIds.has(selected.id)) && (
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => void run("protect")}
                            >
                              {t(
                                protectedIds.has(selected.id)
                                  ? "meshDrive.stopAuto"
                                  : "meshDrive.protect",
                              )}
                            </Button>
                          )}
                          {selected.replicas > 0 && (
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => void run("resume")}
                            >
                              {t("meshDrive.resume")}
                            </Button>
                          )}
                          {(stores.length > 0 ||
                            peers.some((p) => p.post_office)) &&
                            (["retain", "repair", "release"] as const).map(
                              (op) => (
                                <Button
                                  key={op}
                                  size="sm"
                                  variant="ghost"
                                  onClick={() => begin(op)}
                                >
                                  {t("meshDrive." + op)}
                                </Button>
                              ),
                            )}
                          {selected.shared && (
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => begin("revoke")}
                            >
                              {t("meshDrive.revoke")}
                            </Button>
                          )}
                        </>
                      )}{" "}
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => begin("rename")}
                      >
                        {t("meshDrive.rename")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => {
                          move({
                            ...selected,
                            visit: visitGeneration.current,
                            origin: {
                              op: "list",
                              parent,
                              query,
                              trash,
                              offset,
                            },
                          });
                          visit([]);
                        }}
                      >
                        {t("meshDrive.move")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        data-skip-restore=""
                        onClick={() => begin("trash")}
                      >
                        {t("meshDrive.trash")}
                      </Button>
                    </div>
                  </details>{" "}
                </>
              )}
            </div>
          )}
          {editor === "access" && selected && page && !checking && (
            <DriveAccess
              key={selected.id + "/" + refresh}
              scroll={accessScroll}
              position={accessPosition}
              remember={rememberAccess}
              blocked={busy || checking || !page}
              owner={owner}
              entry={selected}
              trash={trash}
              targets={targets}
              working={(pending) => {
                revoking.current = pending;
                working(pending);
              }}
              onInterruptedFailure={(message) => {
                fail(message);
                reload((n) => n + 1);
              }}
              onChange={(revision) => {
                if (myShares) {
                  edit(undefined);
                  select(undefined);
                } else select({ ...selected, revision });
                notify("");
                reload((n) => n + 1);
              }}
              onClose={() => {
                restoreRow.current = true;
                returnToFolder.current = false;
                leaveEditor(false);
                notify("");
              }}
            />
          )}
          {editor === "versions" && selected && (
            <DriveVersions
              key={selected.id}
              owner={owner}
              entry={selected}
              onChange={() => {
                reset();
                notify(t("common.done"));
              }}
              onRetired={() => reload((n) => n + 1)}
              onClose={() => leaveEditor(false)}
              working={working}
            />
          )}
          {editor && editor !== "access" && editor !== "versions" && (
            <form
              className="flex flex-wrap items-end gap-2"
              onKeyDown={(e) => {
                if (
                  e.key === "Escape" &&
                  !e.defaultPrevented &&
                  !e.nativeEvent.isComposing &&
                  e.nativeEvent.keyCode !== 229
                ) {
                  if (
                    e.target instanceof HTMLSelectElement &&
                    CSS.supports("selector(:open)") &&
                    e.target.matches(":open")
                  ) {
                    e.stopPropagation();
                    return;
                  }
                  e.preventDefault();
                  if (!busy && !checking) leaveEditor(true);
                }
              }}
              onSubmit={(e) => {
                e.preventDefault();
                void run(editor);
              }}
            >
              {(editor === "grant" ||
                (editor === "rename" && selected?.shared)) &&
                selected &&
                page &&
                !checking && (
                  <DriveAccess
                    key={JSON.stringify([
                      owner,
                      selected.id,
                      selected.revision,
                    ])}
                    readOnly
                    scroll={reviewScroll}
                    position={reviewPosition}
                    remember={rememberReview}
                    onReady={editor === "rename" ? reviewRename : grantReady}
                    owner={owner}
                    entry={selected}
                    targets={targets}
                    trash={false}
                    working={working}
                    onChange={() => {}}
                    onClose={() => {}}
                  />
                )}
              {(editor === "grant" || editor === "send") && (
                <div className="grid w-full min-w-0 gap-1">
                  {previousRecipient && (
                    <p role="status" className="break-all text-sm">
                      {t("workspace.previousRecipient")} ·{" "}
                      <bdi>
                        {audiences.find(
                          (choice) => choice.id === previousRecipient,
                        )?.label ?? previousRecipient}
                      </bdi>
                    </p>
                  )}
                  <p className="text-sm text-muted-foreground">
                    {t(
                      editor === "grant"
                        ? "meshDrive.grantHint"
                        : "meshDrive.sendHint",
                    )}
                  </p>
                </div>
              )}
              {editor === "trash" ||
              editor === "purge" ||
              editor === "revoke" ? (
                <span className="max-w-full break-all">
                  {t(
                    editor === "trash"
                      ? "meshDrive.trashWarning"
                      : editor === "purge"
                        ? "meshDrive.confirm"
                        : "meshDrive.revoke",
                  )}{" "}
                  ·{" "}
                  {[
                    archive
                      ? channels.find((c) => c.channel_id === selected?.parent)
                          ?.name
                      : null,
                    archive ? selected?.parent || group : group,
                    ...trail.map(
                      (folder) => folder.name || "… #" + folder.id.slice(-8),
                    ),
                    selected?.name,
                  ]
                    .filter(Boolean)
                    .join(" / ")}{" "}
                  · {selected?.id.slice(-8)}
                </span>
              ) : ["retain", "repair", "release"].includes(editor) ? (
                <>
                  {editor === "release" && (
                    <span className="break-all">
                      {selected?.name} · {selected?.id.slice(-8)}
                    </span>
                  )}
                  <select
                    required
                    className="h-9 min-w-0 flex-1 rounded-md border bg-background px-2"
                    aria-label={t("meshDrive." + editor)}
                    value={value}
                    onChange={(e) => setValue(e.target.value)}
                  >
                    <option value="">{t("meshDrive.office")}</option>
                    {stores.map(([id, pin]) => (
                      <option key={id} value={id}>
                        {pin.split("@")[1]} · {id.slice(-6)}
                      </option>
                    ))}
                    {peers
                      .filter(
                        (p) =>
                          p.post_office &&
                          !stores.some(([id]) => id === p.user_id),
                      )
                      .map((p) => (
                        <option key={p.user_id} value={p.user_id}>
                          {p.name} · {p.user_id.slice(-6)}
                        </option>
                      ))}
                  </select>
                </>
              ) : editor === "send" || editor === "grant" ? (
                <DriveAudience
                  query={recipientQuery}
                  onQuery={(query) => {
                    recipientFilter.current.query = query;
                    setRecipientQuery(query);
                  }}
                  value={value}
                  onChange={(next) => {
                    setPreviousRecipient("");
                    setValue(next);
                  }}
                  choices={audiences}
                />
              ) : (
                <Input
                  className="min-w-0 flex-1"
                  required
                  maxLength={
                    editor === "rename" || editor === "folder" ? 255 : undefined
                  }
                  ref={nameInput}
                  onSelect={(event) => {
                    const node = event.currentTarget;
                    if (
                      (editor === "rename" || editor === "folder") &&
                      !checking
                    )
                      nameRange.current = {
                        start: node.selectionStart ?? 0,
                        end: node.selectionEnd ?? 0,
                        direction: node.selectionDirection ?? "none",
                      };
                  }}
                  aria-label={t("meshDrive." + editor)}
                  value={value}
                  onChange={(e) => setValue(e.target.value)}
                />
              )}
              {editor === "grant" && (
                <label className="grid gap-1 text-xs text-muted-foreground">
                  {t("meshDrive.duration")}
                  <select
                    className="h-9 rounded-md border bg-background px-2 text-sm text-foreground"
                    aria-label={t("meshDrive.duration")}
                    value={days}
                    onChange={(e) => setDays(Number(e.target.value))}
                  >
                    <option value={0}>{t("meshDrive.untilRevoked")}</option>
                    {[1, 7, 30, 90, 365].map((n) => (
                      <option key={n} value={n}>
                        {new Intl.NumberFormat(i18n.language, {
                          style: "unit",
                          unit: "day",
                          unitDisplay: "long",
                        }).format(n)}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <Button
                size="sm"
                type="submit"
                data-skip-restore={
                  ["trash", "release", "purge", "revoke"].includes(editor)
                    ? ""
                    : undefined
                }
                disabled={
                  checking ||
                  !page ||
                  (editor === "rename" && selected?.shared && !accessReady) ||
                  (editor === "grant" && (!sharing || !accessReady)) ||
                  (editor === "rename" && !selected) ||
                  ((editor === "grant" || editor === "send") && !validRecipient)
                }
                variant={
                  editor === "trash" ||
                  editor === "purge" ||
                  editor === "revoke" ||
                  editor === "release"
                    ? "destructive"
                    : "default"
                }
              >
                {t("meshDrive." + editor)}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                autoFocus={
                  editor === "trash" ||
                  editor === "purge" ||
                  editor === "revoke" ||
                  editor === "release"
                }
                onClick={() => {
                  leaveEditor(true);
                }}
              >
                {t("meshDrive.cancel")}
              </Button>
            </form>
          )}
          {!choosingRecipient && !moving && !remote && !archive && (
            <div className="grid gap-2 border-t pt-2">
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="outline"
                  ref={openLinkTrigger}
                  onClick={() => setLinkMode("open")}
                >
                  {t("meshDrive.openLink")}
                </Button>
                {!trash && (
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setBackup(true)}
                  >
                    {t("meshDrive.backupMenu")}
                  </Button>
                )}
              </div>
              {!remote && !archive && !moving && (
                <fieldset
                  hidden={!page}
                  disabled={!page || !!placing || !!uploading}
                  className="min-w-0"
                >
                  <details
                    className="text-sm"
                    onToggle={(event) => {
                      if (!event.currentTarget.open) confirmStore(undefined);
                    }}
                    onKeyDown={(event) => {
                      if (
                        removeStore &&
                        event.key === "Escape" &&
                        !event.nativeEvent.isComposing &&
                        event.nativeEvent.keyCode !== 229
                      ) {
                        event.preventDefault();
                        event.stopPropagation();
                        cancelStore();
                      } else closeDisclosure(event);
                    }}
                  >
                    <summary className="cursor-pointer">
                      {t("meshDrive.stores")}
                      {pin && (
                        <span className="text-muted-foreground">
                          {" "}
                          · {t("meshDrive.unsavedAddress")}
                        </span>
                      )}
                    </summary>
                    <form
                      className="flex gap-2 my-2"
                      onSubmit={(e) => {
                        e.preventDefault();
                        void run("addStore");
                      }}
                    >
                      <Input
                        required
                        maxLength={200}
                        data-workspace-row="drive-store-address"
                        aria-label={t("meshDrive.storeAddress")}
                        placeholder={t("meshDrive.storeAddress")}
                        value={pin}
                        onChange={(e) => setPin(e.target.value)}
                      />
                      <Button type="submit" size="sm">
                        {t("meshDrive.addStore")}
                      </Button>
                    </form>
                    {stores.map(([id, address]) => (
                      <div
                        className="flex flex-wrap items-center gap-2"
                        key={id}
                      >
                        <span className="break-all">
                          {address.split("@")[1]} · {id}
                        </span>
                        <Button
                          size="sm"
                          variant="outline"
                          aria-expanded={removeStore === address}
                          onClick={(event) => {
                            storeTrigger.current = event.currentTarget;
                            confirmStore(address);
                          }}
                        >
                          {t("meshDrive.removeStore")}
                        </Button>
                        {removeStore === address && (
                          <div
                            role="group"
                            aria-label={t("meshDrive.removeStore") + " · " + id}
                            className="flex flex-wrap items-center gap-2"
                          >
                            <Button
                              autoFocus
                              size="sm"
                              variant="ghost"
                              onClick={cancelStore}
                            >
                              {t("common.cancel")}
                            </Button>
                            <Button
                              data-skip-restore=""
                              size="sm"
                              variant="destructive"
                              onClick={() => {
                                confirmStore(undefined);
                                void run("removeStore", undefined, id);
                              }}
                            >
                              {t("meshDrive.removeStore")} · {id}
                            </Button>
                          </div>
                        )}
                      </div>
                    ))}
                  </details>
                </fieldset>
              )}
            </div>
          )}
        </fieldset>
      </div>
    </WorkspacePanel>
  );
}
