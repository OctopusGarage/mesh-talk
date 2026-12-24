import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { googleDrive } from "@/lib/api/googleDrive";
import { errorMessage } from "@/lib/error";

/** View connections retire on unmount; remembered native grants survive closing. */
export function GoogleDriveConnection({
  connectionId,
  onConnected,
  onDisconnecting,
  onDisconnected,
  disabled = false,
}: {
  connectionId: string;
  onConnected: (source: "resume" | "connect") => void;
  onDisconnecting?: () => void;
  onDisconnected?: () => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const [canceling, setCanceling] = useState(false);
  const [cancelled, setCancelled] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [available, setAvailable] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [resuming, setResuming] = useState(true);
  const [forgetFailed, setForgetFailed] = useState(false);
  const [connected, setConnected] = useState(false);
  const [error, setError] = useState("");
  const connectButton = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  useEffect(() => {
    if (restoreFocus.current && !busy && !disabled && !connected) {
      restoreFocus.current = false;
      connectButton.current?.focus();
    }
  }, [busy, disabled, connected]);
  const lifetime = useRef(0);
  const pending = useRef(false);
  const callbacks = useRef({ onConnected, onDisconnected });
  useEffect(() => {
    callbacks.current = { onConnected, onDisconnected };
  });
  useEffect(() => {
    const run = ++lifetime.current;
    setConnected(false);
    setForgetFailed(false);
    setCanceling(false);
    setCancelled(false);
    setResuming(true);
    setConnectFailed(false);
    setBusy(false);
    setAvailable(null);
    setError("");
    pending.current = true;
    void (async () => {
      try {
        const value = await googleDrive.available();
        if (run !== lifetime.current) return;
        setAvailable(value);
        if (value && (await googleDrive.resume(connectionId))) {
          if (run !== lifetime.current) return;
          setConnected(true);
          callbacks.current.onConnected("resume");
        }
      } catch (cause) {
        if (run === lifetime.current) setError(errorMessage(cause));
      } finally {
        if (run === lifetime.current) {
          pending.current = false;
          setResuming(false);
        }
      }
    })();
    return () => {
      lifetime.current = lifetime.current + 1;
      void googleDrive.disconnect(connectionId).catch(() => {});
    };
  }, [connectionId, attempt]);
  const [connectFailed, setConnectFailed] = useState(false);
  const connect = async () => {
    if (pending.current) return;
    pending.current = true;
    const run = lifetime.current;
    setBusy(true);
    setCancelled(false);
    setConnectFailed(false);
    setError("");
    try {
      await googleDrive.connect(connectionId);
      if (run === lifetime.current) {
        setConnected(true);
        callbacks.current.onConnected("connect");
      }
    } catch (cause) {
      if (run === lifetime.current) {
        setConnectFailed(true);
        setError(errorMessage(cause));
      }
    } finally {
      if (run === lifetime.current) {
        pending.current = false;
        setBusy(false);
      }
    }
  };
  return (
    <div className="space-y-2">
      {available === false ? (
        <p role="status" className="text-xs text-muted-foreground">
          {t("drive.unavailable")}
        </p>
      ) : resuming ? (
        <p role="status" className="text-xs text-muted-foreground">
          {t("drive.checkingConnection")}
        </p>
      ) : connected || forgetFailed ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p role="status" className="text-xs">
            {t(forgetFailed ? "drive.forgetFailed" : "drive.connected")}
          </p>
          <Button
            variant="ghost"
            size="sm"
            disabled={disabled || busy}
            onClick={() => {
              if (pending.current) return;
              pending.current = true;
              const run = lifetime.current;
              setBusy(true);
              setError("");
              onDisconnecting?.();
              void googleDrive
                .forget(connectionId)
                .then(
                  () => {
                    if (run === lifetime.current) {
                      setConnected(false);
                      setForgetFailed(false);
                      restoreFocus.current = true;
                      if (connected) callbacks.current.onDisconnected?.();
                    }
                  },
                  (cause) => {
                    if (run !== lifetime.current) return;
                    // Native forget retires live connections before deleting the grant.
                    setConnected(false);
                    setForgetFailed(true);
                    setError(errorMessage(cause));
                    if (connected) callbacks.current.onDisconnected?.();
                  },
                )
                .finally(() => {
                  if (run === lifetime.current) {
                    pending.current = false;
                    setBusy(false);
                  }
                });
            }}
          >
            {t(forgetFailed ? "common.retry" : "drive.reconnect")}
          </Button>
        </div>
      ) : (
        <Button
          variant="secondary"
          size="sm"
          ref={connectButton}
          disabled={disabled || busy || available !== true}
          onClick={() => void connect()}
        >
          {busy ? t("drive.connecting") : t("drive.connect")}
        </Button>
      )}
      {!resuming && !connected && !forgetFailed && !busy && error && (
        <Button
          variant="outline"
          size="sm"
          disabled={disabled || busy}
          onClick={() =>
            connectFailed ? void connect() : setAttempt((value) => value + 1)
          }
        >
          {t("contactVisibility.retry")}
        </Button>
      )}
      {busy && !connected && !forgetFailed && (
        <Button
          variant="outline"
          size="sm"
          disabled={canceling}
          onClick={() => {
            restoreFocus.current = true;
            setCanceling(true);
            const run = ++lifetime.current;
            void googleDrive
              .disconnect(connectionId)
              .then(() => {
                if (run === lifetime.current) {
                  setCancelled(true);
                  setError("");
                  pending.current = false;
                  setBusy(false);
                }
              })
              .catch((cause) => {
                if (run === lifetime.current) setError(errorMessage(cause));
              })
              .finally(() => {
                if (run === lifetime.current) {
                  // An unresolved native authorization still owns this ID.
                  // Leave Cancel available for retry until disconnect succeeds.
                  setCanceling(false);
                }
              });
          }}
        >
          {t("common.cancel")}
        </Button>
      )}
      {cancelled && <p role="status">{t("drive.cancelled")}</p>}
      {error && (
        <p role="alert" className="break-words text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}
