import type { FileStatus } from "@/lib/types";
import { errorKind } from "@/lib/error";

/** The approval continuation owns ordering and stale-session checks, not view state. */
export function createAttachmentDecision(context: {
  captureOwnership: () => { current(): boolean };
  decideAttachment: (fileConv: string, accept: boolean) => Promise<void>;
  refreshAvailability: (fileConvs: string[]) => Promise<unknown>;
  getStatus: (
    fileConv: string,
  ) => Pick<FileStatus, "consent" | "receive_space_shortfall"> | undefined;
  reportError: (error: unknown) => void;
}) {
  return async (fileConv: string, accept: boolean): Promise<void> => {
    const lease = context.captureOwnership();
    if (!lease.current() || !fileConv) return;
    try {
      await context.decideAttachment(fileConv, accept);
      if (lease.current()) await context.refreshAvailability([fileConv]);
    } catch (error) {
      if (accept && lease.current() && errorKind(error) === "storage-full") {
        try {
          await context.refreshAvailability([fileConv]);
          if (!lease.current()) return;
          const status = context.getStatus(fileConv);
          if (
            status?.consent === "pending" &&
            (status.receive_space_shortfall ?? 0) > 0
          )
            return;
        } catch {
          // Keep the original actionable error if the card cannot refresh.
        }
      }
      if (lease.current()) context.reportError(error);
    }
  };
}
