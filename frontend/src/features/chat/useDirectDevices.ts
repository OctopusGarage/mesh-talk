import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useChat } from "@/store/chat";

interface Device {
  id: string;
  name: string;
}
type Action =
  | { kind: "queue"; file: string; wanted: boolean | null }
  | { kind: "label"; account: string; device: string; file?: string }
  | {
      kind: "download";
      file: string;
      protection: "encrypted" | "plaintext" | null;
    }
  | { kind: "devices"; account: string }
  | { kind: "list" }
  | {
      kind: "send";
      account: string;
      device: string;
      path: string;
      protection: "encrypted" | "plaintext";
      checksum: boolean;
    }
  | { kind: "answer"; id: string; path: string | null }
  | { kind: "cancel"; id: string };
export function directFileCommand<T = void>(owner: string, action: Action) {
  return invoke<T>("owner_direct_file", { owner, action });
}

export async function directDevices(owner: string, account: string) {
  const rows = await directFileCommand<Device[]>(owner, {
    kind: "devices",
    account,
  });
  return Array.isArray(rows) ? rows : [];
}

// Read permissions and discovery deadlines from the backend. The roster
// invalidates the open picker without polling or probing the network.
export function useDirectDevices(owner?: string, account?: string) {
  const routes = useChat((s) =>
    !account
      ? ""
      : s.peers
          .filter((p) => p.account_id === account)
          .map((p) =>
            [
              p.user_id,
              p.addr,
              p.online,
              p.directly_reachable,
              p.discovered_on_lan,
            ].join("/"),
          )
          .sort()
          .join("|"),
  );
  const [attempt, retry] = useState(0);
  const runtime = useChat((s) =>
    account ? `${s.runEpoch}:${s.identityEpoch}` : "",
  );
  const scope = useMemo(
    () => ({ owner, account, runtime }),
    [owner, account, runtime],
  );
  // A route can change A → B → A while B is still pending. Only the latest
  // observation can enable a transfer, even when its inputs look familiar.
  const request = useMemo(
    () => ({ scope, routes, attempt }),
    [scope, routes, attempt],
  );
  const [snapshot, setSnapshot] = useState<{
    request: typeof request;
    rows: Device[];
    failed?: boolean;
  }>();
  useEffect(() => {
    if (!owner || !account) {
      setSnapshot(undefined);
      return;
    }
    let active = true;
    void directDevices(owner, account).then(
      (rows) => {
        if (active) setSnapshot({ request, rows });
      },
      () => {
        if (active) setSnapshot({ request, rows: [], failed: true });
      },
    );
    return () => {
      active = false;
    };
  }, [owner, account, request]);
  return {
    scope,
    failed: snapshot?.request === request && !!snapshot.failed,
    devices: snapshot?.request === request ? snapshot.rows : undefined,
    // Presentation only. Do not collapse open controls during a route check.
    displayDevices:
      snapshot?.request.scope === scope ? snapshot.rows : undefined,
    refresh: () => retry((n) => n + 1),
  };
}
