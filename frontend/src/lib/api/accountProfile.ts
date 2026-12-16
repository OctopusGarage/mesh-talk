import { invoke } from "@tauri-apps/api/core";
export interface StatusText {
  emoji: string;
  preset: string | null;
  name: string;
  message: string;
}
export interface AccountProfileView {
  status?: StatusText & { expires_at_ms: number };
  account_id: string;
  display_name: string;
  bio: string;
  created_at_ms: number | null;
}
export const accountProfile = {
  get: (owner: string, accountId: string) =>
    invoke<AccountProfileView | null>("get_account_profile", {
      owner,
      accountId,
    }),
  setStatus: (owner: string, status: StatusText | null) =>
    invoke<void>("set_personal_status", { owner, status }),
  saveBio: (owner: string, bio: string) =>
    invoke<void>("save_account_bio", { owner, bio }),
};
