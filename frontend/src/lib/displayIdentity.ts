import type { AccountInfo, FavoriteInfo, PeerInfo } from "./types";
import { rosterProjection } from "./rosterProjection";
import { shortId } from "./format";

const emptyPeers: readonly PeerInfo[] = [];
const accountIndexes = new WeakMap<
  readonly AccountInfo[],
  Map<string, AccountInfo>
>();

function accountForId(
  accounts: readonly AccountInfo[] | undefined,
  id: string | null,
) {
  if (!id || !accounts?.length) return undefined;
  let index = accountIndexes.get(accounts);
  if (!index) {
    index = new Map();
    for (const account of accounts) {
      const key = account.account_id;
      if (!index.has(key)) index.set(key, account);
    }
    accountIndexes.set(accounts, index);
  }
  return index.get(id);
}

/** Display labels never replace canonical profile data. Account names are supplied
 * most-recent first by the durable identity directory, independently of presence. */
export function displayIdentity({
  accountId,
  deviceId,
  fallbackName,
  accounts,
  peers = emptyPeers,
  favorites = {},
}: {
  accountId?: string | null;
  deviceId?: string | null;
  fallbackName?: string | null;
  accounts?: readonly AccountInfo[];
  peers?: readonly PeerInfo[];
  favorites?: Readonly<Record<string, Pick<FavoriteInfo, "custom_alias">>>;
}) {
  const roster = rosterProjection(peers);
  const verifiedAccount =
    accountId || (deviceId ? roster.accountForDevice(deviceId) : null);
  const id = verifiedAccount || deviceId || "";
  const account = accountForId(accounts, verifiedAccount);
  const devicePeer = deviceId ? roster.peerForDevice(deviceId) : undefined;
  const peer =
    devicePeer &&
    (!verifiedAccount || devicePeer.account_id === verifiedAccount)
      ? devicePeer
      : verifiedAccount
        ? roster.contactForAccount(verifiedAccount)
        : undefined;
  const canonicalName =
    [...(account?.names ?? []), peer?.name, fallbackName]
      .find((name) => name?.trim() && name !== id && name !== deviceId)
      ?.trim() || shortId(id);
  const alias = favorites[id]?.custom_alias?.trim() || null;
  return {
    id,
    accountId: verifiedAccount,
    canonicalName,
    alias,
    name: alias || canonicalName,
  };
}

// A transcript consumes labels and device bindings, never dial routes. Keep
// this selector local to its subscriber. The raw roster remains authoritative
// for calls, and a different first contact can change the fallback name.
export function selectConversationRoster() {
  const labels = (peers: readonly PeerInfo[]) => ({
    accountForMember: rosterProjection(peers).accountForMember,
    identify: (input: Omit<Parameters<typeof displayIdentity>[0], "peers">) =>
      displayIdentity({ ...input, peers }),
  });
  let observed = emptyPeers;
  let current = labels(emptyPeers);
  return ({ peers }: { peers: readonly PeerInfo[] }) => {
    if (peers === observed) return current;
    const previous = rosterProjection(observed);
    const next = rosterProjection(peers);
    if (
      observed.length !== peers.length ||
      observed.some((peer) => {
        const device = next.peerForDevice(peer.user_id);
        return (
          previous.peerForDevice(peer.user_id) !== peer ||
          !device ||
          device.account_id !== peer.account_id ||
          device.name !== peer.name ||
          device.post_office !== peer.post_office ||
          (peer.account_id &&
            previous.contactForAccount(peer.account_id)?.user_id !==
              next.contactForAccount(peer.account_id)?.user_id)
        );
      })
    )
      current = labels(peers);
    observed = peers;
    return current;
  };
}
