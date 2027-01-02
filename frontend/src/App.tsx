import { PairingSession } from "@/features/chat/pairingSession";
import { createPortal } from "react-dom";
import { HelpDialog } from "@/features/help/HelpDialog";
import {
  acknowledgeWhenReady,
  TrayDestination,
  useTrayNavigation,
} from "@/lib/trayNavigation";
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
import {
  isMacOverlay,
  isTauri,
  needsCustomWindowControls,
} from "@/lib/platform";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePacks, installedTheme } from "@/store/packs";
import { useTheme, selectedPackWallpaper, ALL_THEMES } from "@/lib/theme";
import { prepareInitialPresentation } from "@/lib/initialPresentation";
import { initialPresentationReady } from "@/lib/api/window";
import { startLinkedAppearance } from "@/lib/linkedDevices/appearance";
import { useAvatars } from "@/store/avatars";
import { useAppLock } from "@/store/appLock";
import { useSettings } from "@/store/settings";
import { useCalls } from "@/store/calls";
import { auth } from "@/lib/api";
import { listen } from "@tauri-apps/api/event";

function callActive(phase: ReturnType<typeof useCalls.getState>["phase"]) {
  return phase !== "idle" && phase !== "ended";
}

const ChatApp = lazy(() =>
  import("@/features/chat/ChatApp").then(({ ChatApp }) => ({
    default: ChatApp,
  })),
);

