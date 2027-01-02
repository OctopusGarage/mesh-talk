import { AppSelect } from "@/components/ui/app-select";
import { useLayoutEffect, useEffect, useState, useRef, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { LockKeyhole, LockKeyholeOpen } from "lucide-react";
import MarkdownIt from "markdown-it";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { sameDocumentVersion } from "@/lib/api/accountDocuments";
import { chat } from "@/lib/api/chat";
import {
  NOTE_BYTE_LIMIT,
  NOTE_RECORD_LIMIT,
  needsNewRecord,
  remainingBytes,
  oversizedImport,
  stageDraft,
  unfinished,
  retireDraft,
  heads,
  newId,
  persist,
  type Draft,
  type Note,
} from "./notebook";
import { downloadNote } from "./noteExport";
import type { Props } from "./NotesContents";

const markdown = new MarkdownIt({ html: false, breaks: true }).disable([
  "image",
  "link",
  "autolink",
]);
// Only transform task markers in parsed list items. Literal code remains intact.
markdown.core.ruler.after("inline", "note_tasks", ({ tokens }) => {
  tokens.forEach((token, i) => {
    if (token.type !== "inline" || tokens[i - 2]?.type !== "list_item_open")
      return;
    const first = token.children?.[0];
    if (first?.type === "text")
      first.content = first.content.replace(/^\[([ xX])\] /, (_, mark) =>
        mark === " " ? "☐ " : "☑ ",
      );
  });
});
export function Editor(
  props: Props & {
    id: string;
    initial: Note[];
    readFailed?: boolean;
    retry?: () => void;
    dismiss?: React.MutableRefObject<(() => void) | null>;
    draft: Draft;
    conflict: boolean;
    imported?: boolean;
    recovered?: boolean;
    sourceId?: string;
    recoveryKey?: string;
    fromTrash?: boolean;
    back: () => void;
  },
) {
  const { t } = useTranslation();
  const { owner, device, account, id, conflict, lock, back } = props;
  // Reads may lag our own commit. Only an acknowledged write advances this baseline.
  const [initial] = useState(props.initial);
  const [rows, acknowledge] = useState(initial);
  const incoming =
    props.readFailed ||
    props.initial.some((n) => {
      if (n.id !== id) return false;
      const known = rows.find(
        (r) => r.id === id && r.meta.writer_device === n.meta.writer_device,
      );
      return (
        !known ||
        (n.meta.revision >= known.meta.revision &&
          !sameDocumentVersion(known.meta, n.meta))
      );
    });
  const [draft, setDraft] = useState(props.draft);
  const [saved, mark] = useState<Draft | null>(
    props.imported || props.recovered ? null : props.draft,
  );
  const [busy, working] = useState(false);
  const [error, fail] = useState(() =>
    props.imported && oversizedImport(props.draft) ? "large" : "",
  );
  const [preview, view] = useState(false);
  const [target, choose] = useState("");
  const [shared, sent] = useState(false);
  const [confirm, ask] = useState(false);
  const [sharing, share] = useState(false);

  const [exists, setExists] = useState(initial.some((n) => n.id === id));
  const [leaving, setLeaving] = useState(false);
  const dirty = saved !== draft;
  const full = props.initial.length >= NOTE_RECORD_LIMIT;
  const blocked = full && needsNewRecord(rows, device, id);
  const left = useMemo(
    () => remainingBytes(rows, device, id, draft),
    [rows, device, id, draft],
  );
  const nearLimit = left <= NOTE_BYTE_LIMIT * 0.1;
  const [enabling, setEnabling] = useState(false);
  // Opening the saved revision must not displace a parked recovery draft.
  const [editKey] = useState(() =>
    unfinished({ owner, account, device }, id) ? newId() : id,
  );
  const sourceId = !exists && props.sourceId ? props.sourceId : id;
  const slot = draft.protected
    ? !exists && props.recoveryKey
      ? props.recoveryKey
      : editKey
    : "";
  const inactive = draft.state !== "active";
  const alternatives = useMemo(
    () => heads(initial.filter((row) => row.id === id)),
    [initial, id],
  );
  const [discarding, discard] = useState(false);
  const backButton = useRef<HTMLButtonElement>(null);
  const shareButton = useRef<HTMLButtonElement>(null);
  function closeShare() {
    choose("");
    share(false);
    fail("");
  }
  const discardButton = useRef<HTMLButtonElement>(null);
  const deleteButton = useRef<HTMLButtonElement>(null);
  const returnTo = useRef<"delete" | "discard" | null>(null);
  const cancelButton = useRef<HTMLButtonElement>(null);
  function cancelConfirmation() {
    returnTo.current = confirm ? "delete" : "discard";
    ask(false);
    discard(false);
  }
  useLayoutEffect(() => {
    const handler = props.dismiss;
    if (!handler) return;
    handler.current = busy
      ? null
      : sharing
        ? closeShare
        : confirm || discarding
          ? cancelConfirmation
          : null;
    return () => {
      handler.current = null;
    };
  });
  const wasSharing = useRef(false);
  useLayoutEffect(() => {
    if (discarding || confirm) cancelButton.current?.focus();
    else if (returnTo.current) {
      const target =
        returnTo.current === "delete" ? deleteButton : discardButton;
      (target.current?.disabled ? backButton : target).current?.focus();
      returnTo.current = null;
    }
  }, [discarding, confirm]);
  useLayoutEffect(() => {
    if (sharing) wasSharing.current = true;
    else if (!busy && wasSharing.current) {
      wasSharing.current = false;
      (shareButton.current?.disabled
        ? backButton
        : shareButton
      ).current?.focus();
    }
  }, [busy, sharing]);
  useLayoutEffect(() => {
    if (dirty) {
      const scope = { owner, account, device };
      stageDraft(scope, draft, slot, sourceId);
      if (props.recoveryKey && slot !== props.recoveryKey)
        retireDraft(scope, draft, props.recoveryKey);
    }
    lock(dirty || busy);
  }, [
    owner,
    account,
    device,
    draft,
    dirty,
    busy,
    lock,
    slot,
    sourceId,
    props.recoveryKey,
  ]);
  const html = useMemo(
    () => (preview ? markdown.render(draft.body) : ""),
    [preview, draft.body],
  );
  const snapshot = [draft.title, draft.body].filter(Boolean).join("\n\n");
  const contacts = props.accounts.filter((a) => a.account_id !== account);

  const recipient = contacts.find((a) => a.account_id === target);
  const validRecipient = !!recipient;
  useLayoutEffect(() => {
    if (target && !validRecipient) {
      choose("");
      fail("");
    }
  }, [target, validRecipient]);
  const deleting = useRef(false);
  useLayoutEffect(() => {
    if (!busy && deleting.current) {
      deleting.current = false;
      if (error)
        (deleteButton.current?.disabled
          ? backButton
          : deleteButton
        ).current?.focus();
    }
  }, [busy, error]);
  const sendButton = useRef<HTMLButtonElement>(null);
  const cancelShareButton = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (
      !busy &&
      sharing &&
      error === "shareError" &&
      document.activeElement === document.body
    ) {
      const retry = sendButton.current;
      (retry && !retry.disabled ? retry : cancelShareButton.current)?.focus();
    }
  }, [busy, sharing, error]);
  const saveButton = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (
      enabling &&
      !busy &&
      (error === "protectionFailed" || error === "saveError")
    )
      saveButton.current?.focus();
  }, [enabling, busy, error]);
  const bodyField = useRef<HTMLTextAreaElement>(null);
  const manualSave = useRef(false);
  useLayoutEffect(() => {
    if (!busy && manualSave.current) {
      if (error === "large" && preview) {
        view(false);
        return;
      }
      manualSave.current = false;
      if (error === "large") bodyField.current?.focus();
      else if (error && document.activeElement === document.body)
        saveButton.current?.focus();
    }
  }, [busy, error, preview]);
  const selectedVersion = conflict
    ? alternatives.find((n) => n === draft)
    : undefined;
  function edit(change: Partial<Draft>) {
    discard(false);
    choose("");
    setDraft({ ...draft, ...change });
    fail("");
    sent(false);
    ask(false);
    share(false);
  }
  async function save(value: Draft, leave = false, copy = false) {
    const preserveProtection =
      (conflict && alternatives.some((n) => n.protected)) ||
      ((copy || (props.recovered && !exists)) &&
        heads(props.initial.filter((n) => n.id === sourceId)).some(
          (n) => n.protected,
        ));
    if (preserveProtection && !value.protected)
      value = { ...value, protected: true };
    const protecting =
      !copy && !conflict && !!value.protected && !draft.protected;
    if (protecting || enabling) leave = true;
    if (protecting) {
      setEnabling(true);
      // A session interruption may precede the write acknowledgement. Never
      // resume the draft through the ordinary editor while protection is pending.
      const scope = { owner, account, device };
      stageDraft(scope, value, editKey, sourceId);
      retireDraft(scope, draft, slot);
      setDraft(value);
    }
    ask(false);
    discard(false);
    working(true);
    setLeaving(leave);
    fail("");
    try {
      acknowledge(
        await persist(
          { owner, device, account },
          rows,
          copy ? newId() : id,
          value,
        ),
      );
      retireDraft(
        { owner, account, device },
        protecting ? value : draft,
        protecting ? editKey : slot,
      );
      setEnabling(false);
      setExists(true);
      mark(value);
      if (leave) back();
    } catch (e) {
      if (!(e instanceof RangeError)) props.retry?.();
      fail(
        e instanceof RangeError
          ? "large"
          : value.protected !== draft.protected
            ? "protectionFailed"
            : value.state === "trash" && draft.state === "active"
              ? "moveError"
              : inactive || conflict
                ? "changeError"
                : "saveError",
      );
    } finally {
      working(false);
      setLeaving(false);
    }
  }
  useEffect(() => {
    if (
      !dirty ||
      blocked ||
      left < 0 ||
      incoming ||
      busy ||
      error ||
      conflict ||
      discarding ||
      (props.recovered && !exists)
    )
      return;
    const handle = setTimeout(() => void save(draft), 700);
    return () => clearTimeout(handle);
    // Only the current edit schedules a write. An in-flight write owns its own revision.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    dirty,
    blocked,
    left,
    enabling,
    incoming,
    busy,
    error,
    conflict,
    discarding,
    props.recovered,
    exists,
    draft,
    owner,
    device,
    account,
    id,
  ]);
  async function send() {
    if (busy || dirty || incoming || !sharing || !validRecipient) return;
    working(true);
    fail("");
    try {
      await chat.enqueueText(owner, target, snapshot, null);
      sent(true);
      closeShare();
    } catch {
      fail("shareError");
    } finally {
      working(false);
    }
  }
  return (
    <>
      <div className="flex flex-wrap items-center gap-1">
        <Button
          size="sm"
          variant="ghost"
          disabled={dirty || busy || sharing}
          ref={backButton}
          onClick={back}
        >
          ← {t(props.fromTrash ? "notes.trash" : "notes.back")}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={sharing}
          onClick={() => view(!preview)}
        >
          {t(preview ? "notes.edit" : "notes.preview")}
        </Button>
        {!inactive && !conflict && (
          <Button
            size="sm"
            variant="ghost"
            disabled={sharing || leaving}
            aria-pressed={draft.pinned}
            onClick={() => edit({ pinned: !draft.pinned })}
          >
            {t(draft.pinned ? "notes.unpin" : "notes.pin")}
          </Button>
        )}
        {!inactive &&
          !conflict &&
          !enabling &&
          !(props.recovered && !exists && draft.protected) && (
            <Button
              size="sm"
              variant="outline"
              disabled={busy || blocked || sharing || incoming || discarding}
              onClick={() =>
                void save({ ...draft, protected: !draft.protected }, true)
              }
            >
              {draft.protected ? <LockKeyholeOpen /> : <LockKeyhole />}
              {t(draft.protected ? "notes.unprotect" : "notes.protect")}
            </Button>
          )}
        <Button size="sm" variant="ghost" onClick={() => downloadNote(draft)}>
          {t("notes.export")}
        </Button>
        {!inactive && (
          <Button
            size="sm"
            variant="ghost"
            disabled={
              busy ||
              dirty ||
              confirm ||
              (!sharing && incoming) ||
              !snapshot.trim()
            }
            ref={shareButton}
            aria-expanded={sharing}
            onClick={() => {
              if (sharing) closeShare();
              else {
                choose("");
                sent(false);
                share(true);
              }
            }}
          >
            {t("notes.share")}
          </Button>
        )}
        <span role="status" className="ms-auto text-xs text-muted-foreground">
          {busy
            ? t("notes.working")
            : dirty
              ? t("notes.unsaved")
              : incoming || error
                ? ""
                : shared
                  ? t("notes.shared")
                  : exists
                    ? t("notes.saved")
                    : ""}
        </span>
      </div>
      {(confirm || discarding) && (
        <div className="flex flex-wrap items-center gap-2 rounded-md bg-muted p-3 text-sm">
          <span role="alert">
            {t(confirm ? "notes.delete" : "notes.discardPrompt")}
          </span>
          <Button ref={cancelButton} onClick={cancelConfirmation}>
            {t("common.cancel")}
          </Button>
          <Button
            disabled={busy || (confirm && (incoming || blocked))}
            variant="destructive"
            onClick={() => {
              if (confirm) {
                deleting.current = true;
                void save({ ...draft, state: "deleted" }, true);
              } else {
                retireDraft({ owner, account, device }, draft, slot);
                back();
              }
            }}
          >
            {t(confirm ? "notes.confirm" : "notes.discard")}
          </Button>
        </div>
      )}
      {incoming && (
        <p role="alert" className="text-sm">
          {t(props.readFailed ? "notes.failed" : "notes.incoming")}
          {props.readFailed && (
            <Button variant="outline" onClick={props.retry}>
              {t("notes.retry")}
            </Button>
          )}
        </p>
      )}
      {props.recovered && !exists && (
        <p role="status" className="text-sm">
          {t("notes.recovered")}{" "}
          {draft.protected &&
            heads(props.initial.filter((n) => n.id === sourceId)).some(
              (n) => !n.protected,
            ) &&
            t("notes.originalUnprotected")}
        </p>
      )}
      {conflict && (
        <div className="grid gap-2 text-sm">
          <p>{t("notes.resolve")}</p>
          {selectedVersion && (
            <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
              {new Date(selectedVersion.updated).toLocaleString()} ·{" "}
              {selectedVersion.meta.writer_device} · {selectedVersion.title}
            </p>
          )}
          <AppSelect
            className="w-full min-w-0 rounded border bg-background p-2"
            aria-label={t("notes.conflict")}
            disabled={busy || sharing}
            value={alternatives.indexOf(draft as Note)}
            onChange={(event) => {
              const selected = alternatives[Number(event.target.value)];
              setDraft(selected);
              mark(selected);
              ask(false);
              fail("");
              sent(false);
              choose("");
            }}
          >
            {alternatives.map((v, i) => (
              <option key={v.meta.writer_device} value={i}>
                {v.state === "deleted"
                  ? t("notes.deleted")
                  : v.state === "trash"
                    ? t("notes.trash")
                    : t("notes.title")}{" "}
                · {new Date(v.updated).toLocaleString()} ·{" "}
                {v.meta.writer_device.slice(0, 8)} · {v.title}
              </option>
            ))}
          </AppSelect>
        </div>
      )}
      {sharing && (
        <div className="flex flex-wrap items-center gap-2 rounded-md bg-muted p-3 text-sm">
          {contacts.length === 0 ? (
            <p role="status">{t("notes.noContacts")}</p>
          ) : (
            <>
              <p>{t("notes.disclosure")}</p>
              <AppSelect
                autoFocus
                disabled={busy}
                aria-label={t("notes.recipient")}
                className="min-w-32 max-w-full flex-1 rounded border bg-background p-2"
                value={target}
                onChange={(e) => {
                  choose(e.target.value);
                  fail("");
                }}
              >
                <option value="">{t("notes.recipient")}</option>
                {contacts.map((a) => (
                  <option key={a.account_id} value={a.account_id}>
                    {a.names.join(", ")} · {a.account_id}
                  </option>
                ))}
              </AppSelect>
            </>
          )}
          <Button
            ref={cancelShareButton}
            autoFocus={!contacts.length}
            variant="outline"
            disabled={busy}
            onClick={closeShare}
          >
            {t("common.cancel")}
          </Button>
          {contacts.length > 0 && (
            <Button
              ref={sendButton}
              disabled={incoming || busy || !validRecipient}
              onClick={() => void send()}
            >
              {t("notes.send")}
            </Button>
          )}
          {recipient && (
            <p
              className="w-full min-w-0 text-xs [overflow-wrap:anywhere]"
              role="status"
            >
              <bdi>{recipient.names.join(", ")}</bdi> ·{" "}
              <bdi>{recipient.account_id}</bdi>
            </p>
          )}
        </div>
      )}
      <Input
        autoFocus
        maxLength={200}
        className="font-semibold"
        readOnly={inactive || conflict || leaving || sharing}
        value={draft.title}
        placeholder={t(
          draft.state === "deleted" ? "notes.deleted" : "notes.untitled",
        )}
        aria-label={t("notes.untitled")}
        onChange={(e) => edit({ title: e.target.value })}
      />
      {preview ? (
        <article
          tabIndex={0}
          aria-label={t("notes.preview")}
          className="selectable min-h-32 flex-1 overflow-auto [overflow-wrap:anywhere] focus-visible:ring-2 focus-visible:ring-ring p-3 text-sm leading-6 [&_h1]:text-2xl [&_h2]:text-xl [&_h3]:text-lg [&_ul]:list-inside [&_ul]:list-disc [&_ol]:list-inside [&_ol]:list-decimal [&_pre]:whitespace-pre-wrap [&_pre]:bg-muted [&_pre]:p-3 [&_td]:border [&_td]:p-2 [&_th]:border [&_p]:mb-3"
          dangerouslySetInnerHTML={{ __html: html }}
        />
      ) : (
        <textarea
          ref={bodyField}
          className="min-h-32 flex-1 resize-none rounded-md border bg-background p-3 font-mono text-sm leading-6"
          aria-label="Markdown"
          placeholder="Markdown"
          readOnly={inactive || conflict || leaving || sharing}
          value={draft.body}
          onChange={(e) => edit({ body: e.target.value })}
        />
      )}
      {blocked && (
        <p role="alert" className="text-sm text-destructive">
          {t("notes.full")}
        </p>
      )}
      {enabling && exists && !busy && (
        <p role="status" className="text-sm text-destructive">
          {t("notes.unconfirmed")}
        </p>
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {t("notes." + error)}
        </p>
      )}
      {!sharing && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          {!inactive && !conflict && (
            <span
              className={
                "me-auto text-xs tabular-nums " +
                (nearLimit
                  ? "font-medium text-destructive"
                  : "text-muted-foreground")
              }
            >
              {left >= 0 && nearLimit && t("notes.near") + " · "}
              {t(left < 0 ? "notes.bytesOver" : "notes.bytesLeft", {
                bytes: Math.abs(left).toLocaleString(),
              })}
            </span>
          )}
          {dirty && (
            <Button
              disabled={busy || discarding}
              variant="ghost"
              ref={discardButton}
              onClick={() => discard(true)}
            >
              {t("notes.discard")}
            </Button>
          )}
          {draft.state !== "deleted" &&
          (conflict || error === "saveError" || (incoming && dirty)) ? (
            <Button
              disabled={busy || full || props.readFailed}
              variant="outline"
              onClick={() =>
                void save({ ...draft, state: "active" }, true, true)
              }
            >
              {t("notes.copy")}
            </Button>
          ) : null}
          {inactive && (!conflict || draft.state === "deleted") && (
            <Button
              ref={deleteButton}
              disabled={busy || incoming || blocked}
              aria-expanded={confirm}
              variant="destructive"
              onClick={() =>
                confirm ? cancelButton.current?.focus() : ask(true)
              }
            >
              {t("notes.delete")}
            </Button>
          )}
          {conflict ? (
            draft.state !== "deleted" && (
              <Button
                disabled={busy || incoming || blocked}
                onClick={() => void save(draft, true)}
              >
                {t(draft.state === "trash" ? "notes.keepTrash" : "notes.keep")}
              </Button>
            )
          ) : inactive ? (
            <>
              <Button
                disabled={busy || incoming || blocked}
                onClick={() => void save({ ...draft, state: "active" }, true)}
              >
                {t("notes.restore")}
              </Button>
            </>
          ) : (
            <>
              {exists && (
                <Button
                  disabled={dirty || busy || sharing || incoming || blocked}
                  variant="outline"
                  onClick={() => void save({ ...draft, state: "trash" }, true)}
                >
                  {t("notes.move")}
                </Button>
              )}
              <Button
                disabled={
                  busy || incoming || blocked || !dirty || error === "large"
                }
                ref={saveButton}
                onClick={() => {
                  manualSave.current = true;
                  void save(draft, enabling);
                }}
              >
                {t(enabling ? "notes.protect" : "notes.save")}
              </Button>
            </>
          )}
        </div>
      )}
    </>
  );
}
