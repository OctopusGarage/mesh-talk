import { useSettings } from "@/store/settings";
import { useEffect, useState, useRef } from "react";
import { useTranslation } from "react-i18next";
import { SmilePlus, Clock3 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogTrigger,
  DialogContent,
  DialogTitle,
  DialogDescription,
  DialogHeader,
} from "@/components/ui/dialog";
import { accountProfile, type StatusText } from "@/lib/api/accountProfile";
import { useAccountProfile, useAccountProfiles } from "@/store/accountProfiles";
import { captureRuntimeOwner } from "@/store/ownership";
import {
  scheduleRefreshDeadline,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import { FeatureStage } from "./FeatureStage";

const choices = [
  ["happy", "😊"],
  ["loved", "🥰"],
  ["relaxed", "😌"],
  ["sleepy", "🥱"],
  ["sad", "😔"],
  ["celebrate", "🥳"],
  ["work", "💻"],
  ["focus", "🎯"],
  ["study", "📚"],
  ["meeting", "📅"],
  ["deadline", "🚀"],
  ["thinking", "💡"],
  ["food", "🍜"],
  ["coffee", "☕"],
  ["travel", "🚗"],
  ["home", "🏠"],
  ["exercise", "🏃"],
  ["sleep", "💤"],
  ["music", "🎧"],
  ["gaming", "🎮"],
  ["movie", "🎬"],
  ["holiday", "🌴"],
  ["break", "🐟"],
  ["dream", "🌙"],
] as const;

function useActiveStatus(accountId: string) {
  const profile = useAccountProfile(accountId);
  const status = profile?.status;
  const active =
    status && status.expires_at_ms > Date.now() ? status : undefined;
  const end = active?.expires_at_ms;
  const [, tick] = useState(0);
  useEffect(() => {
    if (!end) return;
    let cancel = () => {};
    function check() {
      cancel();
      const left = end! - Date.now();
      if (left <= 0) tick((v) => v + 1);
      else cancel = scheduleRefreshDeadline(left, check);
    }
    check();
    const unsubscribe = subscribeRefreshActivation(check, {
      background: false,
    });
    return () => {
      cancel();
      unsubscribe();
    };
  }, [end]);
  return {
    status: active,
    bio: profile?.bio,
  };
}

export function PersonalStatus(props: Parameters<typeof ActiveStatus>[0]) {
  const enabled = useSettings((s) => s.local.features.status);
  return enabled ? <ActiveStatus {...props} /> : null;
}
function ActiveStatus({
  accountId,
  own = false,
  mode,
}: {
  accountId: string;
  own?: boolean;
  mode: "header" | "shortcut" | "profile";
}) {
  const { t, i18n } = useTranslation();
  const { status, bio } = useActiveStatus(accountId);
  const [open, setOpen] = useState(false);
  const [baseline, setBaseline] = useState<string>();
  const [custom, setCustom] = useState<StatusText | null>(null);
  const [draft, setDraft] = useState<StatusText | null>(null);
  const composing = useRef(false);
  const [discard, setDiscard] = useState(false);
  const [operation, setOperation] = useState("");
  const busy = !!operation;
  const [error, setError] = useState(false);
  const label = (s: StatusText) =>
    s.preset && choices.some(([key]) => key === s.preset)
      ? t("personalStatus." + s.preset)
      : s.name;
  const summary = status
    ? [status.emoji, label(status), status.message].filter(Boolean).join(" ")
    : t("personalStatus.set");
  const shortcut = mode === "shortcut";
  const header = mode === "header";
  const edit = (s: StatusText) => ({
    emoji: s.emoji,
    preset: s.preset,
    name: s.name,
    message: s.message,
  });
  const canSave =
    draft &&
    (draft.preset ||
      (draft.name.trim() &&
        /[\p{Extended_Pictographic}\p{Regional_Indicator}\u20e3]/u.test(
          draft.emoji,
        ) &&
        Array.from(new Intl.Segmenter().segment(draft.emoji)).length === 1));
  async function save(s: StatusText | null) {
    const lease = captureRuntimeOwner();
    if (!own || busy || !lease.owner || !lease.current()) return;
    setOperation(
      !s
        ? "personalStatus.end"
        : draft
          ? "personalStatus.set"
          : "personalStatus.renew",
    );
    setError(false);
    try {
      await accountProfile.setStatus(lease.owner, s && edit(s));
      if (!lease.current()) return;
      await useAccountProfiles.getState().invalidate(accountId);
      if (lease.current()) setOpen(false);
    } catch {
      if (lease.current()) setError(true);
    } finally {
      setOperation("");
    }
  }
  if (!own && !status) return null;
  const expires = status
    ? new Date(status.expires_at_ms).toLocaleString(i18n.language, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      })
    : "";
  function changeOpen(next: boolean) {
    if (busy) return;
    if (
      !next &&
      draft &&
      (!status ||
        (custom && (custom.name || custom.emoji !== "✨") && draft.preset) ||
        JSON.stringify(edit(draft)) !== JSON.stringify(edit(status)))
    ) {
      setDiscard(true);
      return;
    }
    composing.current = false;
    setError(false);
    setCustom(null);
    setDraft(null);
    if (next) setBaseline(JSON.stringify(status));
    setOpen(next);
  }
  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <button
          type="button"
          data-testid={"personal-status-" + mode}
          aria-label={
            own
              ? [
                  t("personalStatus.title"),
                  summary,
                  t("earlyAccess.experimental"),
                ].join(" · ")
              : summary
          }
          title={
            status
              ? summary + " · " + t("personalStatus.until", { time: expires })
              : summary
          }
          className={
            "flex items-center gap-1 rounded-md hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring " +
            (shortcut
              ? "size-9 shrink-0 justify-center"
              : header
                ? "min-w-7 max-w-[min(100%,18rem)] shrink-0 overflow-hidden px-1 py-1 text-xs font-medium"
                : "max-w-full py-1 text-sm")
          }
        >
          {status ? (
            <>
              <span
                aria-hidden="true"
                className="max-w-7 shrink-0 truncate text-base"
              >
                {status.emoji}
              </span>
              {!shortcut && (
                <span className="truncate @max-[6rem]/status:hidden">
                  {label(status)}
                  {status.message && " · " + status.message}
                </span>
              )}
            </>
          ) : (
            <>
              <SmilePlus size={17} />
              {!shortcut && t("personalStatus.set")}
            </>
          )}
          {mode === "profile" && <FeatureStage feature="status" />}
        </button>
      </DialogTrigger>
      <DialogContent className="max-w-md gap-3 [grid-template-rows:auto_minmax(0,1fr)_auto]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {t("personalStatus.title")} <FeatureStage feature="status" />
          </DialogTitle>
          <DialogDescription>
            {own
              ? t("personalStatus.scope")
              : t("personalStatus.until", { time: expires })}
          </DialogDescription>
        </DialogHeader>
        {status && !draft && (
          <div className="min-w-0 space-y-2 overflow-y-auto [overflow-wrap:anywhere]">
            <div className="flex items-center gap-3">
              <span className="text-3xl">{status.emoji}</span>
              <strong>{label(status)}</strong>
            </div>
            {status.message && <p dir="auto">{status.message}</p>}
            {own && (
              <p className="flex items-center gap-1 text-xs text-muted-foreground">
                <Clock3 size={14} />
                {t("personalStatus.until", { time: expires })}
              </p>
            )}
            {!own && bio && (
              <p className="border-t pt-3 text-sm text-muted-foreground">
                {bio}
              </p>
            )}
            {own && (
              <div className="flex flex-wrap gap-2 pt-2">
                <Button
                  disabled={busy}
                  onClick={() => {
                    setBaseline(JSON.stringify(status));
                    setDraft(edit(status));
                  }}
                >
                  {t("nearby.edit")}
                </Button>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => void save(status)}
                >
                  {t("personalStatus.renew")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => void save(null)}
                >
                  {t("personalStatus.end")}
                </Button>
              </div>
            )}
          </div>
        )}
        {own && (!status || draft) && (
          <form
            className="flex min-h-0 min-w-0 flex-col gap-2 overflow-y-auto"
            onCompositionStart={() => {
              composing.current = true;
            }}
            onCompositionEnd={() => {
              composing.current = false;
            }}
            onKeyDown={(e) => {
              if (
                e.key === "Enter" &&
                (composing.current ||
                  e.nativeEvent.isComposing ||
                  e.nativeEvent.keyCode === 229)
              )
                e.preventDefault();
            }}
            onSubmit={(e) => {
              e.preventDefault();
              if (!composing.current && draft && canSave)
                void save({
                  ...draft,
                  name: draft.name.trim(),
                  emoji: draft.emoji.trim(),
                  message: draft.message.trim(),
                });
            }}
          >
            {draft && baseline !== JSON.stringify(status) && (
              <p
                role="alert"
                className="shrink-0 text-xs [overflow-wrap:anywhere]"
              >
                {t("personalStatus.changed")} {status && summary}
              </p>
            )}
            <div className="grid min-h-20 grid-cols-4 gap-1 overflow-y-auto overscroll-contain p-1">
              {choices.map(([key, emoji]) => (
                <button
                  key={key}
                  type="button"
                  disabled={busy}
                  aria-pressed={draft?.preset === key}
                  className="flex min-w-0 flex-col items-center rounded-lg px-1 py-2 text-xs hover:bg-accent aria-pressed:bg-primary/10 aria-pressed:text-primary focus-visible:ring-2 focus-visible:ring-ring"
                  onClick={() => {
                    if (draft?.preset === null) setCustom(draft);
                    setDraft({
                      preset: key,
                      emoji,
                      name: "",
                      message: draft?.message ?? "",
                    });
                  }}
                >
                  <span className="text-xl">{emoji}</span>
                  <span className="max-w-full break-words">
                    {t("personalStatus." + key)}
                  </span>
                </button>
              ))}
            </div>
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              aria-pressed={draft?.preset === null}
              className="shrink-0 aria-pressed:bg-primary/10"
              onClick={() =>
                draft?.preset !== null &&
                setDraft({
                  preset: null,
                  emoji: custom?.emoji ?? "✨",
                  name: custom?.name ?? "",
                  message: draft?.message ?? "",
                })
              }
            >
              {t("personalStatus.custom")}
            </Button>
            {draft && (
              <fieldset disabled={busy} className="min-w-0 shrink-0 space-y-2">
                {!draft.preset && (
                  <div className="flex flex-wrap gap-2">
                    <input
                      aria-label="Emoji"
                      aria-invalid={!!draft.name.trim() && !canSave}
                      onFocus={(event) => event.target.select()}
                      required
                      className="w-16 rounded-md border bg-background p-2 text-center"
                      value={draft.emoji}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          emoji: Array.from(e.target.value)
                            .slice(0, 12)
                            .join(""),
                        })
                      }
                    />
                    <input
                      required
                      aria-label={t("personalStatus.name")}
                      placeholder={t("personalStatus.name")}
                      className="min-w-0 flex-1 rounded-md border bg-background px-3 text-sm"
                      value={draft.name}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          name: Array.from(e.target.value)
                            .slice(0, 12)
                            .join(""),
                        })
                      }
                    />
                    {!!draft.name.trim() && !canSave && (
                      <span
                        role="alert"
                        className="w-full text-xs text-destructive"
                      >
                        {t("personalStatus.oneEmoji")}
                      </span>
                    )}
                  </div>
                )}
                <input
                  autoFocus={!!status}
                  aria-label={t("personalStatus.note")}
                  placeholder={t("personalStatus.note")}
                  className="w-full rounded-md border bg-background p-3 text-sm"
                  value={draft.message}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      message: Array.from(e.target.value).slice(0, 40).join(""),
                    })
                  }
                />
                <div className="flex flex-wrap items-center justify-end gap-2">
                  <span className="mr-auto text-xs text-muted-foreground">
                    {Array.from(draft.message).length}/40
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    onClick={() => changeOpen(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button type="submit" disabled={!canSave}>
                    {t(busy ? "common.loading" : "personalStatus.set")}
                  </Button>
                </div>
              </fieldset>
            )}
          </form>
        )}
        {busy && (
          <p role="status" className="text-sm">
            {t(operation)} · {t("common.loading")}
          </p>
        )}
        <DiscardProfileChanges
          discard={discard}
          setDiscard={setDiscard}
          onDiscard={() => setOpen(false)}
        />
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {t("nearby.actionFailed")}
          </p>
        )}
      </DialogContent>
    </Dialog>
  );
}

export function DiscardProfileChanges({
  discard,
  setDiscard,
  onDiscard,
}: {
  discard: boolean;
  setDiscard: (next: boolean) => void;
  onDiscard: () => void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open={discard} onOpenChange={setDiscard}>
      <DialogContent aria-describedby={undefined}>
        <DialogTitle>{t("profile.discardChanges")}</DialogTitle>
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" onClick={() => setDiscard(false)}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="destructive"
            onClick={() => {
              setDiscard(false);
              onDiscard();
            }}
          >
            {t("profile.discard")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
