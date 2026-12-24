import { IdentityGlyph } from "@/components/identity";
import { useAvatar } from "@/store/avatars";
import { voiceMessage, legacyVoice } from "@/lib/voiceMessage";
import { useEffect, useRef, useState } from "react";
import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { useChat, displayName } from "@/store/chat";
import { captureRuntimeOwner } from "@/store/ownership";
import { errorMessage } from "@/lib/error";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  messageForwarding,
  type ForwardRequest,
  type ForwardResult,
  type ForwardBatch,
  type ForwardTarget,
  type ForwardSource,
} from "@/lib/api/messageForwarding";
import type { FavoriteMessage } from "@/lib/api/messageFavorites";
import { canParticipateChannel } from "../channelPermissions";
import { useSerialPoll } from "../useSerialPoll";

const targetKey = (target: ForwardTarget) => `${target.kind}:${target.target}`;

function RecipientAvatar({
  target,
  name,
}: {
  target: ForwardTarget;
  name: string;
}) {
  const avatar = useAvatar(
    target.kind === "account" ? target.target : undefined,
  );
  return avatar ? (
    <img
      src={avatar}
      alt=""
      className="h-9 w-9 shrink-0 rounded-full object-cover"
    />
  ) : (
    <IdentityGlyph seed={target.target} size={36} title={name} />
  );
}
export function ForwardDialog({
  source,
  onClose,
  onAccepted,
}: {
  source: ForwardSource;
  onClose: () => void;
  onAccepted: (result: ForwardResult) => void;
}) {
  const { t } = useTranslation();
  const accounts = useChat((s) => s.accounts),
    channels = useChat((s) => s.channels),
    favorites = useChat((s) => s.favorites);
  const [query, setQuery] = useState("");
  const [targets, setTargets] = useState<ForwardTarget[]>([]);
  // Multiple messages always use the WeChat-style merged record. A single
  // message remains a normal forward and does not need a mode choice.
  const mode: ForwardRequest["mode"] =
    source.message_ids.length > 1 ? "merged" : "individual";
  const [preview, setPreview] = useState<FavoriteMessage[] | null>(null);
  const [inspecting, setInspecting] = useState(true);
  const [error, setError] = useState<string | null>(null),
    [busy, setBusy] = useState(false);
  const [result, setResult] = useState<ForwardResult | null>(null),
    [resumable, setResumable] = useState<ForwardBatch[]>([]);
  const [request, setRequest] = useState<ForwardRequest | null>(null);
  const alive = useRef(true);
  const inspection = useRef(0);
  const observation = useRef(0);
  const [runtime] = useState(captureRuntimeOwner);
  const [resumedSource, setResumedSource] = useState<ForwardSource>();
  const inspectionSource = resumedSource ?? source;
  const [inspectionRetry, reinspect] = useState(0);
  const [sendError, setSendError] = useState<string | null>(null);
  const [listed, setListed] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const progress = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listRetry = useRef(false);
  const lastRequest = useRef<ForwardRequest | null>(null);
  useEffect(() => {
    if (request && (busy || lastRequest.current !== request))
      progress.current?.focus();
    else if (
      !request &&
      (lastRequest.current || (listed && listRetry.current))
    ) {
      search.current?.focus();
      listRetry.current = false;
    }
    lastRequest.current = request;
  }, [request, busy, listed]);
  useEffect(() => {
    alive.current = true;
    const lease = captureRuntimeOwner();
    const inspectionId = ++inspection.current;
    if (!runtime.current() || !lease.owner || !lease.current()) return;
    setPreview(null);
    setInspecting(true);
    void readWithDeadline(() =>
      messageForwarding.inspect(lease.owner!, inspectionSource),
    )
      .then((value) => {
        if (
          alive.current &&
          lease.current() &&
          inspection.current === inspectionId
        )
          setPreview(value.messages);
      })
      .catch((e) => {
        if (
          alive.current &&
          lease.current() &&
          inspection.current === inspectionId
        )
          setError(errorMessage(e));
      })
      .finally(() => {
        if (
          alive.current &&
          lease.current() &&
          inspection.current === inspectionId
        )
          setInspecting(false);
      });
    return () => {
      alive.current = false;
    };
  }, [inspectionSource, runtime, inspectionRetry]);
  const pending =
    result?.items.filter((item) => item.status === "pending").length ?? 0;
  useSerialPoll(
    !listed ||
      (request !== null && result === null) ||
      pending > 0 ||
      resumable.some((batch) =>
        batch.result.items.some((item) => item.status === "pending"),
      ),
    2000,
    async () => {
      const revision = observation.current;
      const batches =
        runtime.owner && runtime.current()
          ? await messageForwarding.list(runtime.owner)
          : [];
      return { batches, revision };
    },
    ({ batches, revision }) => {
      if (
        !alive.current ||
        !runtime.current() ||
        revision !== observation.current
      )
        return;
      setListed(true);
      setListError(null);
      setResumable(
        batches.filter(
          (batch) =>
            batch.request.source.kind === source.kind &&
            batch.request.source.target === source.target &&
            batch.result.items.some((item) => item.status !== "accepted"),
        ),
      );
      // Observing admitted work never reads the source or submits another request.
      const observed =
        request &&
        batches.find(
          (batch) =>
            batch.request.operation_id === request.operation_id &&
            batch.result.operation_id === request.operation_id,
        );
      if (
        observed &&
        JSON.stringify(observed.result) !== JSON.stringify(result)
      ) {
        setSendError(null);
        setResult(observed.result);
        onAccepted(observed.result);
      }
    },
    (error) => {
      if (!alive.current || !runtime.current()) return;
      setListed(true);
      setListError(errorMessage(error));
    },
  );
  const choices: Array<ForwardTarget & { name: string }> = [
    ...accounts.map((account) => ({
      kind: "account" as const,
      target: account.account_id,
      name: displayName(
        favorites,
        account.account_id,
        account.names[0] ?? account.account_id,
      ),
    })),
    ...channels.filter(canParticipateChannel).map((channel) => ({
      kind: "channel" as const,
      target: channel.channel_id,
      name: channel.name,
    })),
  ];
  const byName = new Map<string, number>();
  const labelKey = (choice: (typeof choices)[number]) =>
    choice.kind +
    ":" +
    choice.name.trim().normalize("NFKC").toLocaleLowerCase();
  for (const choice of choices) {
    const label = labelKey(choice);
    byName.set(label, (byName.get(label) ?? 0) + 1);
  }
  for (const choice of choices) {
    if ((byName.get(labelKey(choice)) ?? 0) > 1)
      choice.name += " · " + choice.target;
  }
  const term = query.trim().normalize("NFKC").toLocaleLowerCase();
  const matches = choices.filter((choice) =>
    choice.name.normalize("NFKC").toLocaleLowerCase().includes(term),
  );
  const nameOf = (target: ForwardTarget) => {
    const name =
      choices.find((choice) => targetKey(choice) === targetKey(target))?.name ??
      target.target;
    return `${name} · ${t(`messageForwarding.${target.kind}`)}`;
  };
  const sensitiveMessages = (preview ?? []).filter(
    (message) =>
      !!message.file &&
      (voiceMessage(message.file) || legacyVoice(message.file)),
  );
  const hasSensitiveMessages = sensitiveMessages.length > 0;
  const missing = targets.filter(
    (target) =>
      !choices.some((choice) => targetKey(choice) === targetKey(target)),
  );
  const send = async (resume?: ForwardRequest) => {
    if (!request && !resume && missing.length) return;
    const lease = captureRuntimeOwner();
    if (!runtime.current() || !lease.owner || !lease.current() || busy) return;
    const next = resume ??
      request ?? {
        operation_id: `${Date.now()}-${crypto.randomUUID()}`,
        source,
        destinations: targets,
        mode,
      };
    setRequest(next);
    // Ignore observations started before or during this mutation's response.
    observation.current++;
    setBusy(true);
    setSendError(null);
    setError(null);
    try {
      const value = await messageForwarding.send(lease.owner, next);
      if (!alive.current || !lease.current()) return;
      observation.current++;
      setResult(value);
      setResumable((previous) =>
        previous.flatMap((batch) => {
          if (batch.request.operation_id !== value.operation_id) return [batch];
          return value.items.some((item) => item.status !== "accepted")
            ? [{ ...batch, result: value }]
            : [];
        }),
      );
      onAccepted(value);
    } catch (e) {
      if (alive.current && lease.current()) {
        // A retry may have committed despite the IPC failure. Discard the
        // previous attempt and reconcile from a read started after rejection.
        observation.current++;
        setResult(null);
        setSendError(errorMessage(e));
      }
    } finally {
      if (alive.current && lease.current()) setBusy(false);
    }
  };
  const failed =
    result?.items.filter((item) => item.status === "failed").length ?? 0;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent
        frame="form"
        className="min-w-0 overflow-x-hidden"
        data-testid="forward-dialog"
      >
        <DialogHeader>
          <DialogTitle>{t("messageForwarding.title")}</DialogTitle>
          <DialogDescription>
            {t("messageForwarding.description", {
              count: (request?.source ?? source).message_ids.length,
            })}
          </DialogDescription>
        </DialogHeader>
        {listError && (
          <div
            role="alert"
            className="text-sm text-destructive [overflow-wrap:anywhere]"
          >
            {t("messageForwarding.unfinished")} · {listError}{" "}
            <button
              type="button"
              className="underline"
              onClick={() => {
                listRetry.current = true;
                setListError(null);
                setListed(false);
              }}
            >
              {t("common.retry")}
            </button>
          </div>
        )}
        {sendError && (
          <p role="alert" className="break-words text-sm text-destructive">
            {sendError}
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-sm text-destructive">
            {error}
          </p>
        )}
        <div
          className="max-h-32 space-y-1 overflow-y-auto rounded-md border bg-muted/30 p-3 text-sm"
          aria-label={t("messageForwarding.preview")}
        >
          {preview ? (
            preview.map((message) => (
              <p
                key={message.id}
                className="whitespace-pre-wrap [overflow-wrap:anywhere]"
              >
                <span className="text-muted-foreground">
                  {message.sender_name || message.who}:{" "}
                </span>
                {message.file?.name || message.text || message.sticker}
              </p>
            ))
          ) : inspecting ? (
            <p role="status">{t("common.loading")}</p>
          ) : !request && error ? (
            <Button
              variant="outline"
              onClick={() => {
                search.current?.focus();
                setError(null);
                reinspect((n) => n + 1);
              }}
            >
              {t("common.retry")}
            </Button>
          ) : null}
        </div>
        {!request ? (
          <>
            <div className="flex items-center justify-between">
              <span className="text-sm font-medium">
                {t("messageForwarding.recipients")}
              </span>
              <span className="text-xs text-muted-foreground">
                {targets.length}/5
              </span>
            </div>
            {targets.length > 0 && (
              <div
                className="flex min-h-14 items-center gap-3 overflow-x-auto rounded-xl bg-muted/40 px-3 py-2"
                aria-label={t("messageForwarding.selectedRecipients")}
              >
                {targets.map((target) => {
                  const choice = choices.find(
                    (item) => targetKey(item) === targetKey(target),
                  );
                  if (!choice) return null;
                  return (
                    <button
                      key={targetKey(target)}
                      type="button"
                      className="group flex w-12 shrink-0 flex-col items-center gap-1"
                      onClick={() =>
                        setTargets((previous) =>
                          previous.filter(
                            (item) => targetKey(item) !== targetKey(target),
                          ),
                        )
                      }
                      title={t("messageForwarding.removeRecipient", {
                        name: choice.name,
                      })}
                    >
                      <span className="relative">
                        <RecipientAvatar target={choice} name={choice.name} />
                        <span className="absolute -right-1 -top-1 hidden h-4 w-4 items-center justify-center rounded-full bg-foreground text-background group-hover:flex">
                          ×
                        </span>
                      </span>
                      <span className="w-full truncate text-[11px] text-muted-foreground">
                        {choice.name}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
            <label className="grid gap-2 text-sm">
              <Input
                ref={search}
                type="search"
                autoComplete="off"
                spellCheck={false}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("messageForwarding.search")}
                className="h-11"
              />
            </label>
            <div className="max-h-52 overflow-y-auto overscroll-contain rounded-md border">
              {matches.map((choice) => {
                const checked = targets.some(
                  (target) => targetKey(target) === targetKey(choice),
                );
                return (
                  <label
                    key={targetKey(choice)}
                    className="flex min-h-[60px] cursor-pointer items-center gap-3 border-b px-3 py-2 last:border-0 hover:bg-accent has-[:checked]:bg-muted/70"
                  >
                    <span
                      className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-2 ${checked ? "border-primary bg-primary text-primary-foreground" : "border-muted-foreground/50"}`}
                      aria-hidden="true"
                    >
                      {checked && <Check className="h-3.5 w-3.5" />}
                    </span>
                    <input
                      type="checkbox"
                      checked={checked}
                      disabled={!checked && targets.length >= 5}
                      className="sr-only"
                      onChange={() =>
                        setTargets((previous) =>
                          checked
                            ? previous.filter(
                                (target) =>
                                  targetKey(target) !== targetKey(choice),
                              )
                            : [
                                ...previous,
                                { kind: choice.kind, target: choice.target },
                              ],
                        )
                      }
                    />
                    <RecipientAvatar target={choice} name={choice.name} />
                    <span
                      title={choice.name}
                      className="min-w-0 flex-1 break-words text-sm"
                    >
                      {choice.name}
                    </span>
                    <span className="text-xs text-muted-foreground">
                      {t(`messageForwarding.${choice.kind}`)}
                    </span>
                  </label>
                );
              })}
              {!matches.length && (
                <p className="p-3 text-sm text-muted-foreground">
                  {t("messageForwarding.noRecipients")}
                </p>
              )}
            </div>
            <p className="text-xs text-muted-foreground" role="status">
              {t("messageForwarding.confirm", {
                count: source.message_ids.length,
                recipients: targets.length,
              })}
              {targets.length > 0 && <> · {targets.map(nameOf).join(", ")}</>}
            </p>
            {missing.length > 0 && (
              <div
                role="alert"
                className="text-sm text-destructive [overflow-wrap:anywhere]"
              >
                {t("messageForwarding.unavailableRecipients")}{" "}
                {missing.map(nameOf).join(", ")}{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={() => {
                    setTargets((old) =>
                      old.filter((item) => !missing.includes(item)),
                    );
                    search.current?.focus();
                  }}
                >
                  {t("common.remove")}
                </button>
              </div>
            )}
            {hasSensitiveMessages && (
              <p role="alert" className="text-sm text-destructive">
                {t("messageForwarding.sensitiveUnsupported")}
              </p>
            )}
            {preview?.some(
              (message) =>
                message.expires_at_ms != null &&
                (mode === "merged" || !!message.file),
            ) && (
              <p role="alert" className="text-sm text-destructive">
                {t("messageForwarding.expiryUnsupported")}
              </p>
            )}
            <Button
              onClick={() => void send()}
              disabled={
                !preview ||
                hasSensitiveMessages ||
                !targets.length ||
                missing.length > 0 ||
                busy ||
                preview.some(
                  (message) =>
                    message.expires_at_ms != null &&
                    (mode === "merged" || !!message.file),
                )
              }
            >
              {t("messageForwarding.send")}
            </Button>
            {resumable.length > 0 && (
              <div className="grid gap-2 border-t pt-3">
                <p className="text-sm font-medium">
                  {t("messageForwarding.unfinished")}
                </p>
                {resumable.map((batch) => (
                  <Button
                    variant="outline"
                    className="h-auto flex-wrap whitespace-normal"
                    key={batch.request.operation_id}
                    onClick={() => {
                      // The batch owns its mode and recipients. Leave the unsent draft intact.
                      observation.current++;
                      setRequest(batch.request);
                      setResult(batch.result);
                      setPreview(null);
                      setInspecting(true);
                      setError(null);
                      setResumedSource(batch.request.source);
                      reinspect((value) => value + 1);
                    }}
                  >
                    {t("messageForwarding.resume", {
                      count: batch.result.items.filter(
                        (item) => item.status !== "accepted",
                      ).length,
                    })}
                    <span className="min-w-0 [overflow-wrap:anywhere]">
                      {t(`messageForwarding.${batch.request.mode}`)} ·{" "}
                      {t("messageForwarding.description", {
                        count: batch.request.source.message_ids.length,
                      })}{" "}
                      · {batch.request.destinations.map(nameOf).join(", ")} ·{" "}
                      {batch.request.operation_id.slice(-8)}
                    </span>
                  </Button>
                ))}
              </div>
            )}
          </>
        ) : (
          <>
            <div ref={progress} tabIndex={-1} role="status" className="text-sm">
              {busy && failed > 0
                ? t("messageForwarding.sending")
                : !result
                  ? t(
                      busy
                        ? "messageForwarding.sending"
                        : "messageForwarding.unconfirmed",
                    )
                  : t("messageForwarding.summary", {
                      accepted:
                        result?.items.filter(
                          (item) => item.status === "accepted",
                        ).length ?? 0,
                      failed,
                    })}
              {pending > 0 && (
                <>
                  {" "}
                  · {t("messageForwarding.pendingCount", { count: pending })}
                </>
              )}
            </div>
            <p className="break-words text-sm text-muted-foreground">
              {t(`messageForwarding.${request.mode}`)} ·{" "}
              {request.destinations.map(nameOf).join(", ")}
            </p>
            {result && (
              <ul className="max-h-64 space-y-2 overflow-y-auto">
                {result.items.map((item, index) => (
                  <li
                    key={`${targetKey(item.target)}:${item.source_id}:${index}`}
                    className="rounded-md border p-3 text-sm"
                  >
                    <span className="font-medium [overflow-wrap:anywhere]">
                      {nameOf(item.target)}
                    </span>
                    <span className="ml-2 text-muted-foreground">
                      {t(`messageForwarding.${item.status}`)}
                    </span>
                    {item.source_id && (
                      <p className="whitespace-pre-wrap text-xs text-muted-foreground [overflow-wrap:anywhere]">
                        {preview?.find(
                          (message) => message.id === item.source_id,
                        )?.file?.name ||
                          preview?.find(
                            (message) => message.id === item.source_id,
                          )?.text ||
                          item.source_id}
                      </p>
                    )}
                    {item.error && (
                      <p className="mt-1 break-words text-destructive">
                        {item.error}
                      </p>
                    )}
                  </li>
                ))}
              </ul>
            )}
            {!busy && (!result || failed > 0) && (
              <Button
                disabled={inspecting}
                onClick={() => {
                  if (preview) void send();
                  else {
                    setError(null);
                    reinspect((value) => value + 1);
                  }
                }}
              >
                {t(
                  preview
                    ? "messageForwarding.retry"
                    : "messageForwarding.retryPreview",
                )}
              </Button>
            )}
            {resumedSource && (
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => {
                  observation.current++;
                  setSendError(null);
                  setRequest(null);
                  setResult(null);
                  setError(null);
                  setInspecting(true);
                  setPreview(null);
                  setResumedSource(undefined);
                  reinspect((n) => n + 1);
                }}
              >
                {t("messageForwarding.backToDraft")}
              </Button>
            )}
            <Button variant="outline" onClick={onClose}>
              {t("common.close")}
            </Button>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