// The signed-in sidebar owns menu navigation while chat is mounted.
function HideFailure() {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!isTauri()) return;
    let live = true;
    const registration = listen<boolean>(
      "main-window-hide-result",
      ({ payload }) => {
        if (live) setFailed(!payload);
      },
    );
    void registration.catch(() => {
      /* Native Hide remains available for retry. */
    });
    return () => {
      live = false;
      void registration.then((stop) => stop()).catch(() => {});
    };
  }, []);
  return failed ? (
    <TrayFailure
      message={t("windowControls.hideFailed")}
      retry={() => setFailed(false)}
      dismiss
    />
  ) : null;
}
function TrayFailure({
  dismiss = false,
  retry,
  message,
}: {
  retry: () => void;
  message: string;
  dismiss?: boolean;
}) {
  const { t } = useTranslation();
  const [dialog, setDialog] = useState<Element | null>(null);
  useEffect(() => {
    const update = () =>
      setDialog(
        document.querySelector(
          '[role="dialog"][data-state="open"]:not([aria-hidden="true"])',
        ),
      );
    update();
    const observer = new MutationObserver(update);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributeFilter: ["data-state", "aria-hidden"],
    });
    return () => observer.disconnect();
  }, []);
  const notice = (
    <div
      role="alert"
      className={
        dialog
          ? "max-h-[35dvh] overflow-auto rounded border bg-popover p-2 text-sm"
          : "fixed inset-x-4 top-10 z-[80] max-h-[calc(100dvh-3rem)] overflow-y-auto [overflow-wrap:anywhere] mx-auto max-w-md rounded-lg border bg-popover p-3 text-sm text-foreground"
      }
    >
      {message}{" "}
      <button
        className="min-h-9 underline"
        onClick={() => {
          const controls = (dialog ?? document).querySelectorAll<HTMLElement>(
            'input:not(:disabled),button:not(:disabled),[tabindex="0"]',
          );
          const next = Array.from(controls).find(
            (el) =>
              !el.closest(
                '[role="alert"],[inert],[aria-hidden="true"],[data-testid="window-controls"]',
              ) && el.getClientRects().length,
          );
          next?.focus({ preventScroll: true });
          retry();
        }}
      >
        {t(dismiss ? "common.dismiss" : "common.retry")}
      </button>
    </div>
  );
  return dialog ? createPortal(notice, dialog) : notice;
}
function EntryScreenAbout({
  locked,
  help,
  setHelp,
}: {
  locked: boolean;
  help: boolean;
  setHelp: (value: boolean) => void;
}) {
  const { t } = useTranslation();
  const [AboutDialog, loaded] =
    useState<typeof import("@/features/chat/AboutDialog").AboutDialog>();
  const [loadFailed, failLoad] = useState(false);
  const [attempt, retryLoad] = useState(0);
  const trayOrigin = useRef<HTMLElement | null>(null);
  const [restricted, setRestricted] = useState(false);
  const [open, setOpen] = useState(false);
  const { destination, failed, retry } = useTrayNavigation(
    locked ? "locked" : "entry",
  );
  useEffect(() => {
    if (!destination) return;
    const payload = destination.target;
    const active = document.activeElement;
    if (
      active instanceof HTMLElement &&
      active !== document.body &&
      !active.closest('[role="dialog"],[data-testid="tray-entry-notice"]')
    )
      trayOrigin.current = active;
    setOpen(payload === "about");
    setHelp(payload === "help" && !locked);
    setRestricted(
      payload === "settings" ||
        payload === "diagnostics" ||
        (locked && payload === "help"),
    );
  }, [destination, locked, setHelp]);
  useEffect(() => {
    if (help) setRestricted(false);
  }, [help]);
  useEffect(() => {
    if (!open || AboutDialog) return;
    let current = true;
    failLoad(false);
    void import("@/features/chat/AboutDialog").then(
      (module) => {
        if (current) loaded(() => module.AboutDialog);
      },
      () => {
        if (current) failLoad(true);
      },
    );
    return () => {
      current = false;
    };
  }, [open, AboutDialog, attempt]);
  useEffect(() => {
    if (!destination) return;
    if (
      destination.target === "about"
        ? open && !!AboutDialog
        : destination.target === "help" && !locked
          ? help
          : restricted
    )
      return acknowledgeWhenReady(
        destination,
        restricted
          ? '[data-testid="tray-entry-notice"]'
          : `[data-testid="${destination.target}-dialog"]`,
      );
  }, [destination, locked, open, help, restricted, AboutDialog]);
  const restoreOrigin = (event?: Event) => {
    const previous = trayOrigin.current;
    trayOrigin.current = null;
    const trigger =
      previous?.isConnected &&
      previous.getClientRects().length &&
      !previous.matches(":disabled")
        ? previous
        : document.querySelector<HTMLButtonElement>(
            locked
              ? '[data-testid="lock-screen"] :is(input,button):not(:disabled)'
              : '[data-testid="login-help"]',
          );
    if (trigger) {
      event?.preventDefault();
      trigger.focus();
    }
  };
  const failure = failed ? (
    <TrayFailure retry={retry} message={t("login.trayEntryFailed")} />
  ) : null;
  if (failed && !open && !help) return failure;
  if (restricted && !help && !open)
    return (
      <div
        role="status"
        data-testid="tray-entry-notice"
        className="fixed inset-x-4 top-10 z-[80] max-h-[calc(100dvh-3rem)] overflow-y-auto [overflow-wrap:anywhere] mx-auto flex max-w-md items-center justify-between gap-3 rounded-lg border bg-popover p-3 text-sm text-foreground shadow-lg"
      >
        {t(locked ? "login.trayUnlock" : "login.traySignIn")}
        <button
          type="button"
          className="min-h-9 shrink-0 rounded px-2 underline"
          onClick={() => {
            setRestricted(false);
            restoreOrigin();
          }}
        >
          {t("common.dismiss")}
        </button>
      </div>
    );
  if (help && !locked)
    return (
      <>
        {failure}
        <HelpDialog
          open
          onOpenChange={setHelp}
          onCloseAutoFocus={restoreOrigin}
        />
      </>
    );
  if (!open) return null;
  if (AboutDialog)
    return (
      <>
        {failure}
        <AboutDialog
          open
          onOpenChange={setOpen}
          onCloseAutoFocus={restoreOrigin}
          hideTrigger
        />
      </>
    );
  return (
    <div
      role="status"
      className="fixed inset-x-4 top-10 z-[80] max-h-[calc(100dvh-3rem)] overflow-y-auto [overflow-wrap:anywhere] mx-auto max-w-md rounded-lg border bg-popover p-3 text-sm"
    >
      {loadFailed ? (
        <>
          {t("common.loadFailed")}{" "}
          <button className="underline" onClick={() => retryLoad((n) => n + 1)}>
            {t("common.retry")}
          </button>
        </>
      ) : (
        t("common.loading")
      )}
      <button
        className="ml-3 underline"
        onClick={() => {
          setOpen(false);
          restoreOrigin();
        }}
      >
        {t("common.close")}
      </button>
    </div>
  );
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
  const [entryHelp, setEntryHelp] = useState(false);
  const booting = useAuth((s) => s.booting);
  const loggingOut = useAuth((s) => s.loggingOut);
  const tryAutoLogin = useAuth((s) => s.tryAutoLogin);
  const loadAvatars = useAvatars((s) => s.load);
  useEffect(() => {
    if (user) setEntryHelp(false);
  }, [user]);
  const locked = useAppLock((s) => s.locked);
  const lock = useAppLock((s) => s.lock);
  const refreshLock = useAppLock((s) => s.refresh);
  const autoLockSeconds = useSettings((s) => s.privacy.auto_lock_seconds);
  const lockWhenHidden = useSettings((s) => s.privacy.lock_when_hidden);
  const callPhase = useCalls((s) => s.phase);
  const loginOperation = useAuth((s) => s.loginOperation);
  const generation = useAuth((s) => s.generation);
  const tray = useTrayNavigation(
    owner && !locked ? JSON.stringify([owner, generation]) : null,
  );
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
      if (active) void useAppLock.getState().refresh(true);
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
      void auth.setCallActive(callActive(callPhase)).catch(() => {});
  }, [owner, generation, locked, callPhase]);

  useEffect(() => {
    if (!owner || locked) return;
    let retired = false;
    let reading = false;
    let dirty = false;
    let previous: Element | null = null;
    const cover = () => {
      if (document.body.hasAttribute("data-checking-lock")) return;
      previous = document.activeElement;
      document.body.setAttribute("data-checking-lock", "");
      document.body.inert = true;
    };
    const uncover = (restore: boolean) => {
      if (!document.body.hasAttribute("data-checking-lock")) return;
      document.body.removeAttribute("data-checking-lock");
      document.body.inert = false;
      if (
        restore &&
        previous instanceof HTMLElement &&
        previous.isConnected &&
        document.activeElement === document.body
      )
        previous.focus({ preventScroll: true });
      previous = null;
    };
    // Include portalled surfaces without tearing down ongoing calls or drafts.
    const check = async () => {
      // Manual lock hides chat before IPC. Only an automatic policy can
      // lock independently in the background. Never trust unloaded defaults.
      const {
        owner: settingsOwner,
        preferenceState,
        privacy,
      } = useSettings.getState();
      if (
        settingsOwner !== owner ||
        preferenceState !== "loaded" ||
        privacy.auto_lock_seconds !== 0 ||
        privacy.lock_when_hidden !== false
      )
        cover();
      if (document.hidden) return;
      dirty = true;
      if (reading) return;
      reading = true;
      try {
        while (
          dirty &&
          !retired &&
          !document.hidden &&
          !useAppLock.getState().locked
        ) {
          dirty = false;
          await refreshLock();
        }
      } finally {
        reading = false;
        if (
          !retired &&
          !document.hidden &&
          !useAppLock.getState().locked &&
          useAuth.getState().generation === generation
        )
          uncover(true);
      }
    };
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      retired = true;
      uncover(false);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [owner, generation, locked, refreshLock]);

  useEffect(() => {
    if (!owner || locked || (!lockWhenHidden && autoLockSeconds === 0)) return;
    let timer: ReturnType<typeof setTimeout>;
    const schedule = () => {
      if (!autoLockSeconds) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (callActive(useCalls.getState().phase)) {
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
        !callActive(useCalls.getState().phase)
      ) {
        void lock();
      } else {
        schedule();
      }
    };
    const onFocus = schedule;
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
  }, [owner, generation, locked, autoLockSeconds, lockWhenHidden, lock]);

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
      <HideFailure />
      {tray.failed && (
        <TrayFailure retry={tray.retry} message={t("login.trayUnavailable")} />
      )}
      {(!user || locked) && (
        <EntryScreenAbout
          help={entryHelp}
          setHelp={setEntryHelp}
          locked={!!user && locked}
          key={user ? "locked" : "signed-out"}
        />
      )}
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
        {user ? (
          <PairingSession key={`${user.id}:${loginOperation}`}>
            {locked ? (
              <LockScreen />
            ) : (
              <TranslationSessionProvider
                owner={user.id}
                account={accountId}
                generation={generation}
              >
                <TrayDestination.Provider value={tray.destination}>
                  <Suspense
                    fallback={
                      <Unlocking
                        appearance
                        label={t("redesign.loadingContacts")}
                      />
                    }
                  >
                    <ChatApp />
                  </Suspense>
                </TrayDestination.Provider>
              </TranslationSessionProvider>
            )}
          </PairingSession>
        ) : loggingOut ? (
          <Unlocking label={t("common.loading")} />
        ) : booting ? (
          <Unlocking label={t("login.resuming")} />
        ) : (
          <LoginScreen trayManaged onHelp={() => setEntryHelp(true)} />
        )}
      </div>
    </>
  );
}

