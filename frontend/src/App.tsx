import { TranslationSessionProvider } from "@/features/chat/TranslationSessionProvider";
import { ExternalSelectionBridge } from "@/features/chat/ExternalSelectionBridge";
import { nativeAppearance } from "@/lib/appearancePersistence";
import { initializeAppBrand, useAppDisplayName } from "@/lib/appIconTheme";
import { startNativeWindowVisibility } from "@/lib/nativeWindowVisibility";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { Loader2, LockKeyhole } from "lucide-react";
import { useTranslation } from "react-i18next";
import { LoginScreen } from "@/features/auth/LoginScreen";
import { SensitiveVerificationDialog } from "@/features/auth/SensitiveVerificationDialog";
import { WindowControls } from "@/components/WindowControls";
import { isMacOverlay } from "@/lib/platform";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePacks, installedTheme } from "@/store/packs";
import { useTheme, selectedPackWallpaper, ALL_THEMES } from "@/lib/theme";
import { prepareInitialPresentation } from "@/lib/initialPresentation";
import { initialPresentationReady } from "@/lib/api/window";
import { startLinkedAppearance } from "@/lib/linkedAppearance";
import { useAvatars } from "@/store/avatars";
import { useAppLock } from "@/store/appLock";
import { useSettings } from "@/store/settings";
import { useCalls } from "@/store/calls";
import { auth } from "@/lib/api";
import { listen } from "@tauri-apps/api/event";

const ChatApp = lazy(() =>
  import("@/features/chat/ChatApp").then(({ ChatApp }) => ({
    default: ChatApp,
  })),
);

const AboutDialog = lazy(() =>
  import("@/features/chat/AboutDialog").then(({ AboutDialog }) => ({
    default: AboutDialog,
  })),
);

// The signed-in sidebar owns menu navigation while chat is mounted.
function EntryScreenAbout() {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    let active = true;
    const listener = listen<string>("tray-navigate", ({ payload }) => {
      if (
        active &&
        ["about", "help", "settings", "diagnostics"].includes(payload)
      )
        setOpen(payload === "about");
    });
    void listener.catch(() => {});
    return () => {
      active = false;
      void listener.then((stop) => stop()).catch(() => {});
    };
  }, []);
  return open ? (
    <Suspense fallback={null}>
      <AboutDialog open onOpenChange={setOpen} hideTrigger />
    </Suspense>
  ) : null;
}

