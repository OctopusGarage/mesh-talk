import {
  accountDocuments,
  documentVersion,
  type AccountDocumentKey,
} from "@/lib/api/accountDocuments";
import type { CallSummary } from "@/lib/types";
import { useAuth } from "./auth";
import { useChat } from "./chat";
import { errorMessage } from "@/lib/error";

export function acceptedCallHistory(
  callId: string,
  peer: { accountId: string | null | undefined },
  outgoing: boolean,
  video: boolean,
) {
  const { user, generation } = useAuth.getState();
  const account = useChat.getState().myAccountId;
  if (!user || !account) return null;
  const owner = user.id;
  const current = () =>
    useAuth.getState().user?.id === owner &&
    useAuth.getState().generation === generation &&
    useChat.getState().myAccountId === account;
  let connectedAt: number | null = null;
  let startedMs = Date.now();
  let committed: Awaited<ReturnType<typeof accountDocuments.put>> | null = null;
  let pending = Promise.resolve();
  function save(outcome: CallSummary["outcome"], seconds: number | null) {
    const peerAccount = peer.accountId;
    if (!peerAccount || !current()) return;
    const key: AccountDocumentKey = {
      kind: "call_history",
      peer_account: peerAccount,
      started_ms: startedMs,
      call_id: callId,
    };
    const payload = new TextEncoder().encode(
      JSON.stringify({
        outgoing,
        video,
        outcome,
        seconds,
      } satisfies CallSummary),
    );
    pending = pending
      .then(async () => {
        if (!current()) return;
        committed = await accountDocuments.put(
          owner,
          account,
          committed?.key ?? key,
          payload,
          committed && documentVersion(committed),
        );
        const { active, reload } = useChat.getState();
        if (
          current() &&
          active?.kind === "account" &&
          active.id === peerAccount
        )
          void reload().catch((error) => {
            if (current()) useChat.getState().setError(errorMessage(error));
          });
      })
      .catch((error) => {
        if (current()) useChat.getState().setError(errorMessage(error));
      });
  }
  return {
    connected() {
      if (connectedAt !== null) return;
      connectedAt = performance.now();
      startedMs = Date.now();
      save("interrupted", null);
    },
    end(interrupted: boolean, remoteCancelled: boolean) {
      if (remoteCancelled && connectedAt === null && !outgoing) return;
      save(
        connectedAt === null
          ? "failed"
          : interrupted
            ? "interrupted"
            : "completed",
        connectedAt === null
          ? null
          : Math.max(0, Math.floor((performance.now() - connectedAt) / 1000)),
      );
    },
  };
}
