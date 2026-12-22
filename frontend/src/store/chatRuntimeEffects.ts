import { prepareIncomingView, revokePreparedView } from "./preparedView";
import { useSettings } from "./settings";
import {
  dispatchLinkedView,
  stopLinkedView,
  LINKED_PREFIX,
} from "./linkedView";
import { rosterProjection } from "@/lib/rosterProjection";
import type {
  PeerInfo,
  CallSignalEvent,
  FileProgressEvent,
  ProfileReceivedEvent,
} from "@/lib/types";
import { useAccountProfiles } from "./accountProfiles";
import { useAvatars } from "./avatars";
import { useCalls } from "./calls";
import {
  handleGroupVoiceSignal,
  stopGroupVoice,
  useGroupVoice,
} from "./groupVoice";
import { resetFileAvailability } from "./fileAvailability";
import { useTransfers } from "./transfers";

/** Side effects owned by other stores during a chat runtime's lifecycle. */
export function resetChatFiles() {
  useTransfers.getState().reset();
  useAccountProfiles.getState().clear();
  resetFileAvailability();
}

export function chatAudioBusy() {
  return (
    useCalls.getState().phase !== "idle" || !!useGroupVoice.getState().active
  );
}

export function stopChatCalls() {
  stopLinkedView();
  revokePreparedView();
  useCalls.getState().teardown();
  stopGroupVoice();
}

export function syncChatAvatarIdentity(
  accountId: string,
  isCurrent: () => boolean,
  boundedDelivery = false,
) {
  useAccountProfiles.getState().clear();
  // Pull durable peer avatars and republish our own after a node restart.
  useAvatars.getState().setOwnId(accountId);
  if (!boundedDelivery) {
    void useAvatars.getState().loadPeers(isCurrent);
    void useAvatars.getState().reassertOwn(isCurrent);
  }
}

/** Reassert old local photos only after the bounded current-value walk proved
 * whether a signed own profile (including its clear tombstone) exists. */
export function finishChatAvatarIdentity(isCurrent: () => boolean) {
  void useAvatars.getState().reassertOwn(isCurrent, true);
}

export function applyChatFileProgress(event: FileProgressEvent) {
  useTransfers.getState().applyProgress(event);
}

export function applyChatProfile(event: ProfileReceivedEvent) {
  useAvatars.getState().mergeReceived(event.account_id, event.avatar);
  void useAccountProfiles.getState().invalidate(event.account_id);
}

export function applyChatCallSignal(
  event: CallSignalEvent,
  self: string,
  peers: readonly PeerInfo[],
) {
  if (
    event.payload.startsWith(LINKED_PREFIX) &&
    !useSettings.getState().local.features.remoteControl
  )
    return;
  prepareIncomingView(event);
  if (dispatchLinkedView(event)) return;
  if (!handleGroupVoiceSignal(event, self))
    useCalls
      .getState()
      .onSignal(event, rosterProjection(peers).accountForDevice(event.from));
}

export { resetFileAvailability as resetChatFileAvailability };

export { observeCallPeerRoster } from "./calls";
