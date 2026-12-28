import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FileDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { humanSize } from "@/lib/format";
import {
  NOTE_RECORD_LIMIT,
  notebookUsage,
  notesStillCurrent,
  type Note,
  type Scope,
} from "./notebook";
import { downloadArchive, exportableNotes } from "./noteExport";

export function NotebookStorage({
  scope,
  rows,
  versions,
  showExport,
}: {
  scope: Scope;
  rows: Note[];
  versions: Note[];
  showExport: boolean;
}) {
  const { t } = useTranslation();
  const usage = notebookUsage(rows);
  const eligible = useMemo(() => exportableNotes(versions), [versions]);
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg bg-muted/50 px-3 py-2">
      <div className="min-w-40 flex-1 space-y-1.5">
        <div className="flex flex-wrap justify-between gap-x-2 text-xs tabular-nums">
          <span>
            {t("notes.records", { used: usage.used, limit: NOTE_RECORD_LIMIT })}
          </span>
          <span className="text-muted-foreground">
            {humanSize(usage.bytes)}
          </span>
        </div>
        <div
          className="h-1 overflow-hidden rounded-full bg-border"
          aria-hidden="true"
        >
          <div
            className={
              usage.near ? "h-full bg-destructive" : "h-full bg-primary"
            }
            style={{
              width:
                Math.min(100, (100 * usage.used) / NOTE_RECORD_LIMIT) + "%",
            }}
          />
        </div>
        {usage.near && (
          <p className="text-xs font-medium text-destructive">
            {t(usage.full ? "notes.full" : "notes.near")}
          </p>
        )}
        <p className="text-xs text-muted-foreground">{t("notes.recordHint")}</p>
      </div>
      {showExport && eligible.length > 0 && (
        <ExportNotes scope={scope} rows={rows} eligible={eligible} />
      )}
    </div>
  );
}

function ExportNotes({
  scope,
  rows,
  eligible,
}: {
  scope: Scope;
  rows: Note[];
  eligible: Note[];
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const active = useRef<AbortController | null>(null);
  useLayoutEffect(
    () => () => active.current?.abort(),
    [scope.owner, scope.account, scope.device, rows],
  );
  function toggle(next: boolean) {
    active.current?.abort();
    active.current = null;
    setBusy(false);
    setFailed(false);
    setOpen(next);
  }
  async function save() {
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    try {
      const current = await notesStillCurrent(scope, rows, controller.signal);
      if (!controller.signal.aborted && current) {
        downloadArchive(eligible);
        toggle(false);
        return;
      }
    } catch {
      // Leave the original records and all drafts intact on verification failure.
    }
    if (active.current === controller) {
      active.current = null;
      setBusy(false);
      setFailed(true);
    }
  }
  return (
    <Dialog open={open} onOpenChange={toggle}>
      <DialogTrigger asChild>
        <Button variant="outline" size="sm">
          <FileDown />
          {t("notes.exportNotes")}
        </Button>
      </DialogTrigger>
      <DialogContent>
        <DialogTitle>{t("notes.exportNotes")}</DialogTitle>
        <DialogDescription>
          {t("notes.exportHint", { total: eligible.length })}
        </DialogDescription>
        {failed && (
          <p role="alert" className="text-sm text-destructive">
            {t("notes.exportFailed")}
          </p>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" onClick={() => toggle(false)}>
            {t("common.cancel")}
          </Button>
          <Button disabled={busy || failed} onClick={() => void save()}>
            {t(busy ? "notes.working" : "notes.downloadZip")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
