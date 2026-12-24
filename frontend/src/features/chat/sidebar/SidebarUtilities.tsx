import { createPortal } from "react-dom";
import {
  useLayoutEffect,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import {
  LogOut,
  UsersRound,
  BookOpen,
  Info,
  LockKeyhole,
  MoreHorizontal,
  Moon,
  Radar,
  Settings,
  Sun,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { acknowledgeWhenReady, TrayDestination } from "@/lib/trayNavigation";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { useTheme } from "@/lib/theme";
import { useAuth } from "@/store/auth";
import { useAppLock } from "@/store/appLock";
import { LinkDeviceDialog } from "../LinkDeviceDialog";
import { DiagnosticsDialog } from "../chatViews";
import { settingsIntent } from "../settings/loadSettingsPage";
import { SettingsDialog } from "../SettingsDialog";
import { UpdateIndicator } from "../UpdateIndicator";
import { AboutDialog } from "../AboutDialog";
import { HelpDialog } from "@/features/help/HelpDialog";
import { resolveHelpTarget } from "@/features/help/targets";
import type { SettingsCategory } from "../settings/model";

/** Secondary actions share one labeled utility menu beside connection status. */
export function SidebarUtilities({ host }: { host?: HTMLElement | null } = {}) {
  const { t } = useTranslation();
  const menuTrigger = useRef<HTMLButtonElement>(null);
  const previousFocus = useRef<HTMLElement | null>(null);
  const dialogActive = useRef(false);
  const fromMenu = useRef(false);
  const returnToMenu = (event: Event) => {
    if (dialogActive.current) {
      event.preventDefault();
      return;
    }
    if (!fromMenu.current) return;
    fromMenu.current = false;
    const previous = previousFocus.current;
    previousFocus.current = null;
    for (const trigger of [
      previous,
      menuTrigger.current,
      document.querySelector<HTMLElement>('[data-active-workspace="true"]'),
      document.querySelector<HTMLElement>('[data-testid="sidebar-overflow"]'),
      document.querySelector<HTMLElement>('[data-testid="chat-shell"]'),
    ]) {
      if (
        !trigger?.isConnected ||
        !trigger.getClientRects().length ||
        trigger.matches(":disabled,[aria-disabled=true]") ||
        trigger.closest("[inert],[hidden],[role=dialog]")
      )
        continue;
      trigger.focus({ preventScroll: true });
      if (document.activeElement === trigger) {
        event.preventDefault();
        break;
      }
    }
  };
  const [open, setOpen] = useState(false);
  const [connectionOpen, setConnectionOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [settingsTarget, setSettingsTarget] = useState<{
    category: SettingsCategory;
    controlId?: string;
  }>();
  useLayoutEffect(() => {
    dialogActive.current =
      settingsOpen || connectionOpen || aboutOpen || helpOpen;
  }, [settingsOpen, connectionOpen, aboutOpen, helpOpen]);
  const destination = useContext(TrayDestination);
  useEffect(() => {
    if (!destination) return;
    const payload = destination.target;
    const focused = document.activeElement;
    if (
      focused instanceof HTMLElement &&
      focused !== document.body &&
      !focused.closest("[role=dialog]")
    )
      previousFocus.current = focused;
    fromMenu.current = true;
    setOpen(false);
    setConnectionOpen(payload === "diagnostics");
    setSettingsOpen(payload === "settings");
    setAboutOpen(payload === "about");
    setHelpOpen(payload === "help");
    setSettingsTarget(undefined);
  }, [destination]);
  useEffect(() => {
    const openAbout = () => {
      fromMenu.current = false;
      setOpen(false);
      setAboutOpen(true);
    };
    window.addEventListener("mesh-talk:open-about", openAbout);
    return () => window.removeEventListener("mesh-talk:open-about", openAbout);
  }, []);
  useEffect(() => {
    if (!destination) return;
    const shown = {
      settings: settingsOpen,
      diagnostics: connectionOpen,
      help: helpOpen,
      about: aboutOpen,
    };
    if (!shown[destination.target as keyof typeof shown]) return;
    // Lazy destinations may still be loading after the open request.
    const selector = `[data-testid="${destination.target}-dialog"]`;
    return acknowledgeWhenReady(destination, selector);
  }, [destination, settingsOpen, connectionOpen, helpOpen, aboutOpen]);
  const theme = useTheme((s) => s.theme);
  const toggleTheme = useTheme((s) => s.toggle);
  const logout = useAuth((s) => s.logout);
  const helpOwner = useAuth((s) => `${s.user?.id}:${s.generation}`);
  const lockApp = useAppLock((s) => s.lock);

  const menu = (
    <>
      {" "}
      <UpdateIndicator />
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            ref={menuTrigger}
            data-testid="sidebar-overflow"
            title={t("sidebar.moreActions")}
            aria-label={t("sidebar.moreActions")}
          >
            <MoreHorizontal className="h-4 w-4" />
          </Button>
        </PopoverTrigger>
        <PopoverContent
          align="start"
          side="top"
          className="w-56 max-w-[calc(100vw-1rem)] max-h-[var(--radix-popover-content-available-height)] overflow-y-auto p-1.5 [overflow-wrap:anywhere] [&_button]:whitespace-normal"
          data-testid="sidebar-overflow-menu"
        >
          <div className="grid gap-0.5">
            <LinkDeviceDialog menuItem />
            <Button
              variant="ghost"
              size="sm"
              className="w-full justify-start gap-2.5 px-2"
              {...DiagnosticsDialog.intent}
              data-testid="sidebar-nav-connection"
              onClick={() => {
                fromMenu.current = true;
                setOpen(false);
                setConnectionOpen(true);
              }}
            >
              <Radar className="h-4 w-4" />
              {t("redesign.connection")}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              className="w-full justify-start gap-2.5 px-2"
              {...settingsIntent("general")}
              data-testid="sidebar-nav-settings"
              onClick={() => {
                fromMenu.current = true;
                setOpen(false);
                setSettingsTarget(undefined);
                setSettingsOpen(true);
              }}
            >
              <Settings className="h-4 w-4" />
              {t("settings.title")}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              className="w-full justify-start gap-2.5 px-2"
              data-testid="sidebar-nav-help"
              onClick={() => {
                fromMenu.current = true;
                setOpen(false);
                setHelpOpen(true);
              }}
            >
              <BookOpen className="h-4 w-4" />
              {t("help.title")}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              className="w-full justify-start gap-2.5 px-2"
              data-testid="sidebar-action-about"
              title={t("about.title")}
              onClick={() => {
                fromMenu.current = true;
                setOpen(false);
                setAboutOpen(true);
              }}
            >
              <Info className="h-4 w-4" />
              {t("about.title")}
            </Button>
            <div className="my-1 h-px bg-border" />
            <button
              type="button"
              data-testid="sidebar-lock"
              onClick={() => {
                setOpen(false);
                void lockApp();
              }}
              className="menu-action flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-accent"
            >
              <LockKeyhole className="h-4 w-4" />
              <span>{t("settings.lockNow")}</span>
            </button>
            <button
              type="button"
              data-testid="sidebar-theme-toggle"
              onClick={() => toggleTheme()}
              className="menu-action flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-accent"
            >
              {theme === "light" ? (
                <Moon className="h-4 w-4 text-muted-foreground" />
              ) : (
                <Sun className="h-4 w-4 text-muted-foreground" />
              )}
              <span>
                {theme === "light"
                  ? t("sidebar.darkMode")
                  : t("sidebar.lightMode")}
              </span>
            </button>
            <Button
              variant="ghost"
              size="sm"
              data-testid="sidebar-switch-account"
              className="w-full justify-start gap-2.5 px-2"
              onClick={() => {
                setOpen(false);
                void logout("switch");
              }}
            >
              <UsersRound className="h-4 w-4" />
              {t("sidebar.switchAccount")}
            </Button>
            <button
              type="button"
              data-testid="sidebar-sign-out"
              onClick={() => logout()}
              className="flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-sm text-destructive transition-colors hover:bg-destructive/10"
            >
              <LogOut className="h-4 w-4" />
              <span>{t("sidebar.signOut")}</span>
            </button>
          </div>
        </PopoverContent>
      </Popover>
    </>
  );
  return (
    <>
      {host === undefined ? menu : host ? createPortal(menu, host) : null}
      {connectionOpen && (
        <DiagnosticsDialog
          open
          cancelLoad={() => setConnectionOpen(false)}
          onCloseAutoFocus={returnToMenu}
          onOpenChange={setConnectionOpen}
        />
      )}
      <SettingsDialog
        open={settingsOpen}
        onOpenChange={setSettingsOpen}
        initialTarget={settingsTarget}
        onCloseAutoFocus={returnToMenu}
      />
      <HelpDialog
        key={helpOwner}
        onCloseAutoFocus={returnToMenu}
        open={helpOpen}
        onOpenChange={setHelpOpen}
        onNavigate={(id) => {
          const target = resolveHelpTarget(id);
          if (!target) return;
          setHelpOpen(false);
          if (target.kind === "settings") {
            setSettingsTarget(target);
            setSettingsOpen(true);
          } else setConnectionOpen(true);
        }}
      />
      <AboutDialog
        onCloseAutoFocus={returnToMenu}
        open={aboutOpen}
        onOpenChange={setAboutOpen}
        hideTrigger
      />
    </>
  );
}
