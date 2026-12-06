import { useEffect, useRef, useState } from "react";
import { QRCodeSVG } from "qrcode.react";
import { useTranslation } from "react-i18next";
import {
  accountTotp,
  type TotpSetup,
  type TotpStatus,
} from "@/lib/api/accountTotp";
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
  const [error, setError] = useState(false);
  const [pending, setPending] = useState(false);
  const alive = useRef(true);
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
    setError(false);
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
          setSetup(null);
          setCode("");
          setStep(1);
          setSaved(false);
          await accountTotp.cancel(lease.owner);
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
        const value = await accountTotp.status(lease.owner);
        if (current()) setStatus(value);
      }
    } catch {
      if (current()) {
        setError(true);
        if (action === "confirm") {
          setCode("");
        }
      }
    } finally {
      if (current()) setBusy(false);
    }
  };
  useEffect(() => {
    void run("status"); /* One read per mounted session; no polling. */
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const download = async () => {
    const lease = captureRuntimeOwner();
    if (!lease.owner || busy) return;
    setBusy(true);
    setError(false);
    try {
      const written = await accountTotp.saveRecovery(lease.owner);
      if (alive.current && lease.current() && written) setSaved(true);
    } catch {
      if (alive.current && lease.current()) setError(true);
    } finally {
      if (alive.current && lease.current()) setBusy(false);
    }
  };
  return (
    <section className="space-y-3 border-t py-4">
      <h3>{t("totp.title")}</h3>
      <p className="text-xs text-muted-foreground">{t("totp.scope")}</p>
      <p role="status">
        {status
          ? t(status.enabled ? "totp.on" : "totp.off")
          : t("common.loading")}
      </p>
      {error && (
        <p role="alert">
          {t(setup && step === 3 ? "totp.retryCode" : "totp.failed")}
        </p>
      )}
      {pending && <p role="status">{t("totp.pending")}</p>}
      {setup && (
        <div className="space-y-3 rounded-lg border p-4">
          <h4 aria-live="polite" className="font-medium">
            <span className="mr-2 text-xs text-muted-foreground">
              {step} / 3
            </span>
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
                <summary className="cursor-pointer text-sm">
                  {t("totp.seed")}
                </summary>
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
                aria-describedby="account-totp-help"
                autoFocus
                inputMode="numeric"
                autoComplete="one-time-code"
                maxLength={6}
                value={code}
                onChange={(e) => setCode(e.target.value)}
              />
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
                  setError(false);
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
                  setError(false);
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
      {status?.enabled && !setup && (
        <label className="block space-y-2 text-sm">
          <span>{t("totp.required")}</span>
          <Input
            autoComplete="one-time-code"
            value={code}
            onChange={(e) => setCode(e.target.value)}
          />
        </label>
      )}
      {setup
        ? null
        : status && (
            <Button
              disabled={busy || (status.enabled && !code.trim())}
              onClick={() => void run(status.enabled ? "disable" : "begin")}
            >
              {t(status.enabled ? "totp.disable" : "totp.enable")}
            </Button>
          )}
      {(pending || (error && !setup)) && (
        <Button
          disabled={busy}
          onClick={() => void run(pending ? "retry" : "status")}
        >
          {t("contactVisibility.retry")}
        </Button>
      )}
    </section>
  );
}