export default function App() {
  useEffect(initializeAppBrand, []);
  const displayName = useAppDisplayName();
  useEffect(() => {
    document.title = displayName;
  }, [displayName]);
  const { t } = useTranslation();
  const user = useAuth((s) => s.user);
  const owner = user?.id ?? null;
  const booting = useAuth((s) => s.booting);
  const loggingOut = useAuth((s) => s.loggingOut);
  const tryAutoLogin = useAuth((s) => s.tryAutoLogin);
  const loadAvatars = useAvatars((s) => s.load);
  const locked = useAppLock((s) => s.locked);
  const lock = useAppLock((s) => s.lock);
  const refreshLock = useAppLock((s) => s.refresh);
  const autoLockSeconds = useSettings((s) => s.privacy.auto_lock_seconds);
  const lockWhenHidden = useSettings((s) => s.privacy.lock_when_hidden);
  const callPhase = useCalls((s) => s.phase);
  const generation = useAuth((s) => s.generation);
  const startChat = useChat((s) => s.start);
  const accountId = useChat((s) => s.myAccountId);
  const unreadOwner = useChat((s) => s.unreadOwner);
  const runtimeRun = useChat((s) => s.runEpoch);
  const runtimeIdentity = useChat((s) => s.identityEpoch);
  const packScope = usePacks((s) => s.scope);
  const selectedTheme = usePacks((s) => s.selectedTheme);
  const preparedThemeId = usePacks((s) => s.preparedThemeId);
  const packs = usePacks((s) => s.packs);
  const restoredScope = useTheme((s) => s.restoredScope);
  const theme = useTheme((s) => s.theme);
  const wallpaperEnabled = useTheme((s) => s.wallpaperEnabled);
  const wallpaperSelections = useTheme((s) => s.packWallpaperIds);
  const presentationAcknowledged = useRef(false);
  const selectedThemePrepared =
    preparedThemeId === theme || ALL_THEMES.includes(theme);
  const appearanceReady = Boolean(
    owner &&
    !locked &&
    unreadOwner === owner &&
    accountId &&
    packScope?.owner === owner &&
    packScope.account === accountId &&
    (!nativeAppearance() || restoredScope === packScope) &&
    packScope.session === `${generation}:${runtimeRun}`,
  );

  useEffect(startNativeWindowVisibility, []);

  useEffect(() => {
    if (presentationAcknowledged.current || booting || loggingOut) return;
    if (user && !locked && (!appearanceReady || !selectedThemePrepared)) return;
    let active = true;
    const current = () => {
      const authState = useAuth.getState();
      return (
        active &&
        !presentationAcknowledged.current &&
        authState.user?.id === user?.id &&
        authState.generation === generation &&
        useAppLock.getState().locked === locked &&
        (!user ||
          locked ||
          (usePacks.getState().scope === packScope &&
            (!nativeAppearance() ||
              useTheme.getState().restoredScope === packScope) &&
            (usePacks.getState().preparedThemeId === theme ||
              ALL_THEMES.includes(theme)) &&
            usePacks.getState().packs === packs &&
            useChat.getState().runEpoch === runtimeRun &&
            useChat.getState().identityEpoch === runtimeIdentity &&
            useChat.getState().myAccountId === accountId &&
            useChat.getState().unreadOwner === owner &&
            useTheme.getState().theme === theme &&
            useTheme.getState().wallpaperEnabled === wallpaperEnabled &&
            useTheme.getState().packWallpaperIds === wallpaperSelections))
      );
    };
    const pack =
      user && !locked && wallpaperEnabled ? installedTheme(theme) : undefined;
    const wallpaper = pack
      ? (selectedPackWallpaper(pack, wallpaperSelections)?.url ??
        pack.wallpaper ??
        null)
      : null;
    void prepareInitialPresentation(wallpaper, current, {
      acknowledge: async () => {
        presentationAcknowledged.current = true;
        await initialPresentationReady();
      },
    }).catch(() => {
      /* Native fallback also covers a missing browser bridge or failed image. */
    });
    return () => {
      active = false;
    };
  }, [
    user,
    generation,
    locked,
    booting,
    loggingOut,
    appearanceReady,
    selectedThemePrepared,
    packScope,
    packs,
    selectedTheme,
    theme,
    wallpaperEnabled,
    wallpaperSelections,
    runtimeRun,
    runtimeIdentity,
    accountId,
    owner,
  ]);

  // The authenticated lifetime starts before the lazy chat view downloads.
  // Keep identity verification and private appearance with that lifetime so
  // the startup canvas can use the same account-scoped assets as the chat.
  useEffect(() => {
    if (owner && !locked) return startChat();
  }, [owner, generation, locked, startChat]);

  useEffect(() => {
    if (owner && !locked && accountId && unreadOwner === owner)
      return startLinkedAppearance(owner);
  }, [
    owner,
    generation,
    locked,
    unreadOwner,
    accountId,
    runtimeRun,
    runtimeIdentity,
  ]);

  // Restore an existing unlocked native session after renderer reload first.
  // Cold startup may use "Stay signed in" credentials from the OS keychain.
  // Keep the unlocking splash until that decision avoids flashing the login form.
  useEffect(() => {
    void (async () => {
      try {
        const lockedUser = await auth.lockStatus();
        if (lockedUser) {
          useAppLock.setState({ locked: true });
          useAuth.setState({ user: lockedUser, booting: false });
          return;
        }
      } catch {
        /* browser preview or native bridge unavailable */
      }
      await tryAutoLogin();
    })();
  }, [tryAutoLogin]);

  useEffect(() => {
    useAvatars.getState().setOwner(owner);
    useSettings.getState().setOwner(owner);
    if (owner && !locked) void loadAvatars();
  }, [owner, locked, loadAvatars]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen("app-locked", () => {
      void useAppLock.getState().refresh();
    })
      .then((stop) => {
        if (active) unlisten = stop;
        else stop();
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!owner || locked) return;
    let lastSent = 0;
    const activity = () => {
      const now = Date.now();
      if (now - lastSent < 1000) return;
      lastSent = now;
      void auth.noteActivity().catch(() => {});
    };
    activity();
    window.addEventListener("pointerdown", activity);
    window.addEventListener("keydown", activity);
    return () => {
      window.removeEventListener("pointerdown", activity);
      window.removeEventListener("keydown", activity);
    };
  }, [owner, generation, locked]);

  useEffect(() => {
    if (owner && !locked)
      void auth
        .setCallActive(callPhase !== "idle" && callPhase !== "ended")
        .catch(() => {});
  }, [owner, generation, locked, callPhase]);

  useEffect(() => {
    if (!owner || locked) return;
    const check = () => {
      void refreshLock();
    };
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [owner, generation, locked, refreshLock]);

  useEffect(() => {
    if (!owner || locked || autoLockSeconds === 0) return;
    let timer: ReturnType<typeof setTimeout>;
    const schedule = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (useCalls.getState().phase !== "idle") {
          schedule();
        } else {
          void lock();
        }
      }, autoLockSeconds * 1000);
    };
    const onVisibility = () => {
      if (
        document.hidden &&
        lockWhenHidden &&
        useCalls.getState().phase === "idle"
      ) {
        void lock();
      } else if (document.hidden) {
        schedule();
      } else {
        void refreshLock();
        schedule();
      }
    };
    const onFocus = () => {
      void refreshLock();
      schedule();
    };
    schedule();
    window.addEventListener("pointerdown", schedule);
    window.addEventListener("keydown", schedule);
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("pointerdown", schedule);
      window.removeEventListener("keydown", schedule);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [
    owner,
    generation,
    locked,
    autoLockSeconds,
    lockWhenHidden,
    lock,
    refreshLock,
  ]);

  return (
    <>
      {owner && !locked && !loggingOut && (
        <ExternalSelectionBridge key={generation} />
      )}
      {/* macOS overlay title bar is transparent and covered by the webview, so the top
          title-bar band isn't draggable unless we mark it. One full-width strip (the
          ~28px traffic-light zone, where no controls sit — the headers are inset below it)
          makes every screen draggable. Frameless (Win/Linux) drags via WindowControls +
          the per-screen strips. */}
      {isMacOverlay() && (
        <div
          aria-hidden
          data-tauri-drag-region
          className="fixed inset-x-0 top-0 z-40 h-7"
        />
      )}
      {/* Custom min/max/close for the frameless window (Windows/Linux); null on macOS/web. */}
      <WindowControls />
      {(!user || locked) && <EntryScreenAbout />}
      {owner && !locked && (
        <SensitiveVerificationDialog
          key={`${owner}:${generation}`}
          owner={owner}
          generation={generation}
        />
      )}
      <div
        className="contents"
        data-appearance-ready={appearanceReady ? "" : undefined}
      >
        {user && locked ? (
          <LockScreen />
        ) : user ? (
          <TranslationSessionProvider
            owner={user.id}
            account={accountId}
            generation={generation}
          >
            <Suspense
              fallback={
                <Unlocking appearance label={t("redesign.loadingContacts")} />
              }
            >
              <ChatApp />
            </Suspense>
          </TranslationSessionProvider>
        ) : loggingOut ? (
          <Unlocking label={t("common.loading")} />
        ) : booting ? (
          <Unlocking label={t("login.resuming")} />
        ) : (
          <LoginScreen />
        )}
      </div>
    </>
  );
}

