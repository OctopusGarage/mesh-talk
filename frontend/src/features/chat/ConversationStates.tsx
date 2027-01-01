import { useAppDisplayName } from "@/lib/appIconTheme";
import { useEffect, useState, useRef } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Logo } from "@/components/Logo";
import { CircleAlert, MessagesSquare } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { obs } from "@/lib/api";
import { useAsyncFeedback } from "./useAsyncFeedback";
import { useAuth } from "@/store/auth";
import { useContactPolicy } from "@/store/contactPolicy";
import { useChat } from "@/store/chat";
import { DiagnosticsDialog } from "./chatViews";
import { HiddenContactsDialog } from "./HiddenContactsDialog";
import { LinkDeviceDialog } from "./LinkDeviceDialog";
import { OfflineConnectDialog } from "./OfflineConnectDialog";

export function EmptyState() {
  const { t } = useTranslation();
  const accounts = useChat((s) => s.accounts);
  const channels = useChat((s) => s.channels);
  const favorites = useChat((s) => s.favorites);
  const hidden = useContactPolicy((s) => s.contacts);
  const policyLoaded = useContactPolicy((s) => s.loaded);
  const policyError = useContactPolicy((s) => s.error);
  const owner = useAuth((s) => s.user?.id);
  const visibleCount =
    channels.filter(
      (channel) =>
        !channel.previous_account && !favorites[channel.channel_id]?.hidden,
    ).length +
    (policyLoaded
      ? accounts.filter((account) => !hidden[account.account_id]).length
      : 0);
  const hasConversations = visibleCount > 0;
  const hiddenOnly = policyLoaded && !hasConversations && accounts.length > 0;
  const policyUnavailable = !policyLoaded && !hasConversations;
  const [guideOpen, setGuideOpen] = useState(false);
  const [connectOpen, setConnectOpen] = useState(false);
  const status = useRef<HTMLParagraphElement>(null);
  const finishGuide = () => {
    setGuideOpen(false);
    setConnectOpen(false);
  };
  const restoreGuideFocus = (event: Event) => {
    const target = status.current;
    if (!target || !(hasConversations || hiddenOnly || policyUnavailable))
      return;
    if (
      document.activeElement !== document.body &&
      document.activeElement?.isConnected &&
      !(
        event.target instanceof Element &&
        event.target.contains(document.activeElement)
      )
    )
      return;
    event.preventDefault();
    target.focus({ preventScroll: true });
  };
  return (
    <div className="conversation-welcome flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
      <div className="flex h-11 w-11 items-center justify-center rounded-lg bg-muted text-signal">
        <MessagesSquare className="h-5 w-5" />
      </div>
      <div>
        <p
          ref={status}
          tabIndex={-1}
          data-testid="conversation-welcome-status"
          role={policyUnavailable && policyError && owner ? "alert" : "status"}
          className="font-display text-base font-semibold tracking-tight"
        >
          {t(
            hasConversations
              ? "conversation.noneSelectedTitle"
              : policyUnavailable
                ? !owner
                  ? "contactVisibility.initializing"
                  : policyError
                    ? "contactVisibility.loadError"
                    : "redesign.loadingContacts"
                : hiddenOnly
                  ? "contactVisibility.allHidden"
                  : "redesign.noPeersTitle",
          )}
        </p>
        {hasConversations && (
          <p className="mt-1 text-[13px] leading-5 text-muted-foreground">
            {t("conversation.noneSelectedDesc")}
          </p>
        )}
        {!hasConversations && !hiddenOnly && !policyUnavailable && (
          <p className="mt-1 max-w-sm text-[13px] leading-5 text-muted-foreground">
            {t("redesign.noPeersBody")}
          </p>
        )}
      </div>
      {policyUnavailable && policyError && owner && (
        <Button
          type="button"
          onClick={() => void useContactPolicy.getState().load(owner)}
          variant="ghost"
          size="sm"
          className="h-auto min-h-8 whitespace-normal text-signal"
        >
          {t("contactVisibility.retry")}
        </Button>
      )}
      {hiddenOnly && <HiddenContactsDialog />}
      {!hasConversations && !hiddenOnly && !policyUnavailable && (
        <>
          <Button
            type="button"
            data-testid="empty-connect"
            onClick={() => setConnectOpen(true)}
          >
            {t("redesign.connectToSomeone")}
          </Button>
          <Button
            type="button"
            {...DiagnosticsDialog.intent}
            onClick={() => setGuideOpen(true)}
            variant="ghost"
            size="sm"
            className="h-auto min-h-8 whitespace-normal text-signal"
          >
            {t("redesign.connectionHelp")}
          </Button>
        </>
      )}
      {/* Discovery must not unmount the launcher while a phone is pairing. */}
      <LinkDeviceDialog welcome />
      {/* A discovery result can change the welcome state while the user
          still has a connection address or diagnostics open. */}
      {guideOpen && (
        <DiagnosticsDialog
          open
          cancelLoad={finishGuide}
          onCloseAutoFocus={restoreGuideFocus}
          onOpenChange={(next) => (next ? setGuideOpen(true) : finishGuide())}
          initialTab="help"
        />
      )}
      <OfflineConnectDialog
        open={connectOpen}
        onCloseAutoFocus={restoreGuideFocus}
        onOpenChange={(next) => (next ? setConnectOpen(true) : finishGuide())}
        includeSharedNetwork
      />
    </div>
  );
}

