import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { clearIdleMediaPreviews } from "./mediaFile";
import { FileDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { chat } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import { Button } from "@/components/ui/button";
import { useAuth } from "@/store/auth";
import { useChat, captureChatOwnership } from "@/store/chat";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";

type Mode = "inherit" | "ask" | "auto";

// Only unsettled writes live here. A reopened editor must read the host after
// the preceding write, even if its originating view is already gone.
const pendingWrites = new Map<string, Promise<void>>();

export function AttachmentReceiveSettings({
  account,
  enabled = true,
}: {
  account?: string;
  enabled?: boolean;
}) {
  const { t } = useTranslation();
  const ownerGeneration = useAuth((state) => state.generation);
  const runEpoch = useChat((state) => state.runEpoch);
  const identityEpoch = useChat((state) => state.identityEpoch);
  const policyScope = JSON.stringify([
    ownerGeneration,
    runEpoch,
    identityEpoch,
    account,
  ]);
  const [mode, setMode] = useState<Mode | "">("");
  const [cleared, setCleared] = useState(false);
  const [videoAuto, setVideoAuto] = useState(true);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const [loadFailed, setLoadFailed] = useState(false);
  const view = useRef({ valid: false });
  const savePending = useRef(false);
  const fields = useRef<HTMLDivElement>(null);
  const returnTo = useRef<"select" | "input" | null>(null);
  useLayoutEffect(() => {
    if (saving || loading || !enabled || !returnTo.current) return;
    const selector = loadFailed ? "button" : returnTo.current;
    returnTo.current = null;
    if (document.activeElement === document.body)
      fields.current
        ?.querySelector<HTMLElement>(selector)
        ?.focus({ preventScroll: true });
  }, [saving, loading, enabled, loadFailed]);
  useEffect(() => {
    const generation = { valid: true };
    view.current = generation;
    savePending.current = false;
    setMode("");
    setCleared(false);
    if (!enabled) return;
    const lease = captureChatOwnership();
    let current = true;
    setLoading(true);
    setLoadFailed(false);
    setSaving(false);
    setError(null);
    const pending = pendingWrites.get(policyScope);
    const read = () => chat.attachmentReceivePolicy(account);
    const readCurrent = () =>
      current && generation.valid && lease.current() ? read() : undefined;
    void (pending ? pending.then(readCurrent, readCurrent) : read()).then(
      (policy) => {
        if (!policy || !current || !generation.valid || !lease.current())
          return;
        setVideoAuto(policy.video_auto ?? true);
        setMode(
          account
            ? policy.contact_auto === null
              ? "inherit"
              : policy.contact_auto
                ? "auto"
                : "ask"
            : policy.global_auto
              ? "auto"
              : "ask",
        );
        setLoading(false);
      },
      (reason) => {
        if (!current || !generation.valid || !lease.current()) return;
        setLoadFailed(true);
        setError(errorMessage(reason));
        setLoading(false);
      },
    );
    return () => {
      current = false;
      generation.valid = false;
    };
  }, [
    account,
    enabled,
    ownerGeneration,
    runEpoch,
    identityEpoch,
    reload,
    policyScope,
  ]);

  const change = async (next: Mode | "video") => {
    if (
      !enabled ||
      loading ||
      loadFailed ||
      !mode ||
      savePending.current ||
      pendingWrites.has(policyScope)
    )
      return;
    const generation = view.current;
    const lease = captureChatOwnership();
    if (!lease.current()) return;
    returnTo.current = next === "video" ? "input" : "select";
    savePending.current = true;
    setSaving(true);
    setError(null);
    try {
      const write =
        next === "video"
          ? chat.setVideoAuto(!videoAuto)
          : account
            ? chat.setAttachmentContactAuto(
                account,
                next === "inherit" ? null : next === "auto",
              )
            : chat.setAttachmentGlobalAuto(next === "auto");
      pendingWrites.set(policyScope, write);
      try {
        await write;
      } finally {
        pendingWrites.delete(policyScope);
      }
      if (generation.valid && lease.current()) {
        if (next === "video") setVideoAuto(!videoAuto);
        else setMode(next);
      }
    } catch (reason) {
      if (generation.valid && lease.current())
        setError(t("settings.saveFailed", { error: errorMessage(reason) }));
    } finally {
      if (generation.valid && lease.current()) {
        savePending.current = false;
        setSaving(false);
      }
    }
  };

  const control = (
    <div ref={fields} className="space-y-1.5">
      {saving && <p role="status">{t("settings.savingReceive")}</p>}
      <AppSelect
        id={account ? undefined : "setting-attachment-receive"}
        data-testid={
          account ? "contact-attachment-receive" : "global-attachment-receive"
        }
        aria-busy={loading || saving}
        value={mode}
        onChange={(event) => void change(event.target.value as Mode)}
        disabled={!enabled || loading || loadFailed || saving || !mode}
        aria-label={
          account ? t("files.contactReceiveMode") : t("files.globalReceiveMode")
        }
        className="h-9 rounded-md border bg-background px-2 text-sm text-foreground"
      >
        {!mode && (
          <option value="">
            {loading ? t("common.loading") : t("files.receiveUnknown")}
          </option>
        )}
        {account && (
          <option value="inherit">{t("files.receiveInherit")}</option>
        )}
        <option value="ask">{t("files.receiveAsk")}</option>
        <option value="auto">{t("files.receiveAuto")}</option>
      </AppSelect>
      {!account && mode && (
        <>
          <label className="flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={videoAuto}
              disabled={!enabled || loading || loadFailed || saving}
              onChange={() => void change("video")}
            />
            {t("files.autoVideo")}
          </label>
          <p className="text-xs text-muted-foreground">
            {t("files.videoPolicy")}
          </p>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={!enabled || loading}
            onClick={() => {
              clearIdleMediaPreviews();
              setCleared(true);
            }}
          >
            {t("files.clearPreviews")}
          </Button>
          {cleared && (
            <p className="text-xs text-muted-foreground" role="status">
              {t("files.previewsCleared")}
            </p>
          )}
        </>
      )}
      {error && (
        <p role="alert" className="text-xs text-destructive">
          {loadFailed ? t("files.receiveLoadFailed", { error }) : error}
        </p>
      )}
      {loadFailed && (
        <Button
          variant="secondary"
          size="sm"
          onClick={() => {
            returnTo.current = "select";
            setLoading(true);
            setReload((value) => value + 1);
          }}
        >
          {t("contactVisibility.retry")}
        </Button>
      )}
    </div>
  );

  if (!account)
    return (
      <div
        className="flex items-center justify-between gap-4 py-3"
        data-testid="global-attachment-settings"
      >
        <div className="min-w-0">
          <div className="text-sm font-medium">
            {t("files.globalReceiveMode")}
          </div>
          <p className="text-xs text-muted-foreground">
            {t("files.receiveModeDesc")}
          </p>
        </div>
        {control}
      </div>
    );

  return (
    <Popover
      onOpenChange={(open) => {
        view.current.valid = false;
        if (open) setReload((value) => value + 1);
      }}
    >
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-testid="contact-settings-trigger"
          title={t("files.contactReceiveMode")}
          aria-label={t("files.receiveAction")}
          aria-description={t("files.contactReceiveMode")}
        >
          <FileDown className="h-4 w-4" />
          <span className="min-w-0">{t("files.receiveAction")}</span>
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-72 space-y-3">
        <div>
          <div className="text-sm font-medium">
            {t("files.contactReceiveMode")}
          </div>
          <p className="mt-1 text-xs text-muted-foreground">
            {t("files.contactReceiveDesc")}
          </p>
        </div>
        {control}
      </PopoverContent>
    </Popover>
  );
}
