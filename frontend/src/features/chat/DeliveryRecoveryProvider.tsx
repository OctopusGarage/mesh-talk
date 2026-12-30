import { useState, type ReactNode, type RefObject } from "react";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import {
  DeliveryRecoveryContext,
  type DeliveryRecoveryTarget,
} from "./deliveryRecovery";
import { SettingsDialog } from "./SettingsDialog";
import { DiagnosticsDialog } from "./chatViews";

function currentScope() {
  const auth = useAuth.getState();
  const chat = useChat.getState();
  return `${auth.user?.id}:${auth.generation}:${chat.runEpoch}:${chat.identityEpoch}:${chat.active?.kind}:${chat.active?.id}`;
}

/** Dialog lifetime follows the conversation/session, independently of virtualized rows. */
export function DeliveryRecoveryProvider({
  children,
  fallbackRef,
}: {
  children: ReactNode;
  fallbackRef?: RefObject<HTMLElement | null>;
}) {
  const authScope = useAuth((s) => `${s.user?.id}:${s.generation}`);
  const chatScope = useChat(
    (s) => `${s.runEpoch}:${s.identityEpoch}:${s.active?.kind}:${s.active?.id}`,
  );
  const scope = `${authScope}:${chatScope}`;
  const [state, setState] = useState<{
    scope: string;
    request: {
      target: DeliveryRecoveryTarget;
      origin: HTMLElement | null;
    } | null;
  }>({ scope, request: null });
  if (state.scope !== scope) setState({ scope, request: null });
  const request = state.scope === scope ? state.request : null;
  const close = (open: boolean) => {
    if (!open) setState({ scope, request: null });
  };
  const restoreFocus = (event?: Event) => {
    if (scope !== currentScope()) {
      event?.preventDefault();
      return;
    }
    // A live receipt can reuse the DOM node after the recovery action disappears.
    const origin = request?.origin;
    for (const target of [
      origin?.dataset.delivery === "awaiting" ? origin : null,
      fallbackRef?.current,
    ]) {
      if (!target?.isConnected) continue;
      target.focus({ preventScroll: true });
      if (document.activeElement === target) {
        event?.preventDefault();
        return;
      }
    }
  };
  return (
    <DeliveryRecoveryContext.Provider
      value={(target, origin) =>
        setState({ scope, request: { target, origin } })
      }
    >
      {children}
      {(request?.target === "settings" || request?.target === "tailscale") && (
        <SettingsDialog
          open
          onOpenChange={close}
          onCloseAutoFocus={restoreFocus}
          initialTarget={
            request.target === "tailscale"
              ? {
                  category: "connection",
                  controlId: "setting-embedded-tailscale",
                }
              : {
                  category: "delivery",
                  controlId: "setting-post-office",
                }
          }
        />
      )}
      {request?.target === "diagnostics" && (
        <DiagnosticsDialog
          cancelLoad={() => close(false)}
          onLoadCancelFocus={restoreFocus}
          open
          onOpenChange={close}
          onCloseAutoFocus={restoreFocus}
        />
      )}
    </DeliveryRecoveryContext.Provider>
  );
}
