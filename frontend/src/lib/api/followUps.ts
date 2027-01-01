import { invoke } from "@tauri-apps/api/core";
import type { HistoryItem } from "../types";

export interface FollowUp {
  kind: "account" | "channel";
  target: string;
  message_id: string;
}
export type FollowUpPreview = Pick<
  HistoryItem,
  "who" | "from_me" | "wall_clock" | "expires_at_ms" | "recalled" | "text"
> & {
  attachment: boolean;
};

export const followUps = {
  load: (owner: string) => invoke<FollowUp[]>("owner_follow_ups", { owner }),
  set: (owner: string, reference: FollowUp, flagged: boolean) =>
    invoke<FollowUp[]>("owner_set_follow_up", { owner, reference, flagged }),
  previews: (owner: string, references: FollowUp[]) =>
    invoke<(FollowUpPreview | null)[]>("owner_follow_up_previews", {
      owner,
      references,
    }),
};
