import {
  indexResourceCopies,
  pageFrontier,
  resourcePeers,
} from "@/lib/resourceDirectory";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { waitForDriveWindow } from "./driveScheduling";
import { SourceAvatar } from "./DriveAvatar";
import {
  isRefreshVisible,
  scheduleRefreshDeadline,
} from "@/lib/recoveryRefresh";
import {
  useMemo,
  useCallback,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Download, RefreshCw, Network } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { ChannelInfo } from "@/lib/types";
import { resumeWorkspaceRow } from "@/lib/chatLayout";
import { humanSize } from "@/lib/format";
import {
  NativeReadUnavailable,
  readWithDeadline,
  startTrackedRead,
} from "@/lib/readDeadline";
import { useChat } from "@/store/chat";
import { WorkspacePanel } from "../WorkspacePanel";
import { listArchive, listRemote, type Entry } from "./driveRemote";

export type Origin = {
  local?: true;
  source: string;
  device: string;
  label: string;
  alternatives?: {
    source: string;
    device: string;
    id: string;
    revision: number;
  }[];
};
const originKey = (o: Origin) => o.source + "/" + o.device;
type Cursor = Origin & {
  offset: number;
  recheck?: boolean;
  peerName?: string;
  issue?: ReturnType<typeof listingIssue>;
};

function listingIssue(error: unknown) {
  if (error instanceof NativeReadUnavailable)
    return error.message === "Native read timed out"
      ? "listingTimeout"
      : "listingBusy";
  if (
    error &&
    typeof error === "object" &&
    "kind" in error &&
    error.kind === "invalid-input" &&
    "message" in error &&
    error.message === "Drive is busy"
  )
    return "listingBusy";
  // The publisher deliberately does not distinguish unavailable and denied.
  return "listingUnavailable";
}
type Row = { origin: Origin; file: Entry };
type Props = {
  catalog?: ChannelInfo;
  catalogRevision?: number;
  owner: string;
  channels: ChannelInfo[];
  busy: boolean;
  error: string;
  notice: string;
  leave: (origin?: Origin, groupId?: string) => void;
  transfer: (
    op: "save" | "export" | "pin",
    file: Entry,
    origin: Origin,
  ) => void;
};

function scopes({ origin, file }: Row, own: string | null | undefined) {
  if (origin.local) return ["group"];
  if (origin.source === "office") return ["officeFiles"];
  if (origin.source === own) return ["linked"];
  const mask = file.access_mask ?? 0;
  const tags = [];
  if (mask & 1) tags.push("directFiles");
  if (mask & 2) tags.push("publicLan");
  if (mask & 4) tags.push("publicReachable");
  if (mask & 8 || file.parent?.length === 64) tags.push("group");
  return tags.length ? tags : ["legacyFiles"];
}
function extension(file: Entry) {
  const dot = file.name.lastIndexOf(".");
  return dot < 0 ? "" : file.name.slice(dot + 1).toLowerCase();
}
function sources(group?: string, localLabel = ""): Cursor[] {
  const { peers, myId, myAccountId, channelMembersById } = useChat.getState();
  const devices = new Map<string, Cursor>();
  // Never disclose a group selector to arbitrary discovered devices.
  // The host still checks current membership on each listing and read.
  const members = new Map<string, string>();
  if (group) {
    if (!myId || !myAccountId) return [];
    devices.set(myId, {
      local: true,
      source: myAccountId,
      device: myId,
      label: localLabel,
      offset: 0,
    });
    for (const m of channelMembersById[group] ?? [])
      if (!m.pending && m.account_id) members.set(m.user_id, m.account_id);
    if (members.get(myId) !== myAccountId) return [...devices.values()];
  }
  for (const peer of resourcePeers(peers, {
    kind: "direct",
    self: myId,
    offices: !group,
  })) {
    const source = peer.post_office ? "office" : peer.account_id;
    if (
      !source ||
      (group &&
        (source === myAccountId || members.get(peer.user_id) !== source))
    )
      continue;
    const label =
      (source === myAccountId ? "" : peer.name + " · ") +
      peer.user_id.slice(-6);
    devices.set(peer.user_id, {
      source,
      device: peer.user_id,
      label,
      peerName: source !== myAccountId ? peer.name : undefined,
      offset: 0,
    });
  }
  return [...devices.values()];
}

