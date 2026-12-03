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
