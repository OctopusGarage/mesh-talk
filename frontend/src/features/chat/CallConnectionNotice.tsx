import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { PermissionLink } from "./DevicePermissions";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { CallFailureKind } from "@/store/calls";
import { DiagnosticsDialog } from "./chatViews";

const failureHints = {
  capture: "call.captureHint",
  connection: "call.connectionHint",
  runtime: "call.runtimeHint",
  timeout: "call.timeoutHint",
} as const satisfies Record<CallFailureKind, string>;

/** Explain current capability without treating a discovered route as a media guarantee. */
export function CallConnectionNotice({
  open,
  onOpenChange,
  unavailable = false,
  failureKind,
  video,
  detail,
  onRetry,
  returnFocus,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  unavailable?: boolean;
  video?: boolean;
  failureKind?: CallFailureKind | null;
  detail?: string | null;
  onRetry?: () => void;
  returnFocus?: () => void;
}) {
  const { t } = useTranslation();
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  useEffect(() => {
    if (!open) setDiagnosticsOpen(false);
  }, [open]);
  return (
    <>
      <Dialog open={open && !diagnosticsOpen} onOpenChange={onOpenChange}>
        <DialogContent
          onCloseAutoFocus={(event) => {
            if (returnFocus && !diagnosticsOpen) {
              event.preventDefault();
              returnFocus();
            }
          }}
        >
          <DialogHeader>
            <DialogTitle>
              {t(unavailable ? "call.unavailableTitle" : "call.failed")}
            </DialogTitle>
            <DialogDescription>
              {t(
                unavailable
                  ? "call.unavailableHint"
                  : failureHints[failureKind ?? "connection"],
              )}
            </DialogDescription>
          </DialogHeader>
          {!unavailable && failureKind === "capture" && (
            <div className="flex flex-wrap gap-2">
              <PermissionLink target="microphone" />
              {video && <PermissionLink target="camera" />}
            </div>
          )}
          {detail && (
            <details className="min-w-0 text-sm text-muted-foreground">
              <DisclosureSummary className="cursor-pointer">
                {t("call.technicalDetails")}
              </DisclosureSummary>
              <p className="mt-2 max-h-32 overflow-auto whitespace-pre-wrap break-words">
                {detail}
              </p>
            </details>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={() => onOpenChange(false)}>
              {t("common.close")}
            </Button>
            {failureKind !== "runtime" && (
              <Button
                variant="outline"
                {...DiagnosticsDialog.intent}
                data-testid="call-check-connection"
                onClick={() => {
                  setDiagnosticsOpen(true);
                }}
              >
                {t("call.checkConnection")}
              </Button>
            )}
            {onRetry && (
              <Button data-testid="call-retry" onClick={onRetry}>
                {t("call.retry")}
              </Button>
            )}
          </div>
        </DialogContent>
      </Dialog>
      {open && diagnosticsOpen && (
        <DiagnosticsDialog
          cancelLoad={() => setDiagnosticsOpen(false)}
          open
          onOpenChange={setDiagnosticsOpen}
          initialTab="help"
          onCloseAutoFocus={(event) => {
            if (open) {
              event.preventDefault();
              document
                .querySelector<HTMLButtonElement>(
                  '[data-testid="call-check-connection"]',
                )
                ?.focus();
            } else if (returnFocus) {
              event.preventDefault();
              returnFocus();
            }
          }}
        />
      )}
    </>
  );
}
