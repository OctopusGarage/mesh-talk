import { useCallback, useEffect, useRef, useState } from "react";
import { chat, diag } from "@/lib/api";
import {
  RECOVERY_REFRESH_MS,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import { useSerialPoll } from "../useSerialPoll";

const INVENTORY_MS = 60_000;

interface NetworkScope {
  addresses: string;
  nextProbe: number;
  missed: boolean;
}

/** Only the active sidebar owns this display hint. Interface inventory remains
 * independent of the slower optional Wi-Fi subprocess. */
export function useSidebarNetwork(ready: boolean) {
  const [ssid, setSsid] = useState<string | null>(null);
  const [noNetwork, setNoNetwork] = useState(false);
  const scope = useRef<NetworkScope | null>(null);
  const wakeName = useRef<(() => void) | null>(null);
  const subscribe = useCallback(async (wake: () => void) => {
    wakeName.current = wake;
    // A Wi-Fi switch can reuse the same private IPv4 address. Invalidate the
    // in-flight observation, but only interface inventory can declare offline.
    const stop = subscribeRefreshActivation(
      (source) => {
        if (source !== "connectivity" || !scope.current) return;
        scope.current = { ...scope.current, nextProbe: 0 };
        wake();
      },
      { background: false, connectivity: true },
    );
    return () => {
      stop();
      if (wakeName.current === wake) wakeName.current = null;
    };
  }, []);

  useEffect(() => {
    if (!ready) {
      scope.current = null;
      setSsid(null);
      setNoNetwork(false);
    }
  }, [ready]);

  useSerialPoll(
    ready,
    INVENTORY_MS,
    () => diag.networkInfo(),
    ({ interfaces }) => {
      const addresses = [...interfaces].sort().join(",");
      setNoNetwork(!addresses);
      if (addresses === (scope.current?.addresses ?? "")) return;
      setSsid(null);
      scope.current = addresses
        ? { addresses, nextProbe: 0, missed: false }
        : null;
      if (addresses) wakeName.current?.();
    },
    () => {},
    "connectivity",
  );

  // The serial owner drains an old request before starting the next one.
  // Object identity also fences a disconnect followed by the same addresses.
  const attempt = useRef<NetworkScope | null>(null);
  function accept(name: string | null) {
    const current = attempt.current;
    if (!current || current !== scope.current) return;
    if (name || current.missed) setSsid(name);
    current.nextProbe =
      performance.now() +
      (name || current.missed ? RECOVERY_REFRESH_MS : INVENTORY_MS);
    current.missed = !name;
  }
  useSerialPoll(
    ready,
    INVENTORY_MS,
    async () => {
      const current = scope.current;
      attempt.current = null;
      if (!current || performance.now() < current.nextProbe) return null;
      attempt.current = current;
      const name = await chat.networkName();
      return name?.trim() ? name : null;
    },
    accept,
    () => accept(null),
    subscribe,
    undefined,
    INVENTORY_MS,
  );

  return { ssid: ready ? ssid : null, noNetwork: ready && noNetwork };
}
