import { useNavigationMarker } from "@/lib/motion";
import { formatShortcut } from "@/lib/screenshotShortcuts";
import { AppSelect } from "@/components/ui/app-select";
import {
  workspaceTools,
  navigationDisplay,
  type NavigationMode,
} from "@/lib/chatLayout";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from "react";
import {
  ArrowUp,
  ArrowDown,
  ChevronsLeft,
  ChevronsRight,
  Ellipsis,
  Menu,
  PanelLeft,
  PanelLeftClose,
  Pin,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Button } from "@/components/ui/button";
import { restorePageFocus } from "@/components/ui/focus-restoration";
import { ControlHint } from "@/components/ui/control-hint";
import { Switch } from "@/components/ui/switch";
import { useSettings } from "@/store/settings";
import { SettingsRow, SELECT_CLASS } from "./settings/primitives";

const modes = ["auto", "labels", "icons", "hidden"] as const;
const fine = "(hover: hover) and (pointer: fine)";
const small = "(max-width: 1279px)";
function subscribe(change: () => void) {
  const queries = [fine, small].map((q) => window.matchMedia?.(q));
  queries.forEach((q) => q?.addEventListener?.("change", change));
  return () =>
    queries.forEach((q) => q?.removeEventListener?.("change", change));
}
function size(): "touch" | "small" | "large" {
  if (!window.matchMedia?.(fine).matches) return "touch";
  return window.matchMedia(small).matches ? "small" : "large";
}
function NavigationError({ restoreFocus }: { restoreFocus?: () => void } = {}) {
  const { t } = useTranslation();
  const error = useSettings((s) => s.navigationError);
  const pending = useSettings((s) => s.navigationSaving);
  const failed = useSettings((s) => s.preferenceState === "failed");
  const dismiss = useSettings((s) => s.dismissNavigationError);
  const delayed = useSettings((s) => s.navigationDelayed);
  const checking = useSettings((s) => s.navigationChecking);
  if (pending && delayed)
    return (
      <div
        role="status"
        className="rounded-md bg-popover p-2 text-sm shadow-sm"
      >
        {t("workspace.delayed")} {error}{" "}
        <Button
          size="sm"
          disabled={checking}
          onClick={() => void useSettings.getState().checkNavigation()}
        >
          {t("settings.reload")}
        </Button>
      </div>
    );
  if (pending)
    return (
      <span
        role="status"
        className="pointer-events-none block rounded-md bg-popover px-2 py-1 text-xs text-popover-foreground shadow-sm"
      >
        {t("workspace.navigation")} · {t("settings.saving")}
      </span>
    );
  if (failed)
    return (
      <Button onClick={() => void useSettings.getState().load()}>
        {t("workspace.navigation")} · {t("common.retry")}
      </Button>
    );
  return error ? (
    <div
      role="alert"
      className="flex items-center gap-2 rounded-md border bg-popover p-2 text-sm text-destructive shadow-elevation"
    >
      <span className="break-all">{t("settings.saveFailed", { error })}</span>
      <Button
        size="icon"
        variant="ghost"
        onClick={() => {
          dismiss();
          restoreFocus?.();
        }}
        aria-label={t("common.dismiss")}
      >
        <X />
      </Button>
    </div>
  ) : null;
}

