import { create } from "zustand";
import { auth } from "@/lib/api/auth";
import { chat } from "@/lib/api/chat";
import { errorMessage as errMsg } from "@/lib/error";
import type { LoginResult, SavedSessionStatus, UserInfo } from "@/lib/types";

interface AuthState {
  user: UserInfo | null;
  createdUsername: string | null;
  newAccount: boolean;
  savedSession: SavedSessionStatus | null;
  dismissProtection: () => void;
  dismissBackupReminder: () => void;
  retrySavedSession: () => Promise<boolean>;
  generation: number;
  operation: number;
  /** True until live-session restoration or cold saved login resolves; gates the
   * unlocking splash so an authenticated session does not flash the login screen. */
  booting: boolean;
  /** Hide ownerless login settings while the native session is being retired. */
  loggingOut: boolean;
  loading: boolean;
  error: string | null;
  clearError: () => void;
  /** Restore the live native session, or cold saved login when "stay signed in" is on. */
  savedLoginPrompt: "retry" | "code" | null;
  tryAutoLogin: (totp?: string) => Promise<void>;
  login: (
    username: string,
    password: string,
    totp?: string,
  ) => Promise<boolean>;
  register: (username: string, password: string) => Promise<boolean>;
  enrollDevice: (
    enrollmentId: string,
    sourceId: string,
    code: string,
    includeHistory: boolean,
  ) => Promise<boolean>;
  /** Change the editable display name (nickname). Returns true on success. */
  rename: (newDisplayName: string) => Promise<boolean>;
  /** Login-name hints live only in this process and never authorize a session. */
  previousLoginName: string | null;
  suggestedLoginName: string | null;
  logout: (mode?: "switch") => Promise<void>;
}

/** All successful native authentication paths publish through one generation owner. */
async function enterAuthenticatedSession(
  request: () => Promise<LoginResult>,
  newAccount: boolean,
  set: (state: Partial<AuthState>) => void,
  get: () => AuthState,
): Promise<boolean> {
  const generation = get().generation + 1;
  const operation = get().operation + 1;
  set({
    generation,
    operation,
    user: null,
    newAccount: false,
    savedSession: null,
    loading: true,
    loggingOut: false,
    error: null,
  });
  try {
    const res = await request();
    if (get().generation !== generation || get().operation !== operation)
      return false;
    if (!res.success || !res.user) throw new Error("Unable to sign in");
    set({
      user: res.user,
      savedLoginPrompt: null,
      suggestedLoginName: null,
      loading: false,
      booting: false,
      newAccount,
      createdUsername: null,
      savedSession: res.saved_session ?? null,
    });
    return true;
  } catch (e) {
    if (get().generation !== generation || get().operation !== operation)
      return false;
    set({ error: errMsg(e), loading: false });
    return false;
  }
}

export const useAuth = create<AuthState>((set, get) => ({
  user: null,
  createdUsername: null,
  newAccount: false,
  savedSession: null,
  dismissProtection: () => set({ newAccount: false, savedSession: null }),
  dismissBackupReminder: () => set({ newAccount: false }),
  retrySavedSession: async () => {
    const { user, generation } = get();
    if (!user) return false;
    const result = await auth.retrySavedSession(user.id);
    if (get().generation !== generation || get().user?.id !== user.id)
      return false;
    set({ savedSession: result });
    return result === "saved";
  },
  generation: 0,
  operation: 0,
  booting: true,
  loggingOut: false,
  loading: false,
  error: null,
  clearError: () => set({ error: null }),

  savedLoginPrompt: null,
  tryAutoLogin: async (totp) => {
    const generation = get().generation;
    const operation = get().operation + 1;
    set({ operation, loggingOut: false, loading: true, error: null });
    try {
      const user = await auth.autoLogin(totp);
      if (get().generation !== generation || get().operation !== operation)
        return;
      // Stale/absent secret resolves to null → fall through to the login screen.
      set({
        user: user ?? null,
        booting: false,
        loading: false,
        savedLoginPrompt: null,
      });
    } catch (cause) {
      if (get().generation !== generation || get().operation !== operation)
        return;
      // Auto-login is best-effort; any failure just means manual login.
      const message = errMsg(cause);
      const code = message === "TOTP_REQUIRED" || message === "TOTP_INVALID";
      set({
        booting: false,
        loading: false,
        savedLoginPrompt: code
          ? "code"
          : message === "SAVED_LOGIN_UNAVAILABLE"
            ? "retry"
            : null,
        error: message === "TOTP_INVALID" ? message : null,
      });
    }
  },

  login: (username, password, totp) =>
    enterAuthenticatedSession(
      () => auth.login(username, password, totp),
      get().createdUsername === username,
      set,
      get,
    ),
  enrollDevice: (enrollmentId, sourceId, code, includeHistory) =>
    enterAuthenticatedSession(
      () =>
        auth.completeDeviceEnrollment(
          enrollmentId,
          sourceId,
          code,
          includeHistory,
        ),
      false,
      set,
      get,
    ),

  register: async (username, password) => {
    const generation = get().generation + 1;
    const operation = get().operation + 1;
    set({
      generation,
      operation,
      loading: true,
      loggingOut: false,
      error: null,
      createdUsername: null,
      newAccount: false,
      savedSession: null,
    });
    try {
      const res = await auth.register(username, password);
      if (get().generation !== generation || get().operation !== operation)
        return false;
      if (!res.success) throw new Error("Registration failed");
      set({ createdUsername: username });
      return await get().login(username, password);
    } catch (e) {
      if (get().generation !== generation || get().operation !== operation)
        return false;
      set({ error: errMsg(e), loading: false });
      return false;
    }
  },

  rename: async (newDisplayName) => {
    const generation = get().generation;
    const owner = get().user?.id;
    if (!owner) return false;
    const operation = get().operation + 1;
    set({ operation, loading: true, error: null });
    try {
      const user = await auth.renameAccount(newDisplayName);
      if (
        get().generation !== generation ||
        get().operation !== operation ||
        get().user?.id !== owner
      )
        return false;
      set({ user, loading: false });
      return true;
    } catch (e) {
      if (
        get().generation !== generation ||
        get().operation !== operation ||
        get().user?.id !== owner
      )
        return false;
      set({ error: errMsg(e), loading: false });
      return false;
    }
  },

  previousLoginName: null,
  suggestedLoginName: null,
  logout: async (mode) => {
    const { user, previousLoginName } = get();
    const owner = get().user?.id;
    // Invalidate before native retirement awaits, including a same-UUID relogin.
    set((s) => ({
      user: null,
      createdUsername: null,
      newAccount: false,
      savedSession: null,
      savedLoginPrompt: null,
      previousLoginName: mode === "switch" ? (user?.username ?? null) : null,
      suggestedLoginName:
        mode === "switch" && previousLoginName !== user?.username
          ? previousLoginName
          : null,
      generation: s.generation + 1,
      operation: s.operation + 1,
      loading: false,
      booting: false,
      loggingOut: true,
      error: null,
    }));
    const { generation, operation } = get();
    // The unread badge belongs to the signed-in session. ChatApp unmounts at this
    // point, so its unread-count effect cannot clear the OS badge on its own.
    if (owner) void chat.setBadge(0, owner).catch(() => {});
    let logoutError: string | null = null;
    try {
      await auth.logout();
    } catch (e) {
      logoutError = errMsg(e);
    }
    // Native logout already serializes exact-original-owner remembered-secret cleanup.
    // No ownerless post-retirement cleanup or state mutation may target a newer login.
    if (get().generation === generation && get().operation === operation)
      set({ loggingOut: false, error: logoutError });
  },
}));
