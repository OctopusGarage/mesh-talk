import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useEffect, useRef, useState } from "react";
import { CircleAlert, Shield, ShieldCheck } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { QRCodeSVG } from "qrcode.react";
import { useTranslation } from "react-i18next";
import {
  accountTotp,
  type TotpSetup,
  type TotpStatus,
} from "@/lib/api/accountTotp";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import { errorKind } from "@/lib/error";
import { captureRuntimeOwner } from "@/store/ownership";
import { useChat } from "@/store/chat";
import { useAuth } from "@/store/auth";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

export function AccountTotpSettings() {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const run = useChat((s) => s.runEpoch);
  const identity = useChat((s) => s.identityEpoch);
  return (
    <AccountTotpSession key={`${owner}:${generation}:${run}:${identity}`} />
  );
}
function AccountTotpSession() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<TotpStatus | null>(null);
  const [setup, setSetup] = useState<TotpSetup | null>(null);
  const [code, setCode] = useState("");
  const [step, setStep] = useState<1 | 2 | 3>(1);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [retryBegin, setRetryBegin] = useState(false);
  const [pending, setPending] = useState(false);
  const [disabling, setDisabling] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const readRefresh = useRef(-1);
  const alive = useRef(true);
  const codeInput = useRef<HTMLInputElement>(null);
  const invalidCode = error === "totp.retryCode";
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const run = async (
    action: "status" | "begin" | "confirm" | "disable" | "cancel" | "retry",
  ) => {
    const lease = captureRuntimeOwner();
    if (!lease.owner || busy) return;
    const current = () => alive.current && lease.current();
    setBusy(true);
    setError(null);
    setRetryBegin(false);
    let readingStatus = action === "status";
    try {
      if (action === "begin") {
        const value = await accountTotp.begin(lease.owner);
        if (current()) {
          setSetup(value);
          setStep(1);
          setSaved(false);
          setCode("");
        }
      } else {
        if (action === "cancel") {
          await accountTotp.cancel(lease.owner);
          if (!current()) return;
          setSetup(null);
          setCode("");
          setStep(1);
          setSaved(false);
        } else if (action !== "status") {
          const result =
            action === "retry"
              ? await accountTotp.retry(lease.owner)
              : await accountTotp[action](lease.owner, code.trim());
          if (current()) {
            setPending(result.sync_pending);
            setSetup(null);
            setCode("");
            setStep(1);
            setSaved(false);
          }
        }
        readingStatus = true;
        const value = await accountTotp.status(lease.owner);
        if (current()) {
          setStatus(value);
          if (value.enabled && setup) {
            setSetup(null);
            setCode("");
            setSaved(false);
          }
          if (!value.enabled) setDisabling(false);
        }
      }
    } catch (cause) {
      if (current()) {
        const kind = errorKind(cause);
        if (kind === "authentication-canceled") return;
        if (kind === "totp-already-enabled") {
          setSetup(null);
          setCode("");
          setStatus(null);
          setRefresh((value) => value + 1);
          return;
        }
        if (action === "disable" && !readingStatus) {
          // The account policy may already have changed here or on a linked device.
          try {
            const observed = await accountTotp.status(lease.owner);
            if (!current()) return;
            setStatus(observed);
            if (!observed.enabled) {
              setCode("");
              setDisabling(false);
              setError(null);
              return;
            }
          } catch {
            if (current()) {
              setStatus(null);
              setCode("");
              setDisabling(false);
              setError("totp.statusFailed");
            }
            return;
          }
        }
        if (readingStatus) setStatus(null);
        const expired = kind === "enrollment-expired";
        if (expired) setSetup(null);
        if (action === "confirm" && kind !== "auth") setCode("");
        setRetryBegin(!readingStatus && (action === "begin" || expired));
        if (readingStatus) setError("totp.statusFailed");
        else if (kind === "auth") setError("totp.passwordFailed");
        else if (expired) setError("totp.expired");
        else if (kind === "invalid-enrollment-code") {
          setError("totp.retryCode");
          codeInput.current?.focus();
        } else if (kind === "authorization" || kind === "not-started")
          setError("totp.sessionChanged");
        else if (action === "begin") setError("totp.beginFailed");
        else setError("totp.failed");
      }
    } finally {
      if (current()) setBusy(false);
    }
  };
  useEffect(() => {
    const lease = captureRuntimeOwner();
    return subscribeSyncInvalidation((change) => {
      if (
        change.kind === "account_profile" &&
        change.owner === lease.owner &&
        lease.current()
      )
        setRefresh((value) => value + 1);
    });
  }, []);
  useEffect(() => {
    if (busy || readRefresh.current === refresh) return;
    readRefresh.current = refresh;
    void run("status");
    // Coalesce account-profile changes while a native operation is in flight.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [busy, refresh]);
  const download = async () => {
    const lease = captureRuntimeOwner();
    if (!lease.owner || busy) return;
    setBusy(true);
    setError(null);
    try {
      const written = await accountTotp.saveRecovery(lease.owner);
      if (alive.current && lease.current() && written) setSaved(true);
    } catch (cause) {
      if (alive.current && lease.current()) {
        if (errorKind(cause) === "enrollment-expired") {
          setSetup(null);
          setRetryBegin(true);
          setError("totp.expired");
        } else setError("totp.failed");
      }
    } finally {
      if (alive.current && lease.current()) setBusy(false);
    }
  };
  return (
    <section
      id="setting-authenticator"
      tabIndex={-1}
      className="space-y-3 border-t py-4"
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
        <h3 className="text-sm font-semibold">{t("totp.title")}</h3>
        <span role="status" className="inline-flex">
          <Badge
            className={
              setup || status?.enabled
                ? "gap-1.5 bg-primary/10 text-primary"
                : "gap-1.5 bg-muted text-muted-foreground"
            }
          >
            {status?.enabled ? (
              <ShieldCheck aria-hidden="true" className="size-3.5" />
            ) : (
              <Shield aria-hidden="true" className="size-3.5" />
            )}
            {setup
              ? `${step} / 3`
              : status
                ? t(status.enabled ? "totp.on" : "totp.off")
                : t("common.loading")}
          </Badge>
        </span>
      </div>
      <p className="text-xs leading-relaxed text-muted-foreground">
        {t(status?.enabled ? "totp.shared" : "totp.scope")}
      </p>
      {error && !invalidCode && (
        <p
          role="alert"
          className="flex items-start gap-2 text-sm font-medium text-destructive"
        >
          <CircleAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
          {t(error)}
        </p>
      )}
      {pending && <p role="status">{t("totp.pending")}</p>}
      {setup && (
        <div className="space-y-3 rounded-lg border p-4">
          <h4 aria-live="polite" className="font-medium">
            {t(
              step === 1
                ? "totp.addApp"
                : step === 2
                  ? "totp.saveCodes"
                  : "totp.verify",
            )}
          </h4>
          {step === 1 && (
            <>
              <p className="text-sm">{t("totp.scan")}</p>
              <div className="w-fit rounded-md bg-white p-4">
                <QRCodeSVG value={setup.otpauth_uri} size={160} />
              </div>
              <details>
                <DisclosureSummary className="cursor-pointer text-sm">
                  {t("totp.seed")}
                </DisclosureSummary>
                <p className="my-2 text-sm">{t("totp.manualHelp")}</p>
                <code className="break-all select-all">
                  {setup.manual_seed}
                </code>
              </details>
            </>
          )}
          {step === 2 && (
            <>
              <p className="text-sm">{t("totp.recovery")}</p>
              <ul className="grid min-w-0 grid-cols-1 divide-y rounded-md bg-muted px-3 font-mono text-sm">
                {setup.recovery_codes.map((value) => (
                  <li
                    key={value}
                    className="min-w-0 select-all break-all py-2 leading-relaxed"
                  >
                    {value}
                  </li>
                ))}
              </ul>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => void download()}
              >
                {t("totp.download")}
              </Button>
              {saved && <p role="status">{t("totp.saved")}</p>}
            </>
          )}
          {step === 3 && (
            <div className="space-y-2 text-sm">
              <label htmlFor="account-totp-confirm" className="font-medium">
                {t("totp.sixDigits")}
              </label>
              <p id="account-totp-help">{t("totp.codeHelp")}</p>
              <Input
                id="account-totp-confirm"
                ref={codeInput}
                readOnly={busy}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" || event.nativeEvent.isComposing)
                    return;
                  event.preventDefault();
                  if (!busy && !event.repeat && /^\d{6}$/.test(code))
                    void run("confirm");
                }}
                aria-invalid={invalidCode || undefined}
                aria-describedby={
                  invalidCode
                    ? "account-totp-error account-totp-help"
                    : "account-totp-help"
                }
                className={
                  invalidCode
                    ? "max-w-40 font-mono tracking-[0.22em] border-destructive hover:border-destructive focus-visible:border-destructive focus-visible:ring-destructive/30"
                    : "max-w-40 font-mono tracking-[0.22em]"
                }
                autoFocus
                inputMode="numeric"
                autoComplete="one-time-code"
                maxLength={6}
                value={code}
                onChange={(e) => {
                  setCode(e.target.value);
                  if (invalidCode) setError(null);
                }}
              />
              {invalidCode && (
                <p
                  id="account-totp-error"
                  role="alert"
                  className="flex items-start gap-2 rounded-md bg-destructive/10 px-3 py-2 text-sm font-medium text-destructive"
                >
                  <CircleAlert
                    aria-hidden="true"
                    className="mt-0.5 size-4 shrink-0"
                  />
                  {t("totp.retryCode")}
                </p>
              )}
            </div>
          )}
          <div className="flex flex-wrap gap-2">
            {step > 1 && (
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => {
                  setStep(step === 3 ? 2 : 1);
                  setCode("");
                  setError(null);
                }}
              >
                {t("totp.back")}
              </Button>
            )}
            {step < 3 ? (
              <Button
                disabled={busy}
                onClick={() => {
                  setStep(step === 1 ? 2 : 3);
                  setError(null);
                }}
              >
                {t(step === 1 ? "totp.next" : "totp.ack")}
              </Button>
            ) : (
              <Button
                disabled={busy || !/^\d{6}$/.test(code)}
                onClick={() => void run("confirm")}
              >
                {t("totp.confirm")}
              </Button>
            )}
            <Button
              variant="ghost"
              disabled={busy}
              onClick={() => void run("cancel")}
            >
              {t("common.cancel")}
            </Button>
          </div>
        </div>
      )}
      {status?.enabled && disabling && !setup && (
        <label className="block space-y-2 text-sm">
          <span>{t("totp.required")}</span>
          <Input
            autoFocus
            className="max-w-72 font-mono"
            autoComplete="one-time-code"
            value={code}
            onChange={(e) => setCode(e.target.value)}
          />
        </label>
      )}
      {setup || retryBegin
        ? null
        : status && (
            <Button
              variant={status.enabled && !disabling ? "outline" : "default"}
              size="sm"
              disabled={busy || (status.enabled && disabling && !code.trim())}
              onClick={() => {
                if (status.enabled && !disabling) setDisabling(true);
                else void run(status.enabled ? "disable" : "begin");
              }}
            >
              {t(status.enabled ? "totp.disable" : "totp.enable")}
            </Button>
          )}
      {disabling && status?.enabled && (
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => {
            setDisabling(false);
            setCode("");
            setError(null);
          }}
        >
          {t("common.cancel")}
        </Button>
      )}
      {(pending || (error && !setup && !disabling)) && (
        <Button
          disabled={busy}
          onClick={() =>
            void run(retryBegin ? "begin" : pending ? "retry" : "status")
          }
        >
          {t(
            retryBegin
              ? error === "totp.passwordFailed"
                ? "totp.reenterPassword"
                : "totp.enable"
              : "contactVisibility.retry",
          )}
        </Button>
      )}
    </section>
  );
}