export function NavigationPreferences({
  menu = false,
  onChoose,
}: {
  menu?: boolean;
  onChoose?: () => void;
}) {
  const { t } = useTranslation();
  const mode = useSettings((s) => s.navigationMode);
  const compact = useSettings((s) => s.compactSplitNavigation);
  const save = useSettings((s) => s.saveNavigation);
  const collapsed = useSettings((s) => s.conversationListCollapsed);
  const saving = useSettings(
    (s) => s.navigationSaving || s.preferenceState !== "loaded",
  );
  const order = useSettings((s) => s.workspaceOrder);

  const features = useSettings((s) => s.local.features);
  const titles = {
    forum: t("earlyAccess.forumAlias"),
    moments: t("moments.title"),
    drive: t("meshDrive.title"),
    favorites: t("messageFavorites.title"),
  };
  const visible = order.filter((k) => k === "favorites" || features[k]);
  const choices = modes.map((value) => (
    <option value={value} key={value}>
      {t(`workspace.${value}`)}
    </option>
  ));
  const select = (
    <AppSelect
      className={
        menu
          ? "h-10 w-full min-w-0 rounded-md bg-transparent pl-9 text-[13px] font-medium text-popover-foreground hover:bg-accent data-[state=open]:bg-accent"
          : SELECT_CLASS
      }
      id={menu ? undefined : "setting-navigation"}
      aria-label={t("workspace.navigation")}
      disabled={saving}
      value={mode}
      onChange={(e) => {
        void save({
          workspace_navigation: e.currentTarget.value as NavigationMode,
        });
        onChoose?.();
      }}
    >
      {choices}
    </AppSelect>
  );
  if (menu)
    return (
      <label className="relative mb-1 block">
        <PanelLeft
          aria-hidden
          className="pointer-events-none absolute top-3 left-3 size-4"
        />
        {select}
      </label>
    );
  return (
    <section>
      <SettingsRow
        id="setting-navigation"
        title={t("workspace.navigation")}
        icon={<PanelLeft className="size-4" />}
        desc={t("settings.scopeAccount")}
        control={select}
      />
      {mode === "auto" && (
        <label className="flex items-center justify-between gap-3 py-2 text-sm">
          {t("workspace.compactSplit")}
          <Switch
            aria-label={t("workspace.compactSplit")}
            disabled={saving}
            checked={compact}
            onCheckedChange={(on) =>
              void save({ compact_split_navigation: on })
            }
          />
        </label>
      )}
      <fieldset className="my-2 border-y py-2">
        <legend className="text-sm font-medium">
          {t("workspace.shortcuts")}
        </legend>
        <p className="mb-2 text-xs text-muted-foreground">
          {t("workspace.moreHint")}
        </p>
        {[
          ...visible,
          ...workspaceTools.filter(
            (k) => !order.includes(k) && (k === "favorites" || features[k]),
          ),
        ].map((k, i) => (
          <div key={k} className="flex min-h-10 items-center gap-2 text-sm">
            <span className="flex-1">{titles[k]}</span>
            {order.includes(k) &&
              ([-1, 1] as const).map((step) => {
                const target = visible[i + step];
                const label = t(
                  step < 0 ? "workspace.moveUp" : "workspace.moveDown",
                  { name: titles[k] },
                );
                return (
                  <Button
                    key={step}
                    variant="ghost"
                    size="icon"
                    aria-label={label}
                    title={label}
                    disabled={!target || saving}
                    onClick={() => {
                      const next = order.map((tool) =>
                        tool === target ? k : tool === k ? target : tool,
                      );
                      void save({ workspace_order: next });
                    }}
                  >
                    {step < 0 ? <ArrowUp /> : <ArrowDown />}
                  </Button>
                );
              })}
            <Switch
              aria-label={titles[k]}
              disabled={saving}
              checked={order.includes(k)}
              onCheckedChange={(on) =>
                void save({
                  workspace_order: on
                    ? [...order, k]
                    : order.filter((tool) => tool !== k),
                })
              }
            />
          </div>
        ))}
      </fieldset>
      <Button
        variant="ghost"
        size="sm"
        disabled={
          saving ||
          (mode === "auto" &&
            compact &&
            !collapsed &&
            order.join() === workspaceTools.join())
        }
        onClick={() =>
          void save({
            workspace_navigation: "auto",
            compact_split_navigation: true,
            workspace_order: [...workspaceTools],
            conversation_list_collapsed: false,
          })
        }
      >
        {t("workspace.resetNav")}
      </Button>
      <NavigationError />
    </section>
  );
}

