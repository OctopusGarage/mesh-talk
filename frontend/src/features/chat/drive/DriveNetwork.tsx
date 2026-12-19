import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Download, RefreshCw, Network } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { humanSize } from "@/lib/format";
import { startTrackedRead } from "@/lib/readDeadline";
import { useChat } from "@/store/chat";
import { WorkspacePanel } from "../WorkspacePanel";
import { listRemote, type Entry } from "./driveRemote";

export type Origin = { source: string; device: string; label: string };
type Cursor = Origin & { offset: number };
type Row = { origin: Origin; file: Entry };
type Props = {
  owner: string;
  busy: boolean;
  error: string;
  notice: string;
  leave: (origin?: Origin) => void;
  transfer: (op: "save" | "export", file: Entry, origin: Origin) => void;
};

function sources(): Cursor[] {
  const { peers, myId, myAccountId } = useChat.getState();
  const devices = new Map<string, Cursor>();
  for (const peer of peers) {
    if (
      peer.user_id === myId ||
      peer.online === false ||
      peer.directly_reachable === false
    )
      continue;
    const source = peer.post_office ? "office" : peer.account_id;
    if (!source) continue;
    const label =
      (source === myAccountId ? "" : peer.name + " · ") +
      peer.user_id.slice(-6);
    devices.set(peer.user_id, {
      source,
      device: peer.user_id,
      label,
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
  owner,
  busy,
  error,
  notice,
  leave,
  transfer,
}: Props) {
  const { t } = useTranslation();
  const own = useChat((s) => s.myAccountId);
  const [epoch, refresh] = useState(0);
  const [rows, setRows] = useState<Row[]>([]);
  const [failed, setFailed] = useState<Cursor[]>([]);
  const [pending, setPending] = useState(0);
  const [running, setRunning] = useState(false);
  const [filter, setFilter] = useState("");
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState("found");
  const [ext, setExt] = useState("");
  const [limit, setLimit] = useState(60);
  const launch = useRef<(retry?: Cursor) => void>(() => {});
  const drain = useRef(Promise.resolve());
  useLayoutEffect(() => {
    let active = true;
    let reading = false;
    const queue = sources();
    const files = new Map<string, Row>();
    setRows([]);
    setFailed([]);
    setLimit(60);
    setFilter("");
    setExt("");
    const run = async (retry?: Cursor) => {
      if (reading || !active) return;
      reading = true;
      setRunning(true);
      if (files.size > windowSize - 20) {
        files.clear();
        setRows([]);
        setLimit(60);
        setFilter("");
        setExt("");
      }
      if (retry) setFailed((old) => old.filter((c) => c !== retry));
      const count = retry ? 1 : Math.min(batchSize, queue.length);
      setPending(queue.length);
      for (let i = 0; i < count && files.size <= windowSize - 20; i++) {
        await drain.current;
        if (!active) return;
        const cursor = retry ?? queue.shift()!;
        const { source, device, offset } = cursor;
        const read = startTrackedRead(() =>
          listRemote(owner, source, device, offset),
        );
        drain.current = read.settled;
        try {
          const page = await read.result;
          if (!active) return;
          for (const file of page.entries)
            files.set(JSON.stringify([source, device, file.id]), {
              file,
              origin: cursor,
            });
          if (page.more) queue.push({ ...cursor, offset: offset + 20 });
          setRows([...files.values()]);
        } catch {
          if (!active) return;
          setFailed((old) => [...old, cursor]);
        }
        setPending(queue.length);
      }
      reading = false;
      setRunning(false);
    };
    launch.current = (cursor) => void run(cursor);
    void run();
    return () => {
      active = false;
    };
  }, [owner, epoch]);
  const label = (o: Origin) =>
    o.source === own ? t("meshDrive.linked") + " · " + o.label : o.label;
  const origins = new Map(rows.map((r) => [r.origin.device, r.origin]));
  const extension = (f: Entry) =>
    f.name.match(/\.([^.]+)$/)?.[1]?.toLowerCase() ?? "";
  const extensions = [
    ...new Set(rows.map((r) => extension(r.file)).filter(Boolean)),
  ].sort();
  const term = query.trim().toLowerCase();
  const matches = rows.filter(
    ({ origin, file }) =>
      (!filter || origin.device === filter) &&
      (!ext || extension(file) === ext) &&
      [file.name, label(origin)].some((s) => s.toLowerCase().includes(term)),
  );
  if (sort !== "found")
    matches.sort(({ file: a }, { file: b }) =>
      sort === "name"
        ? a.name.localeCompare(b.name)
        : sort === "size"
          ? b.size - a.size
          : b.modified - a.modified,
    );
  const selectStyle =
    "h-8 min-w-0 max-w-full rounded-md border bg-background px-2 text-sm";
  return (
    <WorkspacePanel
      frame="workspace"
      className="flex flex-col gap-3 overflow-y-auto p-4"
      onEscapeKeyDown={(e) => {
        e.preventDefault();
        if (!busy) leave();
      }}
    >
      <DialogHeader className="pr-8">
        <DialogTitle className="flex items-center gap-2">
          <Network size={18} />
          {t("meshDrive.network")}
        </DialogTitle>
        <DialogDescription>{t("meshDrive.networkHint")}</DialogDescription>
      </DialogHeader>
      <div className="flex flex-wrap items-center gap-2">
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
          className="min-w-36 flex-1"
          type="search"
          aria-label={t("meshDrive.findLoaded")}
          placeholder={t("meshDrive.findLoaded")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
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
        <select
          className={selectStyle}
          aria-label={t("meshDrive.sources")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        >
          <option value="">{t("meshDrive.sources")}</option>
          {[...origins.values()].map((o) => (
            <option key={o.device} value={o.device}>
              {label(o)}
            </option>
          ))}
        </select>
        <select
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
        </select>
        <select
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
        </select>
      </div>
      <div role="status" className="text-sm text-muted-foreground">
        {t("meshDrive.results", {
          shown: matches.length,
          total: rows.length,
          sources: origins.size,
          pending,
        })}{" "}
        {(running || busy) && t("meshDrive.loading")} {notice}
      </div>
      {error && (
        <p role="alert" className="break-words text-sm text-destructive">
          {error}
        </p>
      )}
      {failed.length > 0 && (
        <details>
          <summary className="cursor-pointer text-sm">
            {t("common.loadFailed")} ({failed.length})
          </summary>
          {failed.map((c) => (
            <Button
              key={c.device}
              variant="ghost"
              size="sm"
              disabled={running || busy}
              onClick={() => launch.current(c)}
            >
              {t("common.retry")} · {label(c)}
            </Button>
          ))}
        </details>
      )}
      {!running && !matches.length && (
        <p className="text-center text-muted-foreground">
          {t("meshDrive.empty")}
        </p>
      )}
      <ul className="divide-y">
        {matches.slice(0, limit).map(({ origin, file }) => (
          <li
            key={JSON.stringify([origin.device, file.id, file.revision])}
            className="flex flex-wrap items-center gap-2 py-2"
          >
            <div className="min-w-0 flex-auto basis-48">
              <p className="break-all text-sm font-medium" dir="auto">
                {file.name}
              </p>
              <button
                disabled={busy}
                className="max-w-full truncate text-xs text-primary hover:underline"
                onClick={() => leave(origin)}
              >
                {label(origin)}
              </button>{" "}
              <span className="text-xs text-muted-foreground">
                {humanSize(file.size)}
              </span>
            </div>
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => transfer("save", file, origin)}
            >
              {t("meshDrive.saveIn")}
            </Button>
            <Button
              size="sm"
              disabled={busy}
              onClick={() => transfer("export", file, origin)}
            >
              <Download />
              {t("meshDrive.export")}
            </Button>
          </li>
        ))}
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
              rows.length > windowSize - 20
                ? "meshDrive.nextWindow"
                : "meshDrive.moreFiles",
            )}
          </Button>
        )
      )}
    </WorkspacePanel>
  );
}