function EntryDragRegion() {
  return needsCustomWindowControls() ? (
    <div
      aria-hidden
      data-tauri-drag-region
      className="fixed left-0 right-36 top-0 z-40 h-8"
    />
  ) : null;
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
      className="flex h-full overflow-y-auto bg-background px-6 pt-8"
    >
      <EntryDragRegion />
      <form
        className="m-auto w-full max-w-sm space-y-4 rounded-xl border border-border bg-card p-7 shadow-elevation"
        onSubmit={(event) => {
          event.preventDefault();
          if (!isMacOverlay() && !busy && password) void unlock(password);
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
            aria-label={t("login.password")}
            autoFocus
            readOnly={busy}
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
            const expected = useAuth.getState().generation + 1;
            void logout()
              .then(() => {
                const state = useAuth.getState();
                if (
                  !state.user &&
                  state.generation === expected &&
                  !state.loggingOut
                )
                  useAppLock.setState({ locked: false, error: null });
              })
              .catch(() => useAppLock.setState({ error: t("common.retry") }));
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
      role="status"
      data-appearance-canvas={appearance ? "" : undefined}
      className="flex h-full items-center justify-center bg-background"
    >
      <EntryDragRegion />
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="h-4 w-4 motion-safe:animate-spin" />
        {label}
      </div>
    </div>
  );
}