// One foreground listing at a time leaves the second native slot for transfers.
// Keep continuations behind every unvisited device, including across batches.
const batchSize = 20;
const windowSize = 2000;
export function DriveNetwork({
  catalog,
  catalogRevision = 0,
  owner,
  channels,
  busy,
  error,
  notice,
  leave,
  transfer,
}: Props) {
  const { t } = useTranslation();
  const group = catalog?.channel_id;
  const lastPageStart = windowSize - (group ? 100 : 20);
  const own = useChat((s) => s.myAccountId);
  const [epoch, refresh] = useState(0);
  const [rows, setRows] = useState<Row[]>([]);
  const [failed, setFailed] = useState<Cursor[]>([]);
  const failedPages = useEffectEvent(() => failed);
  const [restoring, setRestoring] = useState(false);
  const [sharingOff, setSharingOff] = useState(false);
  const [unscanned, setUnscanned] = useState(false);
  const [sourceCount, setSourceCount] = useState(0);
  const [pending, setPending] = useState(0);
  const [running, setRunning] = useState(false);
  const [sourceFilter, selectSource] = useState<Origin>();
  const filter = sourceFilter ? originKey(sourceFilter) : "";
  const [query, setQuery] = useState("");
  const [access, setAccess] = useState("");
  const [sort, setSort] = useState("found");
  const [ext, setExt] = useState("");
  const [limit, setLimit] = useState(60);
  const further = useRef<HTMLButtonElement>(null);
  const launch = useRef<(retry?: Cursor, scan?: boolean) => void>(() => {});
  const drain = useRef<Promise<void> | null>(null);
  // The Activity owns one bounded window. Only explicit Refresh starts over.
  const session = useRef<{
    owner: string;
    epoch: number;
    catalogRevision: number;
    initial: Set<string>;
    queue: Cursor[];
    disabled: Map<string, string>;
    files: Map<string, Row>;
    order: Map<string, number>;
  } | null>(null);
  const [waiting, setWaiting] = useState(false);
  const heading = useRef<HTMLDivElement>(null);
  const scroll = useRef(0);
  const anchor = useRef<{ key: string; top: number; page: string } | null>(
    null,
  );
  const stalled = useRef<Cursor | undefined>(undefined);
  useLayoutEffect(() => {
    let active = true;
    let reading = false;
    const pane = heading.current?.parentElement;
    let scrollOrigin: number | undefined;
    function commitScroll() {
      if (scrollOrigin === undefined || pane?.scrollTop === scrollOrigin)
        return;
      scrollOrigin = undefined;
      anchor.current = null;
      scroll.current = 0;
    }
    function userScroll(event?: Event) {
      if (
        event?.type === "pointerdown" &&
        (event.target !== pane ||
          !pane ||
          !(event instanceof PointerEvent) ||
          event.clientX <
            pane.getBoundingClientRect().left +
              pane.clientLeft +
              pane.clientWidth)
      )
        return;
      scrollOrigin = pane?.scrollTop;
    }
    function scrollKey(event: KeyboardEvent) {
      if (
        event.defaultPrevented ||
        (event.target instanceof HTMLElement &&
          event.target.closest("input,textarea,select,[contenteditable]"))
      )
        return;
      if (
        ["PageDown", "PageUp", "Home", "End", "ArrowDown", "ArrowUp"].includes(
          event.key,
        )
      )
        userScroll();
    }
    pane?.addEventListener("scroll", commitScroll);
    pane?.addEventListener("wheel", userScroll, { passive: true });
    pane?.addEventListener("touchmove", userScroll, { passive: true });
    pane?.addEventListener("pointerdown", userScroll);
    pane?.addEventListener("keydown", scrollKey);
    const snapshot = () => sources(group, t("meshDrive.onDevice"));
    const available = snapshot();
    const resume =
      session.current?.owner === owner &&
      session.current.epoch === epoch &&
      session.current.catalogRevision === catalogRevision;
    if (!resume) {
      session.current = {
        owner,
        epoch,
        catalogRevision,
        initial: new Set(available.map(originKey)),
        queue: available,
        disabled: new Map(),
        files: new Map(),
        order: new Map(),
      };
      setRows([]);
      setFailed([]);
      setLimit(60);
      scroll.current = 0;
      anchor.current = null;
    }
    const { files, order, disabled } = session.current!;
    let queue = session.current!.queue;
    const eligible = new Map(available.map((c) => [c.device, c]));
    for (const [device, key] of disabled) {
      const cursor = eligible.get(device);
      if (cursor && originKey(cursor) === key) eligible.delete(device);
      else disabled.delete(device);
    }
    setSharingOff(disabled.size > 0);
    setSourceCount(eligible.size);
    setUnscanned(
      available.some((c) => !session.current!.initial.has(originKey(c))),
    );
    const reconcile = (c: Cursor) => {
      const current = eligible.get(c.device);
      return current?.source === c.source
        ? [{ ...c, label: current.label, peerName: current.peerName }]
        : [];
    };
    if (resume) {
      queue = session.current!.queue = queue.flatMap(reconcile);
      setFailed((old) => old.flatMap(reconcile));
    }
    selectSource((old) => {
      if (!old) return;
      const fresh = eligible.get(old.device);
      return fresh?.source === old.source
        ? fresh
        : {
            ...old,
            label: t("presence.offline") + " · " + old.device.slice(-6),
          };
    });
    // Retain progress, never authorization. Re-read the previous window's
    // distinct source pages ahead of unseen continuations, under the same cap.
    if (resume && files.size) {
      const pages = new Set<Cursor>();
      for (const row of files.values()) pages.add(row.origin as Cursor);
      const previous = Array.from(pages)
        .flatMap(reconcile)
        .map((c) => ({ ...c, recheck: true }));
      // Retain ranks for the unread part of an interrupted revalidation.
      if (!queue.some((cursor) => cursor.recheck)) {
        const ranked = Array.from(files.keys()).sort(
          (a, b) => (order.get(a) ?? windowSize) - (order.get(b) ?? windowSize),
        );
        order.clear();
        for (const key of ranked) order.set(key, order.size);
      }
      // Put the reader's page into the first bounded batch even in a deep window.
      const at = previous.findIndex(
        (c) =>
          JSON.stringify([c.source, c.device, c.offset]) ===
          anchor.current?.page,
      );
      if (at >= batchSize) previous.unshift(...previous.splice(at - 1, 2));
      queue.unshift(...previous);
      files.clear();
      setRows([]);
    }
    // Earlier pages may finish after a prioritized page. Only extend the
    // last known page per device, including pages awaiting explicit retry.
    const retries = resume ? failedPages().flatMap(reconcile) : [];
    const frontier = pageFrontier([...queue, ...retries], 20);
    setRestoring(queue.some((c) => c.recheck));
    setPending(queue.length);
    setRunning(false);
    stalled.current = undefined;
    setWaiting(false);

    // Recover only an interrupted or failed first page. Never admit a new
    // identity or revive a retired request while the old reader is draining.
    const interrupted = new Set<string>();
    const recovered = new Set<string>();
    const ready = new Map<string, Cursor>();
    let currentRead: Cursor | undefined;
    const firstFailures = new Set(
      retries.filter((c) => !c.offset).map(originKey),
    );
    const valid = (c: Origin) => eligible.get(c.device)?.source === c.source;
    const unsubscribe = useChat.subscribe((next, prev) => {
      if (
        next.peers === prev.peers &&
        next.myId === prev.myId &&
        (!group ||
          (next.channelMembersById[group] === prev.channelMembersById[group] &&
            next.myAccountId === prev.myAccountId))
      )
        return;
      const live = new Map(snapshot().map((c) => [originKey(c), c]));
      if (group)
        setUnscanned(
          [...live.values()].some((c) => !valid(c) && !disabled.has(c.device)),
        );
      const before = disabled.size;
      for (const [device, key] of disabled) {
        if (!live.has(key)) disabled.delete(device);
      }
      if (before && !disabled.size) setSharingOff(false);
      for (const key of interrupted) {
        const cursor = live.get(key);
        if (cursor) ready.set(key, cursor);
        else ready.delete(key);
      }
      const retired = new Set<string>();
      for (const [id, cursor] of eligible)
        if (!live.has(originKey(cursor))) {
          const key = originKey(cursor);
          if (
            !recovered.has(key) &&
            interrupted.size + recovered.size < batchSize &&
            (firstFailures.delete(key) ||
              (currentRead?.device === id && !currentRead.offset))
          )
            interrupted.add(key);
          retired.add(id);
          eligible.delete(id);
          frontier.retire(id);
        }
      if (!retired.size) {
        recover();
        return;
      }
      retire(retired);
      recover();
    });
    function retire(retired: Set<string>, paused = false) {
      setSourceCount(eligible.size);
      for (const [key, row] of files) if (!valid(row.origin)) files.delete(key);
      queue = session.current!.queue = queue.filter(valid);
      // React may apply these updates after a reconnect in the same batch.
      // Capture the retirement, not the mutable membership of the next visit.
      setRows((old) => old.filter((row) => !retired.has(row.origin.device)));
      setFailed((old) => old.filter((c) => !retired.has(c.device)));
      if (stalled.current && retired.has(stalled.current.device)) {
        stalled.current = undefined;
        setWaiting(false);
      }
      setPending(queue.length);
      setRestoring(queue.some((c) => c.recheck));
      selectSource((old) =>
        old && retired.has(old.device)
          ? paused
            ? undefined
            : {
                ...old,
                label: t("presence.offline") + " · " + old.device.slice(-6),
              }
          : old,
      );
    }
    // Publish the first result immediately. Coalesce subsequent pages without
    // extending the first dirty deadline, and flush the tail before going idle.
    let cancelPublish: (() => void) | undefined;
    let dirty = false;
    function publish() {
      cancelPublish?.();
      cancelPublish = undefined;
      if (!active || !dirty) return;
      dirty = false;
      setPending(queue.length);
      setRows(
        order.size
          ? Array.from(files.entries())
              .sort(
                ([a], [b]) =>
                  (order.get(a) ?? windowSize) - (order.get(b) ?? windowSize),
              )
              .map(([, row]) => row)
          : Array.from(files.values()),
      );
    }
    const windowWait = new AbortController();
    function recover() {
      if (!active || reading || !ready.size || files.size > lastPageStart)
        return;
      const cursor = ready.values().next().value!;
      const key = originKey(cursor);
      ready.delete(key);
      interrupted.delete(key);
      recovered.add(key);
      eligible.set(cursor.device, cursor);
      setSourceCount(eligible.size);
      queue.unshift(cursor);
      void run(undefined, false, true);
    }
    const run = async (retry?: Cursor, scan?: boolean, recovery = false) => {
      if (reading || !active || (retry && !valid(retry))) return;
      reading = true;
      setRunning(true);
      if (retry && files.size > lastPageStart) {
        queue.unshift(retry);
        setFailed((old) => old.filter((c) => c !== retry));
        setPending(queue.length);
        reading = false;
        setRunning(false);
        return;
      }
      if (files.size > lastPageStart) {
        files.clear();
        order.clear();
        setRows([]);
        setLimit(60);
      }

      const count =
        retry || recovery
          ? 1
          : scan
            ? batchSize
            : Math.min(batchSize, queue.length);
      setPending(queue.length);
      for (
        let i = 0;
        i < count && (retry || queue.length > 0) && files.size <= lastPageStart;
        i++
      ) {
        try {
          const previous = drain.current;
          if (previous) await readWithDeadline(() => previous);
        } catch {
          if (!active) return;
          if (retry && !valid(retry)) break;
          stalled.current = retry;
          setWaiting(true);
          break;
        }
        while (active && !isRefreshVisible())
          await waitForDriveWindow(windowWait.signal);
        if (!active) return;
        stalled.current = undefined;
        setWaiting(false);
        const cursor = retry ?? queue[0];
        if (!cursor || !valid(cursor)) break;
        const { source, device, offset } = cursor;
        currentRead = cursor;
        const read = startTrackedRead(() =>
          cursor.local && group
            ? listArchive(owner, group, offset)
            : listRemote(owner, source, device, offset, group),
        );
        drain.current = read.settled;
        void read.settled.then(() => {
          if (drain.current === read.settled) drain.current = null;
        });
        try {
          const page = await read.result;
          currentRead = undefined;
          if (!active) return;
          if (!valid(cursor)) continue;
          if (page.sharing_disabled) {
            // A pause supersedes earlier pages and their pending cursors.
            // Retiring the source also removes this request from the queue.
            disabled.set(device, originKey(cursor));
            eligible.delete(device);
            firstFailures.delete(originKey(cursor));
            setSharingOff(true);
            retire(new Set([device]), true);
            continue;
          }
          if (retry) setFailed((old) => old.filter((c) => c !== retry));
          if (!offset) firstFailures.delete(originKey(cursor));
          const waiting = cursor.local
            ? new Set(page.archive_waiting)
            : undefined;
          for (const file of page.entries) {
            if (waiting?.has(file.id)) continue;
            // Scoped personal grants have no archive parent. An archive
            // belonging to a different group cannot supply a fallback.
            if (
              group &&
              (file.folder ||
                (file.parent !== group &&
                  (cursor.local || file.parent || file.access_mask !== 8)))
            )
              continue;
            files.set(JSON.stringify([source, device, file.id]), {
              file,
              origin: cursor,
            });
          }
          const next = page.more
            ? frontier.advance(device, offset, cursor.local ? 100 : 20)
            : undefined;
          if (next !== undefined)
            queue.push({ ...cursor, recheck: false, offset: next });
          dirty = true;
        } catch (cause) {
          currentRead = undefined;
          if (!active) return;
          if (!valid(cursor)) continue;
          if (!offset) firstFailures.add(originKey(cursor));
          const failure: Cursor = { ...cursor, issue: listingIssue(cause) };
          setFailed((old) =>
            retry
              ? old.map((c) => (c === retry ? failure : c))
              : [...old, failure],
          );
        }
        if (!retry) queue.shift();
        if (dirty) {
          if (i === 0) publish();
          else cancelPublish ??= scheduleRefreshDeadline(80, publish);
        } else setPending(queue.length);
      }
      if (!active) return;
      publish();
      setRestoring(queue.some((c) => c.recheck));
      reading = false;
      setRunning(false);
      recover();
    };
    launch.current = (cursor, scan) => void run(cursor, scan);
    if (queue.length) void run();
    return () => {
      unsubscribe();
      cancelPublish?.();
      windowWait.abort();
      pane?.removeEventListener("scroll", commitScroll);
      pane?.removeEventListener("wheel", userScroll);
      pane?.removeEventListener("touchmove", userScroll);
      pane?.removeEventListener("pointerdown", userScroll);
      pane?.removeEventListener("keydown", scrollKey);
      // A second suspension may occur before the original page returns.
      // Preserve that row until revalidation finishes or the user navigates.
      if (pane && !anchor.current) {
        scroll.current = pane.scrollTop;
        const top = pane.getBoundingClientRect().top;
        const first = Array.from(
          pane.querySelectorAll<HTMLElement>("[data-drive-file]"),
        ).find((row) => row.getBoundingClientRect().bottom > top);
        if (first)
          anchor.current = {
            key: first.dataset.driveFile!,
            page: first.dataset.drivePage!,
            top: first.getBoundingClientRect().top - top,
          };
      }
      active = false;
    };
  }, [owner, epoch, t, group, lastPageStart, catalogRevision]);
  useLayoutEffect(() => {
    const pane = heading.current?.parentElement;
    if (!pane || running || busy || waiting) return;
    if (!rows.length) {
      resumeWorkspaceRow(pane, !!failed.length);
      return;
    }
    if (anchor.current) {
      const row = Array.from(
        pane.querySelectorAll<HTMLElement>("[data-drive-file]"),
      ).find((row) => row.dataset.driveFile === anchor.current?.key);
      if (
        !row &&
        (session.current?.queue.some((c) => c.recheck) ||
          failed.some(
            (c) =>
              JSON.stringify([c.source, c.device, c.offset]) ===
              anchor.current?.page,
          ))
      )
        return;
      if (row)
        pane.scrollTop +=
          row.getBoundingClientRect().top -
          pane.getBoundingClientRect().top -
          anchor.current.top;
      else pane.scrollTop = scroll.current;
      if (!session.current?.queue.some((c) => c.recheck)) anchor.current = null;
    } else if (scroll.current) pane.scrollTop = scroll.current;
    // A retained row can disappear on a later page of the same recheck.
    if (!anchor.current) scroll.current = 0;
    resumeWorkspaceRow(
      pane,
      !!failed.length || session.current?.queue.some((c) => c.recheck),
    );
  }, [running, rows, busy, failed, waiting]);
  const label = useCallback(
    (o: Origin) =>
      !o.local && o.source === own
        ? t("meshDrive.linked") + " · " + o.label
        : o.label,
    [own, t],
  );
  const groupsById = useMemo(
    () => new Map(channels.map((c) => [c.channel_id, c])),
    [channels],
  );
  const origins = useMemo(() => {
    const origins = new Map(rows.map((r) => [originKey(r.origin), r.origin]));
    if (sourceFilter && !origins.has(filter)) origins.set(filter, sourceFilter);
    return origins;
  }, [rows, sourceFilter, filter]);
  const extensions = useMemo(
    () =>
      [
        ...new Set(
          [...rows.map((r) => extension(r.file)), ext].filter(Boolean),
        ),
      ].sort(),
    [rows, ext],
  );
  const term = query.trim().toLowerCase();
  const copies = useMemo(() => indexResourceCopies(rows), [rows]);
  const matches = useMemo(() => {
    // Filter copies before choosing the displayed source. Preserve discovery
    // order when the first matching copy differs from the original one.
    const result = copies.select(
      ({ origin, file }) =>
        (!access || scopes({ origin, file }, own).includes(access)) &&
        (!filter || originKey(origin) === filter) &&
        (!ext || extension(file) === ext) &&
        (!term ||
          file.name.toLowerCase().includes(term) ||
          label(origin).toLowerCase().includes(term)),
    );
    if (sort === "found") return result;
    return result.sort(([{ file: a }], [{ file: b }]) =>
      sort === "name"
        ? a.name.localeCompare(b.name)
        : sort === "size"
          ? b.size - a.size
          : b.modified - a.modified,
    );
  }, [copies, access, filter, ext, term, sort, own, label]);
  const selectStyle =
    "h-9 w-full min-w-0 truncate rounded-md border bg-background px-2 text-sm";
  return (
    <WorkspacePanel
      frame="workspace"
      closeDisabled={busy}
      className="@container flex flex-col gap-3 overflow-y-auto p-4"
      onEscapeKeyDown={(e) => {
        if (
          e.target instanceof HTMLSelectElement &&
          typeof CSS !== "undefined" &&
          CSS.supports("selector(:open)") &&
          e.target.matches(":open")
        )
          return;
        e.preventDefault();
        const disclosure =
          e.target instanceof Element
            ? e.target.closest<HTMLDetailsElement>("details[open]")
            : null;
        if (disclosure) {
          disclosure.open = false;
          disclosure.querySelector("summary")?.focus();
          return;
        }
        if (
          query &&
          e.target instanceof HTMLInputElement &&
          e.target.type === "search"
        )
          return;
        if (!busy) leave();
      }}
    >
      <div ref={heading} className="contents">
        <DialogHeader className="pr-8">
          <DialogTitle className="flex items-center gap-2">
            <Network size={18} />
            {catalog
              ? t("meshDrive.groupCatalog") + " · " + catalog.name
              : t("meshDrive.network")}
          </DialogTitle>
          <DialogDescription>
            {t(catalog ? "meshDrive.catalogHint" : "meshDrive.networkHint")}
          </DialogDescription>
        </DialogHeader>
      </div>
      <div className="grid grid-cols-2 items-center gap-2 @[520px]:grid-cols-[auto_minmax(0,1fr)_auto]">
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => leave()}
        >
          <ArrowLeft />
          {t("meshDrive.back")}
        </Button>
        <Input
          autoFocus
          data-workspace-row="network-search"
          className="col-span-2 row-start-2 min-w-0 @[520px]:col-auto @[520px]:row-auto"
          type="search"
          aria-label={t("meshDrive.findLoaded")}
          placeholder={t("meshDrive.findLoaded")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229)
              return;
            if (e.key === "Escape" && query) {
              e.preventDefault();
              e.stopPropagation();
              setQuery("");
              return;
            }
            if (e.key === "Enter" && term && pending && !busy && !running) {
              e.preventDefault();
              if (rows.length > lastPageStart) further.current?.focus();
              else launch.current(undefined, true);
            }
          }}
        />
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => refresh((n) => n + 1)}
        >
          <RefreshCw />
          {t("meshDrive.reload")}
        </Button>
      </div>
      <div className="grid grid-cols-2 gap-2 @[660px]:grid-cols-4">
        {!catalog && (
          <AppSelect
            className={selectStyle}
            aria-label={t("meshDrive.allAccess")}
            value={access}
            onChange={(e) => setAccess(e.target.value)}
          >
            <option value="">{t("meshDrive.allAccess")}</option>
            {[
              "directFiles",
              "publicLan",
              "publicReachable",
              "group",
              "linked",
              "officeFiles",
              "legacyFiles",
            ].map((tag) => (
              <option key={tag} value={tag}>
                {t("meshDrive." + tag)}
              </option>
            ))}
          </AppSelect>
        )}
        <AppSelect
          className={selectStyle}
          aria-label={t("meshDrive.sources")}
          value={filter}
          onChange={(e) => selectSource(origins.get(e.target.value))}
        >
          <option value="">{t("meshDrive.sources")}</option>
          {[...origins.values()].map((o) => (
            <option key={originKey(o)} value={originKey(o)}>
              {label(o)}
            </option>
          ))}
        </AppSelect>
        <AppSelect
          className={selectStyle}
          aria-label={t("meshDrive.types")}
          value={ext}
          onChange={(e) => setExt(e.target.value)}
        >
          <option value="">{t("meshDrive.types")}</option>
          {extensions.map((x) => (
            <option key={x} value={x}>
              .{x}
            </option>
          ))}
        </AppSelect>
        <AppSelect
          className={selectStyle}
          aria-label={t("meshDrive.order")}
          value={sort}
          onChange={(e) => setSort(e.target.value)}
        >
          {["found", "name", "size", "modified"].map((x) => (
            <option key={x} value={x}>
              {t("meshDrive.order_" + x)}
            </option>
          ))}
        </AppSelect>
      </div>
      {term && pending > 0 && (
        <Button
          size="sm"
          variant="outline"
          disabled={busy || running}
          ref={further}
          onClick={() => launch.current(undefined, true)}
        >
          {t(
            rows.length > lastPageStart
              ? "meshDrive.nextWindow"
              : "meshDrive.searchFurther",
          )}
        </Button>
      )}
      <div role="status" className="text-sm text-muted-foreground">
        {unscanned && <p>{t("meshDrive.newSources")}</p>}
        {!sourceCount && sharingOff
          ? null
          : !copies.count && !pending && !running
            ? t("meshDrive.scanSources", { sources: sourceCount })
            : t("meshDrive.results", {
                shown: Math.min(limit, matches.length),
                total: copies.count,
                sources: sourceCount,
                pending,
              })}{" "}
        {restoring && !running && (
          <Button
            variant="outline"
            size="sm"
            disabled={busy}
            data-restore-results=""
            onClick={() => launch.current()}
          >
            {t("meshDrive.resumeListing")}
          </Button>
        )}
        {(running || busy) && t("meshDrive.loading")} {notice}
      </div>
      {waiting && (
        <p role="alert">
          {t("meshDrive.listingBusy")}{" "}
          <Button
            disabled={busy || running}
            data-restore-results=""
            onClick={() => {
              heading.current
                ?.closest<HTMLElement>('[data-active-workspace="true"]')
                ?.focus({ preventScroll: true });
              launch.current(stalled.current);
            }}
          >
            {t("common.retry")}
          </Button>
        </p>
      )}
      {error && (
        <p role="alert" className="break-words text-sm text-destructive">
          {error}
        </p>
      )}
      {failed.length > 0 && (
        <details
          key={failed.length === 1 ? "one" : "many"}
          open={failed.length === 1}
          className="rounded-lg border p-3 text-sm"
        >
          <DisclosureSummary className="cursor-pointer font-medium">
            {t("meshDrive.failedListings", { count: failed.length })}
          </DisclosureSummary>
          {!!rows.length && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                const pane = heading.current?.parentElement;
                if (!pane) return;
                anchor.current = null;
                scroll.current = 0;
                resumeWorkspaceRow(pane, false);
                const row =
                  pane.querySelector<HTMLElement>("[data-drive-file]");
                row?.scrollIntoView({ block: "nearest" });
                (
                  row?.querySelector<HTMLElement>(
                    "button:not(:disabled),a[href]",
                  ) ??
                  pane.closest<HTMLElement>('[data-active-workspace="true"]')
                )?.focus({ preventScroll: true });
              }}
            >
              {t("meshDrive.resumeTop")}
            </Button>
          )}
          {failed.map((c) => (
            <div
              key={JSON.stringify([c.source, c.device, c.offset])}
              className="mt-3 flex flex-wrap items-center gap-2"
            >
              <SourceAvatar source={c.source} device={c.device} />
              <div className="min-w-0 flex-1 basis-32">
                <div
                  className="font-medium [overflow-wrap:anywhere]"
                  title={label(c)}
                >
                  {label(c)}
                </div>
                <p className="text-muted-foreground">
                  {t("meshDrive." + c.issue)}
                </p>
              </div>
              <Button
                variant="outline"
                size="sm"
                disabled={running || busy}
                data-restore-results=""
                onClick={(event) => {
                  const trigger = event.currentTarget;
                  if (document.activeElement === trigger)
                    trigger
                      .closest<HTMLElement>('[data-active-workspace="true"]')
                      ?.focus({ preventScroll: true });
                  launch.current(c);
                }}
                aria-label={
                  t("common.retry") +
                  " · " +
                  label(c) +
                  (c.offset
                    ? " · #" + (1 + c.offset / (c.local ? 100 : 20))
                    : "")
                }
              >
                {t(
                  rows.length > lastPageStart
                    ? "meshDrive.retryNext"
                    : "common.retry",
                )}
              </Button>
            </div>
          ))}
        </details>
      )}
      {!running &&
        !matches.length &&
        !unscanned &&
        !waiting &&
        !error &&
        !failed.length &&
        !pending && (
          <p className="text-center text-muted-foreground">
            {t(
              !sourceCount
                ? sharingOff
                  ? "meshDrive.sharingOff"
                  : "meshDrive.noDevices"
                : rows.length || filter
                  ? "meshDrive.noMatches"
                  : "meshDrive.noAccessible",
            )}
          </p>
        )}
      <ul className="divide-y">
        {matches.slice(0, limit).map((copies) => {
          const local = copies.find((r) => r.origin.local);
          const remote = copies.find((r) => !r.origin.local);
          const { origin, file } = remote ?? copies[0];
          const exportRow = local ?? copies[0];
          const rowKey = JSON.stringify([
            origin.source,
            origin.device,
            file.id,
            file.revision,
          ]);
          // A single device may advertise many identical objects. Give each
          // independent host a chance before exhausting the transfer budget.
          const devices = new Set([origin.device]);
          const alternatives = copies
            .filter(({ origin: other }) => {
              if (other.local || devices.has(other.device)) return false;
              devices.add(other.device);
              return true;
            })
            .slice(0, 7)
            .map((r) => ({
              source: r.origin.source,
              device: r.origin.device,
              id: r.file.id,
              revision: r.file.revision,
            }));
          const target = alternatives.length
            ? { ...origin, alternatives }
            : origin;
          return (
            <li
              key={rowKey}
              data-drive-file={rowKey}
              data-drive-page={JSON.stringify([
                origin.source,
                origin.device,
                (origin as Cursor).offset,
              ])}
              className="flex flex-wrap items-center gap-2 py-3"
            >
              <div className="min-w-0 flex-auto basis-full @[560px]:basis-48">
                <p
                  className="text-sm font-medium [overflow-wrap:anywhere]"
                  dir="auto"
                >
                  {file.name}
                </p>
                {copies.map((r) => {
                  const channel =
                    catalog ??
                    (r.file.parent?.length === 64
                      ? groupsById.get(r.file.parent)
                      : undefined);
                  return (
                    <div
                      key={JSON.stringify([r.origin.device, r.file.id])}
                      className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
                    >
                      {r.origin.local ? (
                        <span className="font-medium">{label(r.origin)}</span>
                      ) : (
                        <button
                          disabled={busy}
                          className="inline-flex min-w-0 max-w-full items-center gap-1.5 text-primary hover:underline"
                          data-workspace-row={
                            "source:" +
                            JSON.stringify([
                              r.origin.source,
                              r.origin.device,
                              r.file.id,
                              r.file.revision,
                            ])
                          }
                          onClick={() =>
                            leave(
                              r.origin,
                              r.origin.source !== "office" &&
                                r.origin.source !== own &&
                                channel
                                ? channel.channel_id
                                : undefined,
                            )
                          }
                        >
                          <SourceAvatar
                            source={r.origin.source}
                            device={r.origin.device}
                          />{" "}
                          <span className="min-w-0 [overflow-wrap:anywhere]">
                            {label(r.origin)}
                          </span>
                        </button>
                      )}
                      {r.file.name !== file.name && (
                        <bdi className="min-w-0 max-w-full [overflow-wrap:anywhere]">
                          {r.file.name}
                        </bdi>
                      )}
                      {scopes(r, own).map((tag) => (
                        <span key={tag}>{t("meshDrive." + tag)}</span>
                      ))}
                      {channel?.owner_account_id && !local && (
                        <details key={channel.channel_id}>
                          <DisclosureSummary
                            data-workspace-row={
                              "pin:" +
                              JSON.stringify([
                                r.origin.device,
                                r.file.id,
                                r.file.revision,
                                channel.channel_id,
                              ])
                            }
                            className="cursor-pointer text-primary"
                          >
                            {t("meshDrive.pin")} · {channel.name}
                          </DisclosureSummary>
                          <p>{t("meshDrive.hostHint")}</p>
                          <Button
                            size="sm"
                            disabled={busy}
                            onClick={() =>
                              transfer(
                                "pin",
                                catalog
                                  ? { ...r.file, parent: catalog.channel_id }
                                  : r.file,
                                r.origin,
                              )
                            }
                          >
                            {t("meshDrive.pin")} · {channel.name}
                          </Button>
                        </details>
                      )}
                    </div>
                  );
                })}
                <span className="text-xs text-muted-foreground">
                  {humanSize(file.size)}
                </span>
              </div>
              <div className="flex max-w-full flex-wrap gap-2 [&>button]:h-auto [&>button]:min-h-8 [&>button]:whitespace-normal">
                {remote && (
                  <Button
                    variant="outline"
                    aria-label={[
                      t("meshDrive.saveIn"),
                      file.name,
                      label(origin),
                      "#" + file.id.slice(-8),
                    ].join(" · ")}
                    data-workspace-row={"save:" + rowKey}
                    size="sm"
                    disabled={busy}
                    onClick={() =>
                      transfer(
                        "save",
                        file,
                        origin.source === own ? origin : target,
                      )
                    }
                  >
                    {t("meshDrive.saveIn")}
                  </Button>
                )}
                <Button
                  size="sm"
                  disabled={busy}
                  aria-label={[
                    t("meshDrive.export"),
                    exportRow.file.name,
                    label(exportRow.origin),
                    "#" + exportRow.file.id.slice(-8),
                  ].join(" · ")}
                  data-workspace-row={"export:" + rowKey}
                  onClick={() =>
                    transfer("export", exportRow.file, local?.origin ?? target)
                  }
                >
                  <Download />
                  {t("meshDrive.export")}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
      {limit < matches.length ? (
        <Button variant="outline" onClick={() => setLimit((n) => n + 60)}>
          {t("meshDrive.moreFiles")}
        </Button>
      ) : (
        pending > 0 && (
          <Button
            variant="outline"
            disabled={running || busy}
            onClick={() => launch.current()}
          >
            {t(
              rows.length > lastPageStart
                ? "meshDrive.nextWindow"
                : "meshDrive.moreFiles",
            )}
          </Button>
        )
      )}
    </WorkspacePanel>
  );
}
