import { useEffect, useRef, useState, type ComponentType } from "react";
import { useTranslation } from "react-i18next";
import { scheduleRefreshDeadline } from "@/lib/recoveryRefresh";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  type DialogFrame,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

// A module holds code only. Props, media, permissions and IPC stay in the
// mounted view. Intent and opening share a single import, including on retry.
export function deferredView<P extends object>(
  load: () => Promise<ComponentType<P>>,
  frame?: DialogFrame,
  dialogOwner: "fallback" | "trigger" | "page" = "fallback",
) {
  type View = ComponentType<P>;
  let ready: View | undefined;
  let pending: Promise<View> | undefined;
  function request() {
    if (ready) return Promise.resolve(ready);
    return (pending ??= Promise.resolve()
      .then(load)
      .then((view) => {
        ready = view;
        return view;
      })
      .finally(() => {
        pending = undefined;
      }));
  }
  const warm = () =>
    request().then(
      () => {},
      () => {},
    );
  function Deferred(
    props: P & { cancelLoad?: () => void; onLoadCancelFocus?: () => void },
  ) {
    const { t } = useTranslation();
    const [View, setView] = useState<View | undefined>(() => ready);
    const [failed, setFailed] = useState(false);
    const [slow, setSlow] = useState(false);
    useEffect(() => {
      if (View || failed) return;
      let active = true;
      const cancel = scheduleRefreshDeadline(200, () => setSlow(true));
      void request().then(
        (component) => {
          if (active) setView(() => component);
        },
        () => {
          if (active) setFailed(true);
        },
      );
      return () => {
        active = false;
        cancel();
      };
    }, [View, failed]);
    const { cancelLoad, onLoadCancelFocus, ...rest } = props;
    const cancelled = useRef(false);
    const [returnTarget] = useState(() => document.activeElement);
    useEffect(() => {
      if (!cancelLoad || View || failed || slow || dialogOwner === "page")
        return;
      // During the short import grace period there is no dialog to own Escape.
      const escape = (event: KeyboardEvent) => {
        if (
          event.key !== "Escape" ||
          event.defaultPrevented ||
          event.isComposing ||
          event.keyCode === 229
        )
          return;
        const active = document.activeElement;
        if (
          active !== returnTarget &&
          active !== document.body &&
          active?.closest('[role="dialog"],[role="menu"]')
        )
          return;
        event.preventDefault();
        event.stopPropagation();
        cancelLoad();
        if (active === document.body || active === returnTarget)
          onLoadCancelFocus?.();
      };
      window.addEventListener("keydown", escape, true);
      return () => window.removeEventListener("keydown", escape, true);
    }, [View, cancelLoad, failed, slow, returnTarget, onLoadCancelFocus]);
    if (View) return <View {...(rest as P)} />;
    if (!failed && !slow) return null;
    const label = t(failed ? "common.loadFailed" : "common.loading");
    const retry = failed && (
      <Button
        variant="outline"
        onClick={(event) => {
          if (dialogOwner === "page") {
            setSlow(true);
            event.currentTarget
              .closest<HTMLElement>('[data-active-workspace="true"]')
              ?.focus({ preventScroll: true });
          }
          if (dialogOwner !== "page") setSlow(false);
          setFailed(false);
        }}
      >
        {t("common.retry")}
      </Button>
    );
    if (!cancelLoad || dialogOwner === "page")
      return (
        <div
          role={failed ? "alert" : "status"}
          onKeyDown={(e) => {
            if (
              cancelLoad &&
              e.key === "Escape" &&
              !e.defaultPrevented &&
              !e.nativeEvent.isComposing
            ) {
              e.preventDefault();
              cancelLoad();
            }
          }}
        >
          {label} {retry}
          {cancelLoad && (
            <Button onClick={cancelLoad}>{t("common.back")}</Button>
          )}
        </div>
      );
    // Shortcut dialogs already own a trigger. Reuse that root so cancelling
    // loading restores focus, while the shared guard protects a newer view.
    const cancelDialog = () => {
      cancelled.current = true;
      cancelLoad();
    };
    const fallback = (
      <DialogContent
        frame={frame}
        aria-describedby={undefined}
        onCloseAutoFocus={
          dialogOwner === "trigger"
            ? undefined
            : (event) => {
                event.preventDefault();
                // A successful import also unmounts this surface. Never take
                // focus from the loaded dialog or a newer interaction.
                if (document.activeElement !== document.body) return;
                if (onLoadCancelFocus) {
                  if (cancelled.current) onLoadCancelFocus();
                  return;
                }
                if (
                  returnTarget instanceof HTMLElement &&
                  returnTarget.isConnected
                )
                  returnTarget.focus({ preventScroll: true });
              }
        }
      >
        <DialogHeader>
          <DialogTitle>{label}</DialogTitle>
        </DialogHeader>
        {retry}
        <Button variant="ghost" onClick={cancelDialog}>
          {t("common.cancel")}
        </Button>
      </DialogContent>
    );
    if (dialogOwner === "trigger") return fallback;
    return (
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open) cancelDialog();
        }}
      >
        {fallback}
      </Dialog>
    );
  }
  return Object.assign(Deferred, {
    warm,
    loaded: () => !!ready,
    intent: { onPointerEnter: warm, onFocus: warm, onPointerDown: warm },
  });
}
