import { invoke } from "@tauri-apps/api/core";
import { invokeSensitive } from "./sensitiveInvoke";
import { readWithDeadline } from "../readDeadline";
import type {
  LoginResult,
  SavedSessionStatus,
  LogoutResult,
  RegisterResult,
  UserInfo,
} from "../types";

export interface EnrollmentSourceInfo {
  id: string;
  device_id: string;
  account_id: string;
  nickname: string;
  addresses: string[];
  /** Only a unique local alias may resume with source authorization. */
  local_login?: { name: string | null };
}

export const auth = {
  beginDeviceEnrollment: () =>
    invoke<{ id: string }>("begin_device_enrollment"),
  probeDeviceEnrollment: (enrollmentId: string, targets: string[]) =>
    invoke<EnrollmentSourceInfo[]>("probe_device_enrollment", {
      enrollmentId,
      targets,
    }),
  completeDeviceEnrollment: (
    enrollmentId: string,
    sourceId: string,
    code: string,
    includeHistory: boolean,
    totp?: string,
  ) =>
    invoke<LoginResult>("complete_device_enrollment", {
      enrollmentId,
      sourceId,
      code,
      includeHistory,
      ...(totp === undefined ? {} : { totp }),
    }),
  enrollmentRegistrationNotice: (owner: string, dismiss: boolean) =>
    invoke<boolean>("enrollment_registration_notice", { owner, dismiss }),
  cancelDeviceEnrollment: (enrollmentId: string) =>
    invoke<boolean>("cancel_device_enrollment", { enrollmentId }),
  login: (username: string, password: string, totp?: string) =>
    invoke<LoginResult>("login", {
      username,
      password,
      ...(totp === undefined ? {} : { totp }),
    }),
  register: (username: string, password: string) =>
    invoke<RegisterResult>("register", { username, password }),
  retrySavedSession: (owner: string) =>
    invokeSensitive<SavedSessionStatus>("retry_saved_session", { owner }),
  /** Change the editable display name (nickname); returns the updated user. */
  renameAccount: (newDisplayName: string) =>
    invoke<UserInfo>("rename_account", { newDisplayName }),
  logout: () => invoke<LogoutResult>("logout"),
  adoptLinkedAccount: () => invoke<void>("adopt_linked_account"),
  /** "Stay signed in": resume a saved session from the OS keychain (null = none). */
  autoLogin: (totp?: string) =>
    invoke<UserInfo | null>("auto_login", {
      showSavedLogin: true,
      ...(totp ? { totp } : {}),
    }),
  /** Forget the saved keychain session so the next launch won't auto-login. */
  clearSavedSession: () => invoke<void>("clear_saved_session"),
  lock: () => invoke<void>("lock_app"),
  lockStatus: () =>
    readWithDeadline(() => invoke<UserInfo | null>("lock_status")),
  unlock: (password?: string) =>
    invoke<void>("unlock_app", { password: password ?? null }),
  noteActivity: () => invoke<void>("note_activity"),
  setCallActive: (active: boolean) =>
    invoke<void>("set_call_active", { active }),
};
