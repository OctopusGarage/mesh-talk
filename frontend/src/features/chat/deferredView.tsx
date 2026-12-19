import { useEffect, useState, type ComponentType } from "react";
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
  function Deferred(props: P & { cancelLoad?: () => void }) {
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
    const { cancelLoad, ...rest } = props;
    if (View) return <View {...(rest as P)} />;
    if (!failed && !slow && (!cancelLoad || dialogOwner === "page"))
      return null;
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
    const fallback = (
      <DialogContent
        frame={frame}
        aria-describedby={undefined}
        onCloseAutoFocus={
          dialogOwner === "trigger"
            ? undefined
            : (event) => event.preventDefault()
        }
      >
        <DialogHeader>
          <DialogTitle>{label}</DialogTitle>
        </DialogHeader>
        {retry}
        <Button variant="ghost" onClick={cancelLoad}>
          {t("common.cancel")}
        </Button>
      </DialogContent>
    );
    if (dialogOwner === "trigger") return fallback;
    return (
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open) cancelLoad();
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
