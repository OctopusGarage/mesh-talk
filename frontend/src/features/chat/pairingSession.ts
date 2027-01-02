import {
  createContext,
  createElement,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";

// Locking retires the renderer generation and its sensitive dialog state.
// Native issuance and stop commands can still be running in this login.
// Keep only their progress here, never the invitation or editable fields.
function usePairingRequests() {
  type Issue = "computer" | "phone" | "rotation" | "signout";
  const issuance = useRef<Issue | null>(null);
  const [issuing, setIssuing] = useState<Issue | null>(null);
  const isIssuing = () => issuance.current !== null;
  function setIssuance(kind: Issue | null) {
    issuance.current = kind;
    setIssuing(kind);
  }
  // Just an opaque receipt identity. Closing a dialog retires its fields,
  // but a cancellation can still lose to a committed authorization.
  const pendingReceipt = useRef<symbol | null>(null);
  const pending = useRef(new Set<Promise<void>>());
  const [waitingForStop, setWaitingForStop] = useState(false);
  // Share the fence across launchers, but never forward an unscoped native
  // cancellation to a different runtime. Do not retain the code for retry.
  const [failedStop, setFailedStop] = useState<{
    editor: string;
    until: number;
  }>();
  const unconfirmedUntil = failedStop?.until ?? 0;
  useEffect(() => {
    if (!unconfirmedUntil) return;
    const timer = window.setTimeout(
      () => setFailedStop(undefined),
      Math.max(0, unconfirmedUntil - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [unconfirmedUntil]);
  const stopping = useCallback(() => pending.current.size > 0, []);
  function trackStop(request: Promise<void>) {
    pending.current.add(request);
    setWaitingForStop(true);
    void request.finally(() => {
      pending.current.delete(request);
      if (!stopping()) setWaitingForStop(false);
    });
  }
  return {
    pendingReceipt,
    isIssuing,
    setIssuance,
    creatingCode: !!issuing,
    creatingPhone: issuing === "phone",
    signingOut: issuing === "signout",
    issuingInvitation: issuing === "computer" || issuing === "phone",
    stopping,
    trackStop,
    waitingForStop,
    failedStop,
    setFailedStop,
    unconfirmedUntil,
  };
}

export const PairingRequests = createContext<ReturnType<
  typeof usePairingRequests
> | null>(null);

export function PairingSession({ children }: { children: ReactNode }) {
  return createElement(
    PairingRequests.Provider,
    { value: usePairingRequests() },
    children,
  );
}
