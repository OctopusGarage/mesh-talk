import { useEffect, useState } from "react";
import { auth } from "@/lib/api/auth";
import { CircleAlert, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { deferredView } from "./deferredView";
const DataRecoverySettings = deferredView<
  NonNullable<
    Parameters<typeof import("./DataRecoverySettings").DataRecoverySettings>[0]
  >
>(async () => (await import("./DataRecoverySettings")).DataRecoverySettings);

/** Session-local guidance. Password storage and portable recovery are separate promises. */
export function AccountProtectionNotice({
  onReturnToChat,
}: {
  onReturnToChat?: () => void;
}) {
  const { t } = useTranslation();
  const unconfirmed = useAuth((s) => s.registrationUnconfirmed);
  const owner = useAuth((s) => s.user?.id);
  const login = useAuth((s) => s.loginOperation);
  // The marker can outlive a cancelled factor, a renderer or a whole
  // process. Only this installed session may display its owner's reminder.
  useEffect(() => {
    if (!owner || useAuth.getState().registrationUnconfirmed) return;
    let current = true;
    void auth
      .enrollmentRegistrationNotice(owner, false)
      .then((show) => {
        const state = useAuth.getState();
        if (
          current &&
          show &&
          state.user?.id === owner &&
          state.loginOperation === login
        )
          useAuth.setState({ registrationUnconfirmed: true });
      })
      .catch(() => {
        /* Leave the native reminder intact for the next login. */
      });
    return () => {
      current = false;
    };
  }, [owner, login]);
  const newAccount = useAuth((s) => s.newAccount);
  const saved = useAuth((s) => s.savedSession);
  const dismiss = useAuth((s) => s.dismissProtection);
  const dismissBackup = useAuth((s) => s.dismissBackupReminder);
  const retry = useAuth((s) => s.retrySavedSession);
  const ready = useChat((s) => s.ready);
  const [backupOpen, setBackupOpen] = useState(false);
  const [backupCompleted, setBackupCompleted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [retryError, setRetryError] = useState(false);
  const [retried, setRetried] = useState(false);
  if (!newAccount && !unconfirmed && saved !== "failed")
    return retried && saved === "saved" ? (
      <p className="sr-only" role="status">
        {t("login.savedOnDevice")}
      </p>
    ) : null;
  const failed = saved === "failed";
  return (
    <section
      aria-label={t("login.protectTitle")}
      data-testid="account-protection"
      className="max-h-[45vh] shrink-0 overflow-y-auto border-b border-border bg-card px-5 pb-4 pt-9 text-sm text-foreground"
    >
      <div className="mx-auto flex max-w-3xl items-start gap-3">
        {failed || unconfirmed ? (
          <CircleAlert className="mt-0.5 h-5 w-5 shrink-0" aria-hidden="true" />
        ) : (
          <ShieldCheck className="mt-0.5 h-5 w-5 shrink-0" aria-hidden="true" />
        )}
        <div className="min-w-0 flex-1 space-y-2">
          <h2 className="font-semibold">{t("login.protectTitle")}</h2>
          {unconfirmed && (
            <p role="alert" className="leading-5">
              {t("deviceEnrollment.registrationUnknown")}
            </p>
          )}
          {(failed || !unconfirmed) && (
            <p role="status" className="leading-5">
              {t(
                failed
                  ? "login.saveFailed"
                  : saved === "saved"
                    ? "login.savedOnDevice"
                    : saved === "disabled"
                      ? "login.notSaved"
                      : "login.saveUnknown",
              )}
            </p>
          )}
          {newAccount && (
            <p className="text-xs leading-5 text-foreground/80">
              {t("login.backupGuidance")}
            </p>
          )}
          {failed && !ready && (
            <p role="status" className="text-xs">
              {t("login.retryWhenReady")}
            </p>
          )}
          {retryError && (
            <p role="alert" className="text-sm text-destructive">
              {t("login.retrySaveFailed")}
            </p>
          )}
          <div className="flex flex-wrap items-center gap-2">
            {failed && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy || !ready}
                onClick={async (event) => {
                  const restore =
                    event.currentTarget === document.activeElement;
                  setBusy(true);
                  setRetryError(false);
                  try {
                    const success = await retry();
                    setRetryError(!success);
                    setRetried(success);
                    if (
                      success &&
                      restore &&
                      !newAccount &&
                      document.activeElement === document.body
                    )
                      onReturnToChat?.();
                  } catch {
                    setRetryError(true);
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                {t(busy ? "login.savingCredential" : "login.retrySave")}
              </Button>
            )}
            {newAccount && (
              <DataRecoverySettings
                enabled={ready}
                open={backupOpen}
                onBackupCreated={() => setBackupCompleted(true)}
                onOpenChange={(open) => {
                  setBackupOpen(open);
                  // Keep the verified completion visible until the user closes
                  // it; a successful backup must not dismiss a credential failure.
                  if (!open && backupCompleted) dismissBackup();
                }}
              />
            )}
            <Button
              data-testid="account-protection-later"
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={(event) => {
                const restore = document.activeElement === event.currentTarget;
                if (unconfirmed && owner)
                  void auth
                    .enrollmentRegistrationNotice(owner, true)
                    .catch(() => {
                      /* A failed dismissal will be shown on the next login. */
                    });
                dismiss();
                if (restore) onReturnToChat?.();
              }}
            >
              {t(newAccount ? "login.protectLater" : "common.dismiss")}
            </Button>
          </div>
        </div>
      </div>
    </section>
  );
}
