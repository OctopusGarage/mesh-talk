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
import type { ChannelInfo } from "@/lib/types";
import { humanSize } from "@/lib/format";
import { startTrackedRead } from "@/lib/readDeadline";
import { useChat } from "@/store/chat";
import { WorkspacePanel } from "../WorkspacePanel";
import { listRemote, type Entry } from "./driveRemote";

export type Origin = {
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
type Cursor = Origin & { offset: number };
type Row = { origin: Origin; file: Entry };
type Props = {
  owner: string;
  channels: ChannelInfo[];
  busy: boolean;
  error: string;
  notice: string;
  leave: (origin?: Origin) => void;
  transfer: (
    op: "save" | "export" | "pin",
    file: Entry,
    origin: Origin,
  ) => void;
};

function scopes({ origin, file }: Row, own: string | null | undefined) {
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
function mergeCopies(rows: Row[]) {
  const groups = new Map<string, Row[]>();
  for (const row of rows) {
    const { file, origin } = row;
    const key =
      file.sha256 && /^[a-f0-9]{64}$/i.test(file.sha256)
        ? JSON.stringify([file.sha256.toLowerCase(), file.size])
        : JSON.stringify([origin.source, origin.device, file.id]);
    const found = groups.get(key);
    if (found) found.push(row);
    else groups.set(key, [row]);
  }
  return [...groups.values()];
}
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
  channels,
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
  const [access, setAccess] = useState("");
  const [sort, setSort] = useState("found");
  const [ext, setExt] = useState("");
  const [limit, setLimit] = useState(60);
  const launch = useRef<(retry?: Cursor, scan?: boolean) => void>(() => {});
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
    const run = async (retry?: Cursor, scan?: boolean) => {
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
      const count = retry
        ? 1
        : scan
          ? batchSize
          : Math.min(batchSize, queue.length);
      setPending(queue.length);
      for (
        let i = 0;
        i < count &&
        (retry || queue.length > 0) &&
        files.size <= windowSize - 20;
        i++
      ) {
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
    launch.current = (cursor, scan) => void run(cursor, scan);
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
  const matches = mergeCopies(
    rows.filter(
      ({ origin, file }) =>
        (!access || scopes({ origin, file }, own).includes(access)) &&
        (!filter || origin.device === filter) &&
        (!ext || extension(file) === ext) &&
        [file.name, label(origin)].some((s) => s.toLowerCase().includes(term)),
    ),
  );
  if (sort !== "found")
    matches.sort(([{ file: a }], [{ file: b }]) =>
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
          onKeyDown={(e) => {
            if (
              e.key === "Enter" &&
              !e.nativeEvent.isComposing &&
              term &&
              pending &&
              rows.length <= windowSize - 20 &&
              !busy &&
              !running
            )
              launch.current(undefined, true);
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
        <select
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
        </select>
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
      {term && pending > 0 && (
        <Button
          size="sm"
          variant="outline"
          disabled={busy || running}
          onClick={() => launch.current(undefined, true)}
        >
          {t(
            rows.length > windowSize - 20
              ? "meshDrive.nextWindow"
              : "meshDrive.searchFurther",
          )}
        </Button>
      )}
      <div role="status" className="text-sm text-muted-foreground">
        {t("meshDrive.results", {
          shown: matches.length,
          total: mergeCopies(rows).length,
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
        {matches.slice(0, limit).map((copies) => {
          const { origin, file } = copies[0];
          // A single device may advertise many identical objects. Give each
          // independent host a chance before exhausting the transfer budget.
          const devices = new Set([origin.device]);
          const alternatives = copies
            .filter(({ origin: other }) => {
              if (devices.has(other.device)) return false;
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
              key={JSON.stringify([origin.device, file.id, file.revision])}
              className="flex flex-wrap items-center gap-2 py-2"
            >
              <div className="min-w-0 flex-auto basis-48">
                <p className="break-all text-sm font-medium" dir="auto">
                  {file.name}
                </p>
                {copies.map((r) => (
                  <div
                    key={JSON.stringify([r.origin.device, r.file.id])}
                    className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
                  >
                    <button
                      disabled={busy}
                      className="max-w-full truncate text-primary hover:underline"
                      onClick={() => leave(r.origin)}
                    >
                      {label(r.origin)}
                    </button>
                    {r.file.name !== file.name && <bdi>{r.file.name}</bdi>}
                    {scopes(r, own).map((tag) => (
                      <span key={tag}>{t("meshDrive." + tag)}</span>
                    ))}
                    {r.file.parent?.length === 64 &&
                      channels
                        .filter(
                          (c) =>
                            c.owner_account_id &&
                            c.channel_id === r.file.parent,
                        )
                        .map((c) => (
                          <details key={c.channel_id}>
                            <summary className="cursor-pointer text-primary">
                              {t("meshDrive.pin")} · {c.name}
                            </summary>
                            <p>{t("meshDrive.hostHint")}</p>
                            <Button
                              size="sm"
                              disabled={busy}
                              onClick={() => transfer("pin", r.file, r.origin)}
                            >
                              {t("meshDrive.pin")} · {c.name}
                            </Button>
                          </details>
                        ))}
                  </div>
                ))}
                <span className="text-xs text-muted-foreground">
                  {humanSize(file.size)}
                </span>
              </div>
              <Button
                variant="outline"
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
              <Button
                size="sm"
                disabled={busy}
                onClick={() => transfer("export", file, target)}
              >
                <Download />
                {t("meshDrive.export")}
              </Button>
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
