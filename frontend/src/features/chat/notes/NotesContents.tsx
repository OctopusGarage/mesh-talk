import {
  useLayoutEffect,
  useEffect,
  useState,
  useRef,
  useMemo,
  useDeferredValue,
} from "react";
import { useTranslation } from "react-i18next";
import { LockKeyhole, Pin, Plus, FileUp, NotebookPen } from "lucide-react";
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
  NOTE_RECORD_LIMIT,
  unfinished,
  resumeDraft,
  protectedDrafts,
  heads,
  loadNotes,
  newId,
  type Scope,
  type Note,
  type Draft,
} from "./notebook";
import { accountDocuments, documentVersion } from "@/lib/api/accountDocuments";
import { errorKind } from "@/lib/error";
import { isMacOverlay } from "@/lib/platform";
import { NotebookStorage } from "./NotebookStorage";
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
  sourceId?: string;
  recoveryKey?: string;
  revealed?: Note[];
};
export default function NotesContents(props: Props) {
  const { t } = useTranslation();
  const { owner, account, device, lock } = props;
  const [rows, setRows] = useState<Note[]>([]);
  const [selection, select] = useState<Selection>();
  const initialRecovery = useRef(true);
  const awaitingRecovery = !selection && !!unfinished(props);
  const origin = useRef("");
  const listRoot = useRef<HTMLDivElement>(null);
  const [challenge, setChallenge] = useState<Selection>();
  const recover = (key: string, draft: Draft, sourceId: string) =>
    setChallenge({
      id: newId(),
      draft,
      recovered: true,
      recoveryKey: key,
      sourceId,
      conflict: false,
    });
  const [query, search] = useState("");
  const [trash, toggle] = useState(false);
  const [status, setStatus] = useState("loading");
  const [retry, refresh] = useState(0);
  const searchField = useRef<HTMLInputElement>(null);
  const input = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (!challenge && !selection && status !== "loading" && origin.current) {
      const row = Array.from(
        listRoot.current?.querySelectorAll<HTMLButtonElement>(
          "[data-note-row]",
        ) ?? [],
      ).find((el) => el.dataset.noteRow === origin.current);
      (row ?? searchField.current)?.focus();
      origin.current = "";
    }
  }, [challenge, selection, status]);
  const importGeneration = useRef({ currentRequest: 0 });
  const staleChallenge = useRef(false);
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
          if (initialRecovery.current) {
            initialRecovery.current = false;
            const pending = resumeDraft({ owner, account, device }, data);
            if (pending)
              select({
                id: newId(),
                draft: { ...pending.draft },
                sourceId: pending.sourceId,
                conflict: false,
                recovered: true,
              });
          }
          cache.current = data;
          setRows(data);
          setStatus("");
        } catch {
          if (!signal.aborted) {
            cache.current = [];
            setRows([]);
            setStatus("failed");
          }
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
  const full = rows.length >= NOTE_RECORD_LIMIT;
  const versions = useMemo(() => heads(rows), [rows]);
  const protectedIds = useMemo(
    () => new Set(versions.filter((v) => v.protected).map((v) => v.id)),
    [versions],
  );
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
            (!protectedIds.has(n.id) &&
              (n.title.toLowerCase().includes(needle) ||
                n.body.toLowerCase().includes(needle)))),
      ),
    [versions, trash, needle, protectedIds],
  );
  function create(title = "", body = "", imported = false) {
    select({
      id: newId(),
      draft: { title, body, pinned: false, state: "active" },
      conflict: false,
      imported,
    });
  }
  function cancelChallenge() {
    if (staleChallenge.current) {
      refresh((n) => n + 1);
      setStatus("loading");
    }
    staleChallenge.current = false;
    setChallenge(undefined);
  }
  return (
    <DialogContent
      frame="workspace"
      onEscapeKeyDown={(event) => {
        if (challenge) {
          event.preventDefault();
          cancelChallenge();
          return;
        }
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
      {challenge ? (
        <VerifyNote
          {...props}
          trash={trash}
          selection={challenge}
          rows={rows}
          staleChallenge={staleChallenge}
          cancel={cancelChallenge}
          reveal={(value) => {
            select(value);
            setChallenge(undefined);
          }}
        />
      ) : selection ? (
        <Editor
          {...props}
          {...selection}
          dismiss={dismiss}
          retry={() => refresh((n) => n + 1)}
          initial={rows.map(
            (row) =>
              selection.revealed?.find((r) => r.meta === row.meta) ?? row,
          )}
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
              ref={searchField}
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
                  disabled={awaitingRecovery || full || status === "loading"}
                  onClick={() => input.current?.click()}
                >
                  <FileUp />
                  {t("notes.import")}
                </Button>
                <Button
                  disabled={awaitingRecovery || full || status === "loading"}
                  onClick={() => create()}
                >
                  <Plus />
                  {t("notes.new")}
                </Button>
              </>
            )}
          </div>
          {!status && (
            <NotebookStorage
              scope={{ owner, account, device }}
              rows={rows}
              versions={versions}
              showExport={!trash && !query.trim() && !awaitingRecovery}
            />
          )}
          {needle &&
            (protectedIds.size > 0 || protectedDrafts(props).length > 0) && (
              <p className="text-xs text-muted-foreground">
                {t("notes.searchPrivacy")}
              </p>
            )}
          <div ref={listRoot} className="min-h-28 flex-1 overflow-auto">
            {!trash &&
              !needle &&
              protectedDrafts(props).map(
                ([key, { draft, updated, sourceId }]) => (
                  <Button
                    key={key}
                    variant="outline"
                    className="h-auto w-full flex-wrap justify-start whitespace-normal text-start"
                    disabled={awaitingRecovery}
                    data-note-row={key}
                    onClick={() => {
                      origin.current = key;
                      recover(key, draft, sourceId);
                    }}
                  >
                    <LockKeyhole />
                    {t("notes.protected")} · {t("notes.unsaved")} ·{" "}
                    {new Date(updated).toLocaleString()} · {key.slice(0, 8)}
                  </Button>
                ),
              )}
            {status ? (
              <div role="status" className="p-5 text-center">
                {t("notes." + status)}
                {status !== "loading" && (
                  <Button onClick={() => refresh(retry + 1)}>
                    {t("notes.retry")}
                  </Button>
                )}
              </div>
            ) : !list.length &&
              (trash || needle || !protectedDrafts(props).length) ? (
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
                const locked = protectedIds.has(note.id);
                const conflict =
                  versions.filter((n) => n.id === note.id).length > 1;
                return (
                  <button
                    key={note.id + note.meta.writer_device}
                    className="flex w-full flex-col gap-1 border-b p-3 text-start hover:bg-accent"
                    data-note-row={note.id + note.meta.writer_device}
                    onClick={() => {
                      if (locked)
                        origin.current = note.id + note.meta.writer_device;
                      (locked ? setChallenge : select)({
                        id: note.id,
                        draft: note,
                        conflict,
                      });
                    }}
                  >
                    <span className="flex w-full items-center gap-2">
                      {locked && <LockKeyhole className="size-4" />}
                      {note.pinned && <Pin className="size-4" />}
                      <strong
                        className={
                          locked
                            ? "min-w-0 flex-1 break-words"
                            : "flex-1 truncate"
                        }
                      >
                        {locked
                          ? t("notes.protected")
                          : note.state === "deleted"
                            ? t("notes.deleted")
                            : note.title || t("notes.untitled")}
                      </strong>
                      <small>{new Date(note.updated).toLocaleString()}</small>
                    </span>
                    <span
                      className={
                        locked
                          ? "w-full break-words text-sm text-muted-foreground"
                          : "w-full truncate text-sm text-muted-foreground"
                      }
                    >
                      {locked
                        ? t("protectedMessage.verify")
                        : note.body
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

// Unlocked revisions live in this editor selection only. The list and search
// cache retain the host's redacted index even after a successful prompt.
function VerifyNote({
  trash,
  owner,
  device,
  account,
  selection,
  rows,
  staleChallenge,
  cancel,
  reveal,
}: Props & {
  trash: boolean;
  selection: Selection;
  rows: Note[];
  staleChallenge: React.MutableRefObject<boolean>;
  cancel: () => void;
  reveal: (s: Selection) => void;
}) {
  const { t } = useTranslation();
  const [pending, working] = useState(false);
  const [error, failed] = useState("");
  const [stale, changed] = useState(false);
  const currentDraft = () =>
    !selection.recoveryKey ||
    unfinished({ owner, account, device }, selection.recoveryKey) ===
      selection.draft;
  function expired() {
    staleChallenge.current = true;
    changed(true);
    working(false);
  }
  const password = useRef<HTMLInputElement>(null);
  const currentRows = useRef(rows);
  useLayoutEffect(() => {
    currentRows.current = rows;
  }, [rows]);
  const active = useRef(false);
  useLayoutEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const native = isMacOverlay();
  const returnButton = useRef<HTMLButtonElement>(null);
  const submit = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (stale) returnButton.current?.focus();
    else if (error && !pending)
      (native ? submit.current : password.current)?.focus();
  }, [error, pending, native, stale]);
  async function verify() {
    if (pending || stale) return;
    const secret = password.current?.value;
    if (password.current) password.current.value = "";
    working(true);
    failed("");
    try {
      const candidates = selection.recovered
        ? []
        : heads(rows.filter((n) => n.id === selection.id));
      const protectedRows = candidates.filter((n) => n.protected);
      if (
        !currentDraft() ||
        (!selection.recovered && !candidates.includes(selection.draft as Note))
      )
        return expired();
      const values = await accountDocuments.revealNote(
        owner,
        account,
        selection.recoveryKey ?? selection.id,
        protectedRows.map((n) => documentVersion(n.meta)),
        selection.recovered
          ? []
          : rows
              .filter((n) => n.id === selection.id)
              .map((n) => documentVersion(n.meta)),
        secret,
      );
      if (!active.current) return;
      const latest = selection.recovered
        ? []
        : heads(currentRows.current.filter((n) => n.id === selection.id));
      if (
        !currentDraft() ||
        values.length !== protectedRows.length ||
        latest.length !== candidates.length ||
        latest.some((n) => !candidates.includes(n))
      )
        return expired();
      const revealed = protectedRows.map((n, i) => ({
        ...n,
        title: values[i].title,
        body: values[i].body,
      }));
      const draft =
        revealed.find((n) => n.meta === (selection.draft as Note).meta) ??
        selection.draft;
      reveal({
        ...selection,
        draft: selection.recovered ? { ...draft } : draft,
        revealed,
        conflict: latest.length > 1,
      });
    } catch (reason) {
      if (active.current) {
        const kind = errorKind(reason);
        if (kind === "invalid-input") return expired();
        failed(
          kind === "auth" ||
            kind === "authentication" ||
            kind === "authentication-canceled" ||
            kind === "authentication-required"
            ? "notes.verifyFailed"
            : "notes.verifyUnavailable",
        );
        working(false);
      }
    }
  }
  return (
    <form
      className="m-auto flex w-full max-w-sm flex-col gap-4 p-3"
      onSubmit={(e) => {
        e.preventDefault();
        void verify();
      }}
    >
      <LockKeyhole className="size-7 text-muted-foreground" />
      <h3 className="font-semibold">{t("notes.protected")}</h3>
      <p className="text-sm text-muted-foreground">{t("notes.verifyHint")}</p>
      <span role="status" className="sr-only">
        {pending ? t("protectedMessage.opening") : ""}
      </span>
      {!native && !stale && (
        <Input
          autoFocus
          required
          type="password"
          autoComplete="current-password"
          ref={password}
          readOnly={pending}
          aria-label={t("login.password")}
          placeholder={t("login.password")}
        />
      )}
      {(error || stale) && (
        <p role="alert" className="text-sm text-destructive">
          {t(stale ? "notes.stale" : error)}
        </p>
      )}
      <div className="flex flex-wrap justify-end gap-2">
        <Button
          ref={returnButton}
          type="button"
          variant="outline"
          onClick={cancel}
        >
          {t(stale ? (trash ? "notes.trash" : "notes.back") : "common.cancel")}
        </Button>
        {!stale && (
          <Button
            ref={submit}
            type="submit"
            autoFocus={native}
            disabled={pending}
          >
            {t(
              pending ? "protectedMessage.opening" : "protectedMessage.verify",
            )}
          </Button>
        )}
      </div>
    </form>
  );
}