export function WorkspaceNavigation({
  rail,
  extra,
  focused,
  toggleFocus,
  split,
  children,
  unreadSummary,
  badge,
  back,
  active,
  activeTitle,
  inOverflow,
}: {
  extra?: ReactNode;
  focused: boolean;
  toggleFocus?: () => void;
  rail: RefObject<HTMLElement | null>;
  split: boolean;
  children: ReactNode;
  unreadSummary?: string;
  badge: ReactNode;
  back: () => void;
  active: string;
  activeTitle: string;
  inOverflow: boolean;
}) {
  const { t } = useTranslation();
  const mode = useSettings((s) => s.navigationMode);
  const compact = useSettings((s) => s.compactSplitNavigation);
  const save = useSettings((s) => s.saveNavigation);
  const saving = useSettings(
    (s) => s.navigationSaving || s.preferenceState !== "loaded",
  );
  const device = useSyncExternalStore(subscribe, size, () => "large" as const);
  const display = focused
    ? "hidden"
    : navigationDisplay(mode, device, split, compact);
  const hidden = display === "hidden";
  useNavigationMarker(rail, hidden ? null : active);
  const icons = display === "icons";
  const [open, setOpen] = useState(false);
  const previous = useRef<NavigationMode>("auto");
  useLayoutEffect(() => {
    if (!saving && mode !== "hidden") previous.current = mode;
  }, [mode, saving]);
  const trigger = useRef<HTMLButtonElement>(null);
  const restore = useRef(false);
  const navigating = useRef(false);
  const close = () => setOpen(false);
  function choose(next: NavigationMode) {
    if (saving) return;
    restore.current =
      hidden !== (next === "hidden") &&
      (open || !!rail.current?.contains(document.activeElement));
    close();
    void save({ workspace_navigation: next }).then((ok) => {
      if (!ok) restore.current = false;
    });
  }
  useLayoutEffect(() => {
    if (restore.current) {
      restore.current = false;
      trigger.current?.focus({ preventScroll: true });
    }
  }, [hidden, focused]);
  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      if (
        (e.target instanceof Element &&
          e.target.closest("input,textarea,select,[contenteditable]")) ||
        e.code !== "KeyB" ||
        !e.shiftKey ||
        !(e.metaKey || e.ctrlKey) ||
        e.altKey ||
        e.isComposing ||
        e.keyCode === 229 ||
        e.repeat ||
        e.defaultPrevented ||
        document.querySelector(
          '[aria-modal="true"],[role="dialog"][data-state="open"]:not([data-navigation-menu])',
        )
      )
        return;
      e.preventDefault();
      if (focused) {
        restore.current =
          open || !!rail.current?.contains(document.activeElement);
        close();
        toggleFocus?.();
        return;
      }
      if (saving) return;
      restore.current =
        !!rail.current?.contains(document.activeElement) || open;
      setOpen(false);
      void save({
        workspace_navigation: hidden ? previous.current : "hidden",
      }).then((ok) => {
        if (!ok) restore.current = false;
      });
    }
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  }, [hidden, open, rail, save, saving, focused, toggleFocus]);
  const toggleLabel = t(
    icons ? "workspace.expandNav" : "workspace.collapseNav",
  );
  const menuLabel = t(hidden ? "workspace.showNav" : "workspace.navigation");
  return (
    <>
      <nav
        ref={rail}
        data-testid="sidebar-shortcuts"
        data-navigation={display}
        aria-label={t("workspace.sections")}
        className="workspace-navigation"
        onContextMenu={(e) => {
          e.preventDefault();
          setOpen(true);
        }}
        onKeyDown={(e) => {
          if (!rail.current?.contains(e.target as Node)) return;
          if (
            e.key === "Escape" &&
            !open &&
            !e.nativeEvent.isComposing &&
            e.nativeEvent.keyCode !== 229 &&
            !e.defaultPrevented &&
            active !== "chat" &&
            !rail.current?.parentElement?.querySelector('[data-list="overlay"]')
          )
            back();
        }}
      >
        {!hidden && children}
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger asChild>
            <Button
              ref={trigger}
              data-navigation-trigger=""
              variant="ghost"
              aria-description={
                [
                  hidden || inOverflow ? activeTitle : null,
                  hidden ? unreadSummary : null,
                  extra ? t("workspace.moreHint") : null,
                ]
                  .filter(Boolean)
                  .join(" · ") || undefined
              }
              data-current-destination={
                hidden || inOverflow ? active : undefined
              }
              aria-label={menuLabel}
              title={[
                menuLabel,
                hidden || inOverflow ? activeTitle : null,
                extra ? t("workspace.moreHint") : null,
              ]
                .filter(Boolean)
                .join(" · ")}
              className="relative shrink-0"
            >
              {hidden ? (
                <>
                  <Menu />
                  {badge}
                </>
              ) : (
                <Ellipsis />
              )}
            </Button>
          </PopoverTrigger>
          <PopoverContent
            data-navigation-menu=""
            inert={!open}
            aria-label={menuLabel}
            side={hidden ? "bottom" : "right"}
            align={hidden ? "start" : "end"}
            className="w-72 max-w-[calc(100vw-2rem)] [&_button]:h-auto [&_button]:whitespace-normal [&_button]:[overflow-wrap:anywhere] [&_.sidebar-shortcut>span:last-child]:max-w-none"
            onEscapeKeyDown={(event) => {
              if (event.isComposing || event.keyCode === 229) {
                event.preventDefault();
                return;
              }
              if (
                document.activeElement instanceof HTMLSelectElement &&
                CSS.supports("selector(:open)") &&
                document.activeElement.matches(":open")
              )
                event.preventDefault();
            }}
            onContextMenu={(e) => e.stopPropagation()}
            onOpenAutoFocus={(e) => {
              const current = (
                e.currentTarget as HTMLElement
              ).querySelector<HTMLElement>('[aria-current="page"]');
              if (current) {
                e.preventDefault();
                restorePageFocus(current);
              }
            }}
            onCloseAutoFocus={(event) => {
              if (navigating.current) {
                event.preventDefault();
                navigating.current = false;
              }
            }}
            onKeyDown={(e) => {
              if (
                e.key === "Escape" &&
                !(
                  e.target instanceof HTMLSelectElement &&
                  CSS.supports("selector(:open)") &&
                  e.target.matches(":open")
                ) &&
                !e.defaultPrevented &&
                !e.nativeEvent.isComposing &&
                e.nativeEvent.keyCode !== 229
              ) {
                e.preventDefault();
                e.stopPropagation();
                close();
              }
            }}
          >
            {(hidden || extra) && (
              <div
                className="workspace-flyout grid gap-1 border-b pb-1"
                // Let the destination handle activation before unmounting the flyout.
                onClick={(e) => {
                  const dest = (e.target as HTMLElement)
                    .closest("[data-tool]")
                    ?.getAttribute("data-tool");
                  if (
                    (e.target as HTMLElement).closest(".workspace-split-toggle")
                  )
                    close();
                  if (dest) {
                    navigating.current = dest !== "chat" && dest !== active;
                    close();
                  }
                }}
              >
                {hidden && children}
                {extra}
              </div>
            )}
            {focused ? (
              <Button
                aria-keyshortcuts="Control+Shift+B Meta+Shift+B"

                variant="ghost"
                className="w-full justify-start"
                onClick={() => {
                  close();
                  toggleFocus?.();
                }}
              >
                {t("workspace.exitFocus")}
                <kbd aria-hidden="true" className="ms-auto text-[10px]">
                  {formatShortcut("CommandOrControl+Shift+KeyB")}
                </kbd>
              </Button>
            ) : (
              <>
                <NavigationPreferences menu onChoose={close} />
                <Button
                  variant="ghost"
                  disabled={saving}
                  className="w-full justify-start"
                  aria-keyshortcuts="Control+Shift+B Meta+Shift+B"
                  onClick={() => choose(hidden ? previous.current : "hidden")}
                >
                  {hidden ? <Pin /> : <PanelLeftClose />}
                  {t(hidden ? "workspace.pinNav" : "workspace.hideNav")}
                  <kbd aria-hidden="true" className="ms-auto text-[10px]">
                    {formatShortcut("CommandOrControl+Shift+KeyB")}
                  </kbd>
                </Button>
              </>
            )}
          </PopoverContent>
        </Popover>
        {!hidden && (
          <ControlHint content={toggleLabel} side="right">
            <Button
              variant="ghost"
              aria-label={toggleLabel}
              aria-expanded={!icons}
              onMouseDown={(e) => {
                if (e.button === 0) e.preventDefault();
              }}
              aria-disabled={saving}
              className="shrink-0"
              onClick={() => choose(icons ? "labels" : "icons")}
            >
              {icons ? <ChevronsRight /> : <ChevronsLeft />}
            </Button>
          </ControlHint>
        )}
      </nav>
      <div className="workspace-feedback absolute inset-x-8 top-11 z-40 mx-auto w-fit max-w-md empty:hidden">
        <NavigationError
          restoreFocus={() => trigger.current?.focus({ preventScroll: true })}
        />
      </div>
    </>
  );
}
