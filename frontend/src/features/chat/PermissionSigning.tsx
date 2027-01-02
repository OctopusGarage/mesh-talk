import { ShieldCheck, LoaderCircle } from "lucide-react";
import { useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  permissionSigning,
  type SigningState,
} from "@/lib/api/permissionSigning";
import { startTrackedRead } from "@/lib/readDeadline";
import { SettingsRow } from "./settings/primitives";

type View = {
  state?: SigningState | "unknown";
  busy?: boolean;
  error?: string;
};

// A Keychain prompt may outlive the Settings page. Share the in-flight
// operation, discard idle observations, and never persist permission flags.
let view: View = {};
const listeners = new Set<() => void>();
let reading = false;
let generation = 0;
function publish(next: View) {
  view = next.busy || listeners.size ? next : {};
  listeners.forEach((listener) => listener());
}
function refresh() {
  if (!listeners.size || reading || view.busy) return;
  reading = true;
  const visit = generation;
  const request = startTrackedRead(permissionSigning.status);
  void request.result.then(
    (state) => {
      if (visit === generation) publish({ state });
    },
    () => {
      if (visit === generation) publish({ state: "unknown" });
    },
  );
  void request.settled.then(() => {
    reading = false;
    if (visit !== generation && !view.state) refresh();
  });
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) {
    window.addEventListener("focus", refresh);
    refresh();
  }
  return () => {
    listeners.delete(listener);
    if (!listeners.size) {
      window.removeEventListener("focus", refresh);
      generation++;
      if (!view.busy) view = {};
    }
  };
}
const snapshot = () => view;

async function change(state: View["state"]) {
  if (!state || state !== view.state || view.busy) return;
  const visit = ++generation;
  publish({ state, busy: true });
  let next = state;
  try {
    const { prepareUpdateRestart } = await import("@/store/updateRestart");
    const ready = await prepareUpdateRestart();
    if (visit !== generation) return;
    ready();
    if (state === "off" || state === "on" || state === "repair") {
      next = await permissionSigning.change(state === "off");
      if (next === "cleanup") return;
    }
    // A macOS prompt can take minutes. Leave restart to the user if work
    // resumed, the page closed, or the draft changed while signing.
    if (next !== "restart" && next !== "cleanup") return;
    if (visit !== generation) return;
    ready();
    await permissionSigning.restart();
  } catch (error) {
    const message =
      error instanceof Error
        ? error.message
        : error === "cancelled"
          ? undefined
          : error === "cleanup"
            ? "permissions.signing.cleanup"
            : error === "busy"
              ? "permissions.signing.busy"
              : "permissions.signing.failed";
    publish({ state: next, error: message });
    return;
  } finally {
    if (view.busy) publish({ state: next });
  }
}

export function PermissionSigning() {
  const { t } = useTranslation();
  const { state, busy, error } = useSyncExternalStore(
    subscribe,
    snapshot,
    snapshot,
  );
  const [confirm, setConfirm] = useState<SigningState>();
  if (!state || state === "unavailable") return null;
  const enable = state === "off";
  const restart = state === "restart" || state === "cleanup";
  const retry = state === "unknown";
  const action = retry
    ? "common.retry"
    : restart
      ? "permissions.signing.restartAction"
      : enable
        ? "permissions.enable"
        : "permissions.signing.remove";
  return (
    <>
      <SettingsRow
        id="permission-signing"
        icon={<ShieldCheck className="size-4" />}
        title={t("permissions.signing.title")}
        desc={
          <span
            role="status"
            className={
              state === "on"
                ? "text-emerald-700 dark:text-emerald-400"
                : undefined
            }
          >
            {t(retry ? "common.loadFailed" : "permissions.signing." + state)}
          </span>
        }
        reason={
          error && (
            <span role="alert">
              {error.startsWith("permissions.signing.") ? t(error) : error}
            </span>
          )
        }
        control={
          <Button
            id="permission-signing"
            variant={state === "on" ? "ghost" : "outline"}
            size="sm"
            disabled={busy}
            onClick={() => {
              if (retry) refresh();
              else if (restart) void change(state);
              else setConfirm(state);
            }}
          >
            {busy && (
              <LoaderCircle
                aria-hidden
                className="size-4 animate-spin motion-reduce:animate-none"
              />
            )}
            {t(busy ? "permissions.signing.working" : action)}
          </Button>
        }
      />
      <Dialog
        open={!!confirm && confirm === state}
        onOpenChange={(open) => {
          if (!open) setConfirm(undefined);
        }}
      >
        <DialogContent className="max-w-sm">
          <DialogTitle>
            {t(
              enable
                ? "permissions.signing.title"
                : "permissions.signing.remove",
            )}
          </DialogTitle>
          <DialogDescription>
            {t(
              enable
                ? "permissions.signing.enableHelp"
                : "permissions.signing.removeHelp",
            )}
          </DialogDescription>
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={() => setConfirm(undefined)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant={enable ? "default" : "destructive"}
              onClick={() => {
                setConfirm(undefined);
                void change(confirm);
              }}
            >
              {t(
                enable
                  ? "permissions.signing.enableAction"
                  : "permissions.signing.removeAction",
              )}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