function LockScreen() {
  const displayName = useAppDisplayName();
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const attemptedMacAuth = useRef(false);
  const busy = useAppLock((s) => s.busy);
  const error = useAppLock((s) => s.error);
  const unlock = useAppLock((s) => s.unlock);
  const logout = useAuth((s) => s.logout);
  useEffect(() => {
    if (!isMacOverlay() || busy || attemptedMacAuth.current) return;
    const tryMacAuth = () => {
      if (document.hidden || attemptedMacAuth.current) return;
      attemptedMacAuth.current = true;
      void unlock();
    };
    tryMacAuth();
    document.addEventListener("visibilitychange", tryMacAuth);
    return () => document.removeEventListener("visibilitychange", tryMacAuth);
  }, [unlock, busy]);
  return (
    <main
      data-testid="lock-screen"
      className="flex h-full items-center justify-center bg-background px-6"
    >
      <form
        className="w-full max-w-sm space-y-4 rounded-xl border border-border bg-card p-7 shadow-elevation"
        onSubmit={(event) => {
          event.preventDefault();
          if (!isMacOverlay()) void unlock(password);
        }}
      >
        <LockKeyhole
          className="h-7 w-7 text-muted-foreground"
          aria-hidden="true"
        />
        <h1 className="text-xl font-semibold">
          {t("settings.lockedTitle", { appName: displayName })}
        </h1>
        <p className="text-sm text-muted-foreground">
          {t("settings.lockedDescription")}
        </p>
        {!isMacOverlay() && (
          <input
            type="password"
            autoComplete="current-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={t("login.password")}
            className="w-full rounded-md border border-input bg-background px-3 py-2 text-sm"
          />
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        {!isMacOverlay() && (
          <button
            type="submit"
            disabled={busy || !password}
            className="w-full rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground disabled:opacity-50"
          >
            {t("settings.unlock")}
          </button>
        )}
        {isMacOverlay() && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void unlock()}
            className="w-full rounded-md border border-border px-4 py-2 text-sm disabled:opacity-50"
          >
            {t("settings.useTouchId")}
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            void logout().finally(() =>
              useAppLock.setState({ locked: false, error: null }),
            );
          }}
          className="w-full px-4 py-2 text-sm text-muted-foreground hover:text-foreground"
        >
          {t("sidebar.signOut")}
        </button>
      </form>
    </main>
  );
}

/** A minimal centered splash shown while the auto-login attempt resolves. */
function Unlocking({
  label,
  appearance = false,
}: {
  label: string;
  appearance?: boolean;
}) {
  return (
    <div
      data-appearance-canvas={appearance ? "" : undefined}
      className="flex h-full items-center justify-center bg-background"
    >
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="h-4 w-4 animate-spin" />
        {label}
      </div>
    </div>
  );
}
