import { captureRuntimeOwner } from "@/store/ownership";
import { chat, type DeviceSyncPolicy } from "../api/chat";
import { readWithDeadline } from "../readDeadline";
import type { SyncInvalidation } from "../syncInvalidation";

export type LinkedPolicyTrigger = SyncInvalidation | "recovery";

let dispatch:
  | {
      trigger: LinkedPolicyTrigger;
      owner: string;
      account: string;
      current: () => boolean;
      read: Promise<DeviceSyncPolicy>;
    }
  | undefined;

/** Share only readers already woken together. A new notification, a late
 * prerequisite or a retry must be free to see a policy change immediately. */
export function readLinkedSyncPolicy(
  owner: string,
  account: string,
  trigger?: LinkedPolicyTrigger,
) {
  const read = () => readWithDeadline(() => chat.getDeviceSyncPolicy(owner));
  if (!trigger) return read();
  if (
    dispatch?.trigger === trigger &&
    dispatch.owner === owner &&
    dispatch.account === account &&
    dispatch.current()
  ) {
    return dispatch.read;
  }
  const entry = {
    trigger,
    owner,
    account,
    current: captureRuntimeOwner().current,
    read: read(),
  };
  dispatch = entry;
  // The recovery timer has queued all due callbacks. Leave their common
  // deadline and native admission with the actual read after this dispatch.
  queueMicrotask(() => {
    if (dispatch === entry) dispatch = undefined;
  });
  return entry.read;
}
