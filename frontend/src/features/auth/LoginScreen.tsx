import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useCallback, useEffect, useRef, useState } from "react";
import { BookOpen, Eye, EyeOff, Loader2, ShieldCheck } from "lucide-react";
import { motion } from "framer-motion";
import { useTranslation } from "react-i18next";
import { useTrayNavigation } from "@/lib/trayNavigation";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { Logo } from "@/components/Logo";
import { fadeSlideUp, useMotionOK } from "@/lib/motion";
import { settings as settingsApi } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import { isMacOverlay, needsCustomWindowControls } from "@/lib/platform";
import { useAuth } from "@/store/auth";
import { RestoreBackup } from "./RestoreBackup";
import { DeviceEnrollmentDialog } from "./DeviceEnrollmentDialog";
import { HelpDialog } from "@/features/help/HelpDialog";

/**
 * The hero. Opening on the most characteristic thing in mesh-talk's world: a
 * cryptographic identity on a calm ink surface. The locally bundled brand mark and
 * clear sign-in form keep first run focused on the account the user is unlocking.
 */
export function LoginScreen({
  trayManaged = false,
  onHelp,
}: { trayManaged?: boolean; onHelp?: () => void } = {}) {
  const displayName = useAppDisplayName();
  const { t } = useTranslation();
  const ok = useMotionOK();
  const {
    login,
    register,
    loading,
    error,
    clearError,
    suggestedLoginName,
    savedLoginPrompt,
    tryAutoLogin,
  } = useAuth();
  const [tab, setTab] = useState<"signin" | "register">("signin");
  const [manual, setManual] = useState(false);
  const saved = tab === "signin" && !manual && !!savedLoginPrompt;
  const [username, setUsername] = useState(suggestedLoginName ?? "");
  const [password, setPassword] = useState("");
  const [totp, setTotp] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const tray = useTrayNavigation(trayManaged ? null : "login");
  const destination = tray.destination;
  useEffect(() => {
    if (!destination) return;
    setHelpOpen(destination.target === "help");
    destination.acknowledge();
  }, [destination]);
  // "Stay signed in" reflects the persisted backend setting (default on); the login
  // command reads it server-side, so we persist the toggle as the user flips it.
  const [stay, setStay] = useState(true);
  const [stayLoaded, setStayLoaded] = useState(false);
  const [staySaving, setStaySaving] = useState(false);
  const [stayError, setStayError] = useState<string | null>(null);
  const [stayErrorKind, setStayErrorKind] = useState<"load" | "save">("load");

  const stayRequest = useRef(0);
  const loadStay = useCallback(() => {
    const request = ++stayRequest.current;
    setStayLoaded(false);
    setStayError(null);
    void settingsApi.get().then(
      (s) => {
        if (request !== stayRequest.current) return;
        setStay(s.stay_signed_in);
        setStayLoaded(true);
      },
      (e) => {
        if (request !== stayRequest.current) return;
        setStayErrorKind("load");
        setStayError(t("settings.loadFailed", { error: errorMessage(e) }));
      },
    );
  }, [t]);

  useEffect(() => {
    const requests = stayRequest;
    loadStay();
    return () => {
      requests.current++;
    };
  }, [loadStay]);

  const onStay = async (v: boolean) => {
    if (!stayLoaded || staySaving) return;
    ++stayRequest.current;
    setStaySaving(true);
    setStayError(null);
    try {
      await settingsApi.update({ stay_signed_in: v });
      ++stayRequest.current;
      setStayLoaded(true);
      setStayError(null);
      setStay(v);
    } catch (e) {
      ++stayRequest.current;
      setStayLoaded(true);
      setStayErrorKind("save");
      setStayError(t("settings.saveFailed", { error: errorMessage(e) }));
    } finally {
      setStaySaving(false);
    }
  };

  const invalidCredentials = error === "Invalid username or password";
  const invalidCode =
    error?.includes("TOTP_INVALID") || error?.includes("TOTP_REQUIRED");
  useEffect(() => {
    if (
      loading ||
      tab !== "signin" ||
      document.querySelector('[role="dialog"]')
    )
      return;
    const field = invalidCode ? "totp" : invalidCredentials ? "password" : null;
    if (field) document.getElementById(field)?.focus();
  }, [loading, tab, invalidCode, invalidCredentials]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setNotice(null);
    if (saved) {
      await tryAutoLogin(totp || undefined);
    } else if (tab === "signin") {
      await login(username.trim(), password, totp || undefined);
    } else {
      await register(username.trim(), password);
      // Creation and entry are distinct outcomes: never register twice after a
      // successful creation whose sign-in failed. Keep the user's input for retry.
      if (useAuth.getState().createdUsername === username.trim()) {
        setManual(true);
        setShowPassword(false);
        setNotice(t("login.createdEntryFailed"));
        setTab("signin");
      }
    }
  };

  // A deliberate change of identity or mode retires secrets. A failed submit stays editable.
  const onTab = (v: string) => {
    setTab(v as "signin" | "register");
    clearError();
    setPassword("");
    setTotp("");
    setShowPassword(false);
    setNotice(null);
  };

  return (
    <div className="login-stage relative flex h-full items-start justify-center overflow-auto bg-background p-6">
      {/* Frameless window (Windows/Linux) has no native bar to grab — a thin top strip drags
          it. (macOS is covered by the app-level top drag strip in App.tsx.) Skipped in a
          plain browser (e2e/dev tab) where there's no window to move. */}
      {needsCustomWindowControls() && (
        <div
          data-tauri-drag-region
          className="fixed left-0 right-36 top-0 z-10 h-8"
        />
      )}
      <div
        className="login-panel relative my-auto w-full max-w-sm py-4"
        data-mode={tab}
      >
        <motion.div
          initial={false}
          animate="visible"
          variants={fadeSlideUp}
          className={`${tab === "register" ? "mb-4" : "mb-6"} flex flex-col items-center text-center`}
        >
          {/* The app mark opens the first-run screen; IdentityGlyph remains the avatar. */}
          <div className="relative mb-4">
            <motion.div
              initial={false}
              animate={{ opacity: 1, scale: 1 }}
              transition={{ duration: 0.32, ease: [0.22, 1, 0.36, 1] }}
            >
              <Logo size={64} />
            </motion.div>
          </div>

          <h1 className="font-display text-2xl font-semibold tracking-tight">
            {displayName}
          </h1>
          <p className="mt-1.5 flex items-center gap-1.5 text-[13px] text-muted-foreground">
            <ShieldCheck className="h-3.5 w-3.5 text-verified" />
            {t("login.tagline")}
          </p>
          {tab === "register" ? (
            <ol className="mt-4 max-w-xs space-y-1.5 text-left text-sm leading-5 text-muted-foreground">
              <li className="flex gap-2">
                <span className="font-mono text-signal">1.</span>
                {t("redesign.identityStep")}
              </li>
              <li className="flex gap-2">
                <span className="font-mono text-signal">2.</span>
                {t("redesign.discoveryStep")}
              </li>
            </ol>
          ) : (
            <p className="mt-3 max-w-xs text-[13px] leading-5 text-muted-foreground">
              {t("redesign.returning")}
            </p>
          )}
          {isMacOverlay() && (
            <p
              className="mt-3 max-w-xs text-xs leading-5 text-foreground/80"
              data-testid="mac-auth-guidance"
            >
              {t("login.macAuthGuidance")}
            </p>
          )}
        </motion.div>

        <motion.div
          initial={false}
          animate="visible"
          variants={fadeSlideUp}
          transition={{ delay: ok ? 0.06 : 0 }}
          className="login-form-shell rounded-lg border bg-card p-5"
        >
          <Tabs value={tab} onValueChange={onTab}>
            <TabsList className="grid w-full grid-cols-2">
              <TabsTrigger
                value="signin"
                disabled={loading}
                data-testid="login-tab-signin"
              >
                {t("login.signIn")}
              </TabsTrigger>
              <TabsTrigger
                value="register"
                disabled={loading}
                data-testid="login-tab-register"
              >
                {t("login.createAccount")}
              </TabsTrigger>
            </TabsList>

            <TabsContent value={tab} forceMount>
              <form
                onSubmit={submit}
                className="mt-4 space-y-3.5"
                data-testid="login-form"
                aria-busy={loading}
              >
                {saved && (
                  <div className="space-y-2">
                    <p className="text-sm">
                      {t(
                        savedLoginPrompt === "code"
                          ? "login.savedCode"
                          : "login.savedRetry",
                      )}
                    </p>
                    <button
                      type="button"
                      className="text-sm underline"
                      disabled={loading}
                      onClick={() => {
                        setManual(true);
                        setTotp("");
                        clearError();
                      }}
                    >
                      {t("login.manual")}
                    </button>
                  </div>
                )}
                {!saved && (
                  <>
                    <div className="space-y-2">
                      <Label htmlFor="username">{t("login.username")}</Label>
                      <Input
                        id="username"
                        data-testid="login-username"
                        autoFocus
                        autoComplete="username"
                        autoCapitalize="none"
                        spellCheck={false}
                        value={username}
                        disabled={loading}
                        onChange={(e) => {
                          setUsername(e.target.value);
                          setNotice(null);
                          setPassword("");
                          setShowPassword(false);
                          setTotp("");
                          clearError();
                        }}
                        placeholder={t(
                          tab === "register"
                            ? "login.newUsernamePlaceholder"
                            : "login.usernamePlaceholder",
                        )}
                      />
                    </div>
                    <div className="space-y-2">
                      <Label htmlFor="password">{t("login.password")}</Label>
                      <div className="relative">
                        <Input
                          id="password"
                          data-testid="login-password"
                          type={showPassword ? "text" : "password"}
                          className="pr-12 text-foreground"
                          spellCheck={false}
                          autoCapitalize="none"
                          aria-invalid={invalidCredentials}
                          aria-describedby={
                            invalidCredentials
                              ? "password-guidance login-error"
                              : "password-guidance"
                          }
                          disabled={loading}
                          autoComplete={
                            tab === "signin"
                              ? "current-password"
                              : "new-password"
                          }
                          value={password}
                          onChange={(e) => setPassword(e.target.value)}
                          placeholder={t(
                            tab === "register"
                              ? "login.newPasswordPlaceholder"
                              : "login.passwordPlaceholder",
                          )}
                        />
                        <button
                          type="button"
                          aria-label={t(
                            showPassword
                              ? "login.hidePassword"
                              : "login.showPassword",
                          )}
                          aria-pressed={showPassword}
                          onClick={() => setShowPassword((value) => !value)}
                          className="absolute inset-y-0 right-0 flex w-11 items-center justify-center rounded-r-md text-foreground/80 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          {showPassword ? (
                            <EyeOff className="h-4 w-4" aria-hidden="true" />
                          ) : (
                            <Eye className="h-4 w-4" aria-hidden="true" />
                          )}
                        </button>
                      </div>
                      <p
                        id="password-guidance"
                        className="text-xs leading-5 text-foreground/80"
                      >
                        {t(
                          tab === "register"
                            ? "login.passwordGuidance"
                            : "login.signInGuidance",
                        )}
                      </p>
                      {tab === "signin" && (
                        <details className="text-xs leading-5 text-foreground/80">
                          <DisclosureSummary className="cursor-pointer font-medium">
                            {t("login.forgotPassword")}
                          </DisclosureSummary>
                          <p className="mt-1">{t("login.findSavedPassword")}</p>
                        </details>
                      )}
                    </div>

                    <div className="space-y-1.5 rounded-md bg-muted/50 p-3">
                      <label className="flex cursor-pointer items-center gap-2 text-sm font-medium text-foreground">
                        <input
                          type="checkbox"
                          data-testid="login-stay-signed-in"
                          ref={(node) => {
                            if (node) node.indeterminate = !stayLoaded;
                          }}
                          aria-busy={(!stayLoaded && !stayError) || staySaving}
                          checked={stayLoaded && stay}
                          onChange={(e) => void onStay(e.target.checked)}
                          disabled={!stayLoaded || staySaving || loading}
                          className="h-4 w-4 rounded border-input accent-signal"
                        />
                        {t("login.staySignedIn")}
                      </label>
                      <p className="pl-6 text-xs leading-5 text-foreground/80">
                        {t(
                          isMacOverlay()
                            ? "login.stayMacDescription"
                            : "login.stayDescription",
                        )}
                      </p>
                    </div>
                  </>
                )}
                {tab === "signin" &&
                  (!saved || savedLoginPrompt === "code") && (
                    <div>
                      <Label htmlFor="totp">{t("totp.code")}</Label>
                      <Input
                        id="totp"
                        aria-invalid={!!invalidCode}
                        aria-describedby={
                          invalidCode ? "login-error" : undefined
                        }
                        autoComplete="one-time-code"
                        value={totp}
                        onChange={(e) => setTotp(e.target.value)}
                        disabled={loading}
                      />
                    </div>
                  )}
                {stayError && (
                  <div
                    role="alert"
                    className="flex items-start justify-between gap-2 text-sm text-destructive"
                  >
                    <span>{stayError}</span>
                    <button
                      type="button"
                      onClick={
                        stayErrorKind === "load"
                          ? loadStay
                          : () => setStayError(null)
                      }
                      className="font-medium underline underline-offset-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      {t(
                        stayErrorKind === "load"
                          ? "contactVisibility.retry"
                          : "common.dismiss",
                      )}
                    </button>
                  </div>
                )}
                {error && (
                  <p
                    id="login-error"
                    role="alert"
                    className="text-sm font-medium text-destructive"
                  >
                    {error === "SAVED_LOGIN_CLEANUP_FAILED"
                      ? t("login.cleanupFailed")
                      : error === "Invalid username or password"
                        ? t("login.invalidCredentials")
                        : error.includes("TOTP_REQUIRED")
                          ? t("totp.required")
                          : error.includes("TOTP_INVALID")
                            ? t("totp.invalid")
                            : error}
                  </p>
                )}
                {tray.failed && (
                  <div role="alert" className="text-sm">
                    {t("login.trayEntryFailed")}{" "}
                    <button
                      type="button"
                      onClick={tray.retry}
                      className="underline"
                    >
                      {t("common.retry")}
                    </button>
                  </div>
                )}
                {notice && (
                  <p role="status" className="text-sm font-medium text-signal">
                    {notice}
                  </p>
                )}

                <Button
                  type="submit"
                  data-testid="login-submit"
                  className="w-full"
                  disabled={
                    loading ||
                    !stayLoaded ||
                    !!stayError ||
                    staySaving ||
                    (saved
                      ? savedLoginPrompt === "code" && !totp.trim()
                      : !username.trim() || !password) ||
                    (tab === "register" && password.trim().length < 8)
                  }
                >
                  {loading && (
                    <Loader2 className="h-4 w-4 motion-safe:animate-spin" />
                  )}
                  {!stayError && (!stayLoaded || staySaving) ? (
                    <span role="status">
                      {t(staySaving ? "settings.saving" : "common.loading")}
                    </span>
                  ) : loading ? (
                    t(
                      tab === "signin"
                        ? "login.signingIn"
                        : "login.creatingIdentity",
                    )
                  ) : saved ? (
                    t("login.useSaved")
                  ) : tab === "signin" ? (
                    t("login.signIn")
                  ) : (
                    t("login.createAndEnter")
                  )}
                </Button>
              </form>
            </TabsContent>
          </Tabs>
        </motion.div>

        <div className="mt-3">
          <DeviceEnrollmentDialog
            onSignIn={(name) => {
              onTab("signin");
              setManual(true);
              setUsername(name ?? "");
            }}
          />
        </div>

        <div className="mt-3">
          <RestoreBackup
            onRestored={(restoredUsername) => {
              onTab("signin");
              setManual(true);
              setUsername(restoredUsername);
              setNotice(t("recovery.signInNext"));
            }}
            onStartFresh={() => onTab("register")}
          />
        </div>

        {onHelp ? (
          <Button
            variant="ghost"
            size="sm"
            className="mt-2 w-full text-muted-foreground"
            data-testid="login-help"
            onClick={onHelp}
          >
            <BookOpen className="h-4 w-4" />
            {t("help.title")}
          </Button>
        ) : (
          <HelpDialog
            open={helpOpen}
            onOpenChange={setHelpOpen}
            trigger={
              <Button
                variant="ghost"
                size="sm"
                className="mt-2 w-full text-muted-foreground"
                data-testid="login-help"
              >
                <BookOpen className="h-4 w-4" />
                {t("help.title")}
              </Button>
            }
          />
        )}
      </div>
    </div>
  );
}
