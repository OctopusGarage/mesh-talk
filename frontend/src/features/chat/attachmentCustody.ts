import type { FileStatus } from "@/lib/types";

export function visibleRelayNotice(status?: FileStatus) {
  return !status?.short_custody_elapsed &&
    (!status?.custody_confirmed || status.group_custody_pending)
    ? status?.relay_notice
    : undefined;
}
