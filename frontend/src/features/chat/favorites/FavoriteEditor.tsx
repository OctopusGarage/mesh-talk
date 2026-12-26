import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { FavoriteAttachment } from "./FavoriteAttachment";
import { FavoritePages, FILE_PAGE } from "./FavoritePages";
import { FavoriteProgress } from "./FavoriteProgress";
import { useFavoriteClock } from "./useFavoriteClock";
import { FavoriteMessageText } from "./FavoriteMessageText";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type {
  FavoriteMetadata,
  FavoriteSource,
  MessageFavorite,
} from "@/lib/api/messageFavorites";
import type { ChatMessage } from "@/store/conversationModel";
import { useMessageFavorites } from "@/store/messageFavorites";
import { captureRuntimeOwner } from "@/store/ownership";
import { errorMessage } from "@/lib/error";
import { formatDay, formatTime } from "@/lib/format";
import { messageSummary } from "@/lib/messagePresentation";
import { usePacks } from "@/store/packs";

export const noteClass =
  "min-h-20 w-full rounded-md border border-input bg-background px-3 py-2 text-sm shadow-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50";
export interface FavoriteDraft {
  source: FavoriteSource;
  messages: Pick<
    ChatMessage,
    "id" | "who" | "text" | "wallClock" | "file" | "expiresAtMs" | "sticker"
  >[];
  existing?: MessageFavorite;
}
export function FavoriteEditor({
  draft,
  onClose,
}: {
  draft: FavoriteDraft;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const packs = usePacks((s) => s.packs);
  const lease = useRef(captureRuntimeOwner()).current;
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const [offset, setOffset] = useState(0);
  const [receipt, setReceipt] = useState<MessageFavorite | null>(null);
  const clock = useFavoriteClock(
    receipt
      ? receipt.messages.map((message) => message.expires_at_ms)
      : draft.messages.map((message) => message.expiresAtMs),
    draft.messages.length > 0,
    lease.current,
  );
  const [existing, setExisting] = useState(draft.existing);
  const [metadata, setMetadata] = useState<FavoriteMetadata>(
    draft.existing?.metadata ?? { title: "", description: "", notes: {} },
  );
  const saveButton = useRef<HTMLButtonElement>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (
      error &&
      !saving &&
      (!document.activeElement || document.activeElement === document.body)
    )
      saveButton.current?.focus();
  }, [error, saving]);
  const [replaceSaved, setReplaceSaved] = useState(false);
  const [alreadySaved, setAlreadySaved] = useState(false);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const requestClose = () => {
    if (saving) return;
    if (
      JSON.stringify(metadata) !==
      JSON.stringify(
        draft.existing?.metadata ?? { title: "", description: "", notes: {} },
      )
    )
      setConfirmDiscard(true);
    else onClose();
  };
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (
      saving ||
      confirmDiscard ||
      !lease.current() ||
      (alreadySaved && !replaceSaved)
    )
      return;
    setSaving(true);
    setError(null);
    try {
      const result = existing
        ? await useMessageFavorites.getState().edit(existing, metadata)
        : await useMessageFavorites.getState().save(draft.source, metadata);
      if (!lease.current() || !mounted.current) return;
      if (
        !existing &&
        JSON.stringify(result.metadata) !== JSON.stringify(metadata)
      ) {
        setExisting(result);
        // Compare the saved revision with the unsent draft before allowing replacement.
        setAlreadySaved(true);
      } else if (!existing && result.messages.some((message) => message.file)) {
        setReceipt(result);
      } else onClose();
    } catch (e) {
      if (lease.current() && mounted.current) setError(errorMessage(e));
    } finally {
      if (lease.current() && mounted.current) setSaving(false);
    }
  };
  if (receipt) {
    const files = receipt.messages.filter((message) => message.file);
    return (
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open) onClose();
        }}
      >
        <DialogContent className="max-w-2xl" data-testid="favorite-receipt">
          <DialogHeader>
            <DialogTitle>{t("messageFavorites.cardsSaved")}</DialogTitle>
            <DialogDescription>
              {t("messageFavorites.attachmentBackupHint")}
            </DialogDescription>
          </DialogHeader>
          <div key={offset} className="max-h-[55dvh] space-y-2 overflow-y-auto">
            {files
              .slice(offset, offset + FILE_PAGE)
              .map(
                (message) =>
                  message.file &&
                  (message.expires_at_ms != null &&
                  message.expires_at_ms <= clock ? (
                    <p key={message.id}>
                      {t("messageFavorites.status.expired")}
                    </p>
                  ) : (
                    <FavoriteAttachment key={message.id} file={message.file} />
                  )),
              )}
          </div>
          <FavoritePages
            total={files.length}
            offset={offset}
            change={setOffset}
          />
          <Button onClick={onClose}>{t("common.done")}</Button>
        </DialogContent>
      </Dialog>
    );
  }
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) requestClose();
      }}
    >
      <DialogContent
        closeDisabled={saving}
        className="max-w-2xl"
        data-testid="favorite-editor"
      >
        <DialogHeader>
          <DialogTitle>
            {t(existing ? "messageFavorites.edit" : "messageFavorites.add")}
          </DialogTitle>
          <DialogDescription>
            {existing && <>{t("messageFavorites.savedCopy")} · </>}
            {t("messageFavorites.editorHint", { count: draft.messages.length })}
          </DialogDescription>
        </DialogHeader>
        <form
          onSubmit={(event) => void submit(event)}
          className="flex min-h-0 flex-col gap-4"
        >
          <div className="max-h-[60dvh] space-y-4 overflow-y-auto px-0.5">
            {alreadySaved && existing && (
              <section className="space-y-2 rounded-md border p-3 text-sm [overflow-wrap:anywhere]">
                <p role="status">{t("messageFavorites.alreadySaved")}</p>
                <p className="whitespace-pre-wrap">
                  {t("messageFavorites.itemTitle")} ·{" "}
                  {existing.metadata.title || "—"}
                </p>
                <p className="whitespace-pre-wrap">
                  {t("messageFavorites.description")} ·{" "}
                  {existing.metadata.description || "—"}
                </p>
                {draft.messages.map(
                  (m, index) =>
                    existing.metadata.notes[m.id!] && (
                      <p key={m.id} className="whitespace-pre-wrap">
                        {t("messageFavorites.noteFor", { index: index + 1 })} ·{" "}
                        {existing.metadata.notes[m.id!]}
                      </p>
                    ),
                )}
                <label className="flex items-start gap-2">
                  <input
                    autoFocus
                    type="checkbox"
                    disabled={saving}
                    checked={replaceSaved}
                    onChange={(event) => setReplaceSaved(event.target.checked)}
                  />
                  {t("messageFavorites.replaceSaved")}
                </label>
              </section>
            )}
            <label className="block space-y-1.5 text-sm font-medium">
              <span>{t("messageFavorites.itemTitle")}</span>
              <Input
                data-testid="favorite-title"
                value={metadata.title}
                maxLength={200}
                disabled={saving}
                onChange={(event) =>
                  setMetadata({ ...metadata, title: event.target.value })
                }
                placeholder={t("messageFavorites.titlePlaceholder")}
              />
            </label>
            <label className="block space-y-1.5 text-sm font-medium">
              <span>{t("messageFavorites.description")}</span>
              <textarea
                data-testid="favorite-description"
                className={noteClass}
                value={metadata.description}
                maxLength={4000}
                disabled={saving}
                onChange={(event) =>
                  setMetadata({ ...metadata, description: event.target.value })
                }
                placeholder={t("messageFavorites.descriptionPlaceholder")}
              />
            </label>
            {!existing &&
              draft.messages.some(
                (message) =>
                  message.file &&
                  (message.expiresAtMs == null || message.expiresAtMs > clock),
              ) && (
                <p className="text-sm text-muted-foreground">
                  {t("messageFavorites.attachmentBackupHint")}
                </p>
              )}
            <ol className="divide-y rounded-md border px-3">
              {draft.messages.map((message, index) => (
                <li key={message.id ?? index} className="space-y-2 py-3">
                  <div className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
                    <span className="break-all">{message.who}</span>
                    <time>
                      {formatDay(message.wallClock)}{" "}
                      {formatTime(message.wallClock)}
                    </time>
                  </div>
                  {message.expiresAtMs != null &&
                  message.expiresAtMs <= clock ? (
                    <p className="text-sm text-muted-foreground">
                      {t("messageFavorites.contentUnavailable")}
                    </p>
                  ) : (
                    <FavoriteMessageText
                      text={message.text}
                      sticker={message.sticker}
                      fallback={
                        messageSummary(message, t, packs, clock) ||
                        t("messageFavorites.contentUnavailable")
                      }
                    />
                  )}
                  <details
                    open={
                      draft.existing?.metadata.notes[message.id!]
                        ? true
                        : undefined
                    }
                  >
                    <DisclosureSummary className="cursor-pointer rounded py-1 text-xs font-medium text-signal focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
                      {t("messageFavorites.messageNote")}
                    </DisclosureSummary>
                    <label className="mt-1 block">
                      <span className="sr-only">
                        {t("messageFavorites.noteFor", { index: index + 1 })}
                      </span>
                      <textarea
                        data-testid={`favorite-note-${index}`}
                        className={noteClass}
                        value={metadata.notes[message.id!] ?? ""}
                        maxLength={1000}
                        disabled={saving}
                        onChange={(event) =>
                          setMetadata({
                            ...metadata,
                            notes: {
                              ...metadata.notes,
                              [message.id!]: event.target.value,
                            },
                          })
                        }
                      />
                    </label>
                  </details>
                </li>
              ))}
            </ol>
          </div>
          {saving &&
            !existing &&
            draft.messages.some((message) => message.file) && (
              <FavoriteProgress
                files={draft.messages.flatMap((message) =>
                  message.file &&
                  message.file.fileConv &&
                  (message.expiresAtMs == null || message.expiresAtMs > clock)
                    ? [message.file]
                    : [],
                )}
              />
            )}
          {error && (
            <p role="alert" className="break-words text-sm text-destructive">
              {t("messageFavorites.saveFailed", { error })}
            </p>
          )}
          {confirmDiscard && (
            <Dialog open onOpenChange={setConfirmDiscard}>
              <DialogContent aria-describedby={undefined}>
                <DialogHeader>
                  <DialogTitle>{t("notes.discardPrompt")}</DialogTitle>
                </DialogHeader>
                <div className="flex flex-wrap justify-end gap-2">
                  <Button
                    type="button"
                    autoFocus
                    disabled={saving}
                    onClick={() => setConfirmDiscard(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    type="button"
                    variant="destructive"
                    disabled={saving}
                    onClick={onClose}
                  >
                    {t("notes.discard")}
                  </Button>
                </div>
              </DialogContent>
            </Dialog>
          )}
          <div className="flex flex-wrap justify-end gap-2 border-t pt-3">
            <Button
              type="button"
              variant="ghost"
              disabled={saving}
              onClick={requestClose}
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              disabled={saving || (alreadySaved && !replaceSaved)}
              ref={saveButton}
              data-testid="favorite-save"
            >
              {t(saving ? "messageFavorites.saving" : "common.save")}
            </Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
