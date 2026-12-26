import { resourcePeers } from "@/lib/resourceDirectory";
import { useChat } from "@/store/chat";
import { useAuth } from "@/store/auth";
import { displayIdentity } from "@/lib/displayIdentity";
import type { PeerInfo } from "@/lib/types";
import type { ForumDraft } from "./ForumEditor";
import type { NearbyPost } from "@/lib/api/nearby";
import { maxImageBytes, maxImages } from "./forumContent";

export function authorName(post: NearbyPost) {
  const { user } = useAuth.getState();
  if (post.owned && user) return user.display_name || user.username;
  const { accounts, peers, favorites } = useChat.getState();
  return displayIdentity({
    accountId: post.author,
    deviceId: post.device,
    accounts,
    peers,
    favorites,
  }).name;
}

export function restoreDraft(raw: string): ForumDraft {
  const value = JSON.parse(raw) as ForumDraft;
  if (
    !value ||
    typeof value.id !== "string" ||
    !/^[0-9a-f]{32}$/.test(value.id) ||
    !Number.isSafeInteger(value.revision) ||
    value.revision < 0 ||
    typeof value.text !== "string" ||
    value.text.length > 8192 ||
    typeof value.title !== "string" ||
    value.title.length > 80 ||
    typeof value.markdown !== "boolean" ||
    !Array.isArray(value.images) ||
    value.images.length > maxImages ||
    value.images.some(
      (image) =>
        !image ||
        !/^[0-9a-f]{64}$/.test(image.digest) ||
        typeof image.data !== "string" ||
        image.data.length > 4 * Math.ceil(maxImageBytes / 3) ||
        !Number.isInteger(image.bytes) ||
        image.bytes < 1 ||
        image.bytes > maxImageBytes,
    )
  )
    throw new Error("Invalid forum draft");
  return value;
}

// Only schedule complete verified reads from a currently eligible source.
// No speculative retries or additional discovery. Failed candidates consume budget.
export function prefetchCandidate(
  posts: NearbyPost[],
  peers: string[],
  attempts: Set<string>,
  roster: PeerInfo[],
) {
  if (attempts.size >= 2) return;
  const online = new Set(peers);
  const accounts = new Set<string | null>();
  for (const peer of resourcePeers(roster, {
    kind: "service",
    devices: online,
  }))
    accounts.add(peer.account_id);
  const eligible = posts.filter(
    (p) =>
      !p.owned &&
      (!p.cached || p.stale) &&
      (accounts.has(p.author) ||
        online.has(p.device) ||
        (!!p.carrier && online.has(p.carrier))) &&
      !attempts.has(p.author + ":" + p.id),
  );
  return eligible.find((p) => !p.cached) ?? eligible[0];
}
