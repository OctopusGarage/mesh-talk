import { createContext, useEffect, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";

type Destination = { target: string; acknowledge: () => void };
export const TrayDestination = createContext<Destination | null>(null);

// Keep only the last destination while the signed-in shell is loading. No
// navigation crosses a lock, sign-out or replacement session.
export function useTrayNavigation(scope: string | null) {
  const [pending, setPending] = useState<
    (Destination & { scope: string }) | null
  >(null);
  const [failed, setFailed] = useState(false);
  const [retryReceipt, setRetryReceipt] = useState<() => void>();
  const [attempt, retry] = useState(0);
  useEffect(() => {
    setPending(null);
    setRetryReceipt(undefined);
    setFailed(false);
    if (!scope) return;
    let active = true;
    let latest = 0;
    const registration = listen<string | [string, number]>(
      "tray-navigate",
      ({ payload: event }) => {
        const [payload, ticket] =
          typeof event === "string"
            ? [event, undefined]
            : Array.isArray(event)
              ? event
              : [];
        if (
          !active ||
          typeof payload !== "string" ||
          !["settings", "diagnostics", "help", "about"].includes(payload)
        )
          return;
        const serial = ++latest;
        setRetryReceipt(undefined);
        const sendReceipt = () => {
          if (!active || latest !== serial || typeof ticket !== "number")
            return;
          setRetryReceipt(undefined);
          void emit("tray-handled", [payload, ticket]).catch(() => {
            if (active && serial === latest) setRetryReceipt(() => sendReceipt);
          });
        };
        const request = {
          scope,
          target: payload,
          acknowledge: () => {
            if (!active) return;
            setPending((current) => (current === request ? null : current));
            sendReceipt();
          },
        };
        setPending(request);
      },
    );
    void registration.catch(() => {
      if (active) setFailed(true);
    });
    return () => {
      active = false;
      void registration.then((stop) => stop()).catch(() => {});
    };
  }, [scope, attempt]);
  return {
    destination: pending?.scope === scope ? pending : null,
    failed: !!scope && (failed || !!retryReceipt),
    retry: retryReceipt ?? (() => retry((n) => n + 1)),
  };
}

export function acknowledgeWhenReady(
  destination: Destination,
  selector: string,
) {
  const ready = () => {
    const dialog = document.querySelector(selector);
    return (
      dialog &&
      !document.body.inert &&
      !dialog.closest('[inert],[aria-hidden="true"],[data-state="closed"]')
    );
  };
  if (ready()) {
    destination.acknowledge();
    return;
  }
  const observer = new MutationObserver(() => {
    if (!ready()) return;
    observer.disconnect();
    destination.acknowledge();
  });
  observer.observe(document.body, {
    childList: true,
    subtree: true,
    attributeFilter: ["inert", "aria-hidden", "data-state"],
  });
  return () => observer.disconnect();
}