// Shown on first boot while the node's encrypted stores are still being unlocked in the
// background (the heavy argon2 KDF + store opens). The login invoke already returned, so
// this is a non-blocking "two-phase startup" state — not a frozen window.
export function UnlockingState() {
  const { t } = useTranslation();
  const [slow, setSlow] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  useEffect(() => {
    const id = window.setTimeout(() => setSlow(true), 15_000);
    return () => window.clearTimeout(id);
  }, []);
  return (
    <div
      role="status"
      className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center"
    >
      <div
        aria-hidden="true"
        className="unlock-orbit relative grid size-16 place-items-center text-signal"
      >
        <Logo size={34} />
      </div>
      <div>
        <p className="font-display text-lg font-semibold tracking-tight">
          {t("conversation.unlockingTitle")}
        </p>
        <p className="text-sm text-muted-foreground">
          {t("conversation.unlockingDesc")}
        </p>
        {slow && (
          <p className="mx-auto mt-3 max-w-sm text-sm leading-relaxed text-muted-foreground">
            {t("redesign.slowStartup")}
          </p>
        )}
      </div>
      {slow && (
        <>
          <Button
            type="button"
            {...DiagnosticsDialog.intent}
            onClick={() => setGuideOpen(true)}
            variant="ghost"
            size="sm"
            className="h-auto min-h-8 whitespace-normal text-signal"
          >
            {t("redesign.openConnection")}
          </Button>
          {guideOpen && (
            <DiagnosticsDialog
              open
              cancelLoad={() => setGuideOpen(false)}
              onOpenChange={setGuideOpen}
              initialTab="help"
            />
          )}
        </>
      )}
    </div>
  );
}

export function StartupFailureState() {
  const appName = useAppDisplayName();
  const { t } = useTranslation();
  const logs = useAsyncFeedback();
  const [guideOpen, setGuideOpen] = useState(false);
  const revealLogs = () =>
    logs.run(async () => revealItemInDir(await obs.logFile()));

  return (
    <div
      role="alert"
      className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center"
    >
      <div className="flex h-12 w-12 items-center justify-center rounded-lg border border-destructive/30 bg-destructive/5 text-destructive">
        <CircleAlert className="h-6 w-6" aria-hidden="true" />
      </div>
      <div className="max-w-md">
        <p className="font-display text-lg font-semibold tracking-tight">
          {t("conversation.startFailedTitle", { appName })}
        </p>
        <p className="mt-1 text-sm leading-relaxed text-muted-foreground">
          {t("conversation.startFailedDesc")}
          {logs.error && (
            <span className="block break-words text-destructive">
              {t("diagnostics.actionFailed", { error: logs.error })}
            </span>
          )}
        </p>
      </div>
      <div className="flex flex-wrap items-center justify-center gap-2">
        <Button
          type="button"
          disabled={logs.busy}
          aria-busy={logs.busy}
          onClick={() => void revealLogs()}
          variant="default"
          size="sm"
          className="h-auto min-h-8 whitespace-normal text-signal"
        >
          {t(logs.busy ? "common.loading" : "diagnostics.revealLogs")}
        </Button>
        <Button
          type="button"
          variant="outline"
          {...DiagnosticsDialog.intent}
          onClick={() => setGuideOpen(true)}
          className="h-auto min-h-9 whitespace-normal"
        >
          {t("redesign.openConnection")}
        </Button>
      </div>
      {guideOpen && (
        <DiagnosticsDialog
          open
          cancelLoad={() => setGuideOpen(false)}
          onOpenChange={setGuideOpen}
          initialTab="help"
        />
      )}
    </div>
  );
}
