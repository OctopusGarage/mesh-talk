import { useEffect, useState, useRef, useMemo, useDeferredValue } from "react";
import { useTranslation } from "react-i18next";
import { Pin, Plus, FileUp, NotebookPen } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import type { AccountInfo } from "@/lib/types";
import { subscribeDocumentInvalidation } from "@/lib/syncInvalidation";
import {
  NOTE_BYTE_LIMIT,
  unfinished,
  heads,
  loadNotes,
  newId,
  type Scope,
  type Note,
  type Draft,
} from "./notebook";
import { Editor } from "./Editor";

export type Props = Scope & {
  accounts: AccountInfo[];
  lock: (value: boolean) => void;
  locked?: boolean;
};
type Selection = {
  id: string;
  draft: Draft;
  conflict: boolean;
  imported?: boolean;
  recovered?: boolean;
};
export default function NotesContents(props: Props) {
  const { t } = useTranslation();
  const { owner, account, device, lock } = props;
  const [rows, setRows] = useState<Note[]>([]);
  const [selection, select] = useState<Selection | undefined>(() => {
    const interrupted = unfinished(props);
    return interrupted
      ? {
          id: newId(),
          draft: { ...interrupted },
          conflict: false,
          recovered: true,
        }
      : undefined;
  });
  const [query, search] = useState("");
  const [trash, toggle] = useState(false);
  const [status, setStatus] = useState("loading");
  const [retry, refresh] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const importGeneration = useRef({ currentRequest: 0 });
  const dismiss = useRef<(() => void) | null>(null);
  const cache = useRef<Note[]>([]);
  useEffect(() => {
    const imports = importGeneration.current;
    const controller = new AbortController();
    const { signal } = controller;
    let running = false,
      again = false;
    async function reload() {
      if (running) {
        again = true;
        return;
      }
      running = true;
      do {
        again = false;
        try {
          const data = await loadNotes(
            { owner, account, device },
            signal,
            cache.current,
          );
          if (signal.aborted) return;
          cache.current = data;
          setRows(data);
          setStatus("");
        } catch {
          if (!signal.aborted) setStatus("failed");
        }
      } while (again && !signal.aborted);
      running = false;
    }
    const stop = subscribeDocumentInvalidation(owner, () => void reload());
    void reload();
    return () => {
      imports.currentRequest++;
      controller.abort();
      stop();
    };
  }, [owner, account, device, selection, retry]);
  const versions = useMemo(() => heads(rows), [rows]);
  const needle = useDeferredValue(query.trim().toLowerCase());
  const list = useMemo(
    () =>
      versions.filter(
        (n) =>
          (n.state === (trash ? "trash" : "active") ||
            (n.state === "deleted" &&
              trash &&
              versions.some((v) => v.id === n.id && v !== n))) &&
          (!needle ||
            n.title.toLowerCase().includes(needle) ||
            n.body.toLowerCase().includes(needle)),
      ),
    [versions, trash, needle],
  );
  function create(title = "", body = "", imported = false) {
    select({
      id: newId(),
      draft: { title, body, pinned: false, state: "active" },
      conflict: false,
      imported,
    });
  }
  return (
    <DialogContent
      frame="workspace"
      onEscapeKeyDown={(event) => {
        if (dismiss.current) {
          event.preventDefault();
          dismiss.current();
        }
      }}
      closeDisabled={props.locked}
      className="flex flex-col gap-3 overflow-y-auto [&>*]:shrink-0"
    >
      <DialogTitle className="flex items-center gap-2">
        <NotebookPen className="size-5" />
        {t("notes.title")}
      </DialogTitle>
      <DialogDescription className={selection ? "sr-only" : undefined}>
        {t("notes.hint")}
      </DialogDescription>
      {selection ? (
        <Editor
          {...props}
          {...selection}
          dismiss={dismiss}
          retry={() => refresh((n) => n + 1)}
          initial={rows}
          readFailed={status === "failed"}
          fromTrash={trash}
          back={() => {
            lock(false);
            select(undefined);
            setStatus("loading");
          }}
        />
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <Input
              autoFocus
              type="search"
              className="min-w-32 flex-1"
              placeholder={t("notes.search")}
              aria-label={t("notes.search")}
              value={query}
              onChange={(e) => search(e.target.value)}
            />
            <Button
              variant="outline"
              onClick={() => {
                toggle(!trash);
                search("");
              }}
            >
              {t(trash ? "notes.back" : "notes.trash")}
            </Button>
            {!trash && (
              <>
                <input
                  hidden
                  ref={input}
                  type="file"
                  accept=".md,.markdown"
                  onChange={async (e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    if (!file) return;
                    const request = ++importGeneration.current.currentRequest;
                    try {
                      if (
                        file.size > NOTE_BYTE_LIMIT ||
                        !/\.(md|markdown)$/i.test(file.name)
                      )
                        throw Error();
                      const bytes = await file.arrayBuffer();
                      if (request !== importGeneration.current.currentRequest)
                        return;
                      create(
                        file.name
                          .replace(/\.(md|markdown)$/i, "")
                          .slice(0, 200),
                        new TextDecoder("utf-8", { fatal: true }).decode(bytes),
                        true,
                      );
                    } catch {
                      if (request === importGeneration.current.currentRequest)
                        setStatus("importError");
                    }
                  }}
                />
                <Button
                  variant="outline"
                  onClick={() => input.current?.click()}
                >
                  <FileUp />
                  {t("notes.import")}
                </Button>
                <Button onClick={() => create()}>
                  <Plus />
                  {t("notes.new")}
                </Button>
              </>
            )}
          </div>
          <div className="min-h-28 flex-1 overflow-auto">
            {status ? (
              <div role="status" className="p-5 text-center">
                {t("notes." + status)}
                {status !== "loading" && (
                  <Button onClick={() => refresh(retry + 1)}>
                    {t("notes.retry")}
                  </Button>
                )}
              </div>
            ) : !list.length ? (
              <p className="py-16 text-center text-muted-foreground">
                {t(
                  query
                    ? "notes.noResults"
                    : trash
                      ? "notes.emptyTrash"
                      : "notes.empty",
                )}
              </p>
            ) : (
              list.map((note) => {
                const conflict =
                  versions.filter((n) => n.id === note.id).length > 1;
                return (
                  <button
                    key={note.id + note.meta.writer_device}
                    className="flex w-full flex-col gap-1 border-b p-3 text-start hover:bg-accent"
                    onClick={() =>
                      select({ id: note.id, draft: note, conflict })
                    }
                  >
                    <span className="flex w-full items-center gap-2">
                      {note.pinned && <Pin className="size-4" />}
                      <strong className="flex-1 truncate">
                        {note.state === "deleted"
                          ? t("notes.deleted")
                          : note.title || t("notes.untitled")}
                      </strong>
                      <small>{new Date(note.updated).toLocaleString()}</small>
                    </span>
                    <span className="w-full truncate text-sm text-muted-foreground">
                      {note.body
                        .slice(0, 180)
                        .replace(/^#{1,6} +/gm, "")
                        .replace(/\s+/g, " ")}
                    </span>
                    {conflict && (
                      <span className="text-sm text-destructive">
                        {t("notes.conflict")} ·{" "}
                        {note.meta.writer_device.slice(0, 8)}
                      </span>
                    )}
                  </button>
                );
              })
            )}
          </div>
        </>
      )}
    </DialogContent>
  );
}
