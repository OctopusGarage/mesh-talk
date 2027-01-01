import { useNavigationMarker } from "@/lib/motion";
import { useCallback, useLayoutEffect, useRef, useState } from "react";
import {
  Settings,
  SlidersHorizontal,
  Palette,
  Bell,
  KeyRound,
  Keyboard,
  ShieldCheck,
  FolderDown,
  History,
  Radar,
  Mail,
  Network,
  Plug,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import {
  SETTINGS_GROUPS,
  settingsCategoryForControl,
  type SettingsCategory,
} from "./settings/model";
import { useSettingsController } from "./settings/useSettingsController";
import { SettingsError } from "./settings/primitives";
import { settingsIntent } from "./settings/loadSettingsPage";
import type { AppSettings } from "@/lib/types";
import { SettingsPage } from "./settings/SettingsPage";
import { SettingsSearch } from "./settings/SettingsSearch";

const icons = {
  general: SlidersHorizontal,
  appearance: Palette,
  permissions: KeyRound,
  notifications: Bell,
  shortcuts: Keyboard,
  privacy: ShieldCheck,
  files: FolderDown,
  history: History,
  connection: Radar,
  delivery: Mail,
  assistance: Network,
  integrations: Plug,
};

// Focus can explore the list and warm a category without mounting its editors.
function moveCategoryFocus(event: React.KeyboardEvent<HTMLElement>) {
  if (
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey ||
    event.nativeEvent.isComposing ||
    event.nativeEvent.keyCode === 229
  )
    return;
  if (!(event.target instanceof HTMLButtonElement)) return;
  const nav = event.currentTarget;
  const items = Array.from(
    nav.querySelectorAll<HTMLButtonElement>("button[aria-controls]"),
  );
  const index = items.indexOf(event.target);
  if (index < 0) return;
  const horizontal = getComputedStyle(nav).flexDirection === "row";
  let next = index;
  switch (event.key) {
    case "Home":
      next = 0;
      break;
    case "End":
      next = items.length - 1;
      break;
    case horizontal ? "ArrowRight" : "ArrowDown":
      next++;
      break;
    case horizontal ? "ArrowLeft" : "ArrowUp":
      next--;
      break;
    default:
      return;
  }
  event.preventDefault();
  items[next]?.focus();
}

/** Composition only: category navigation never derives selection from scroll position. */
export function SettingsDialog({
  open: controlledOpen,
  onOpenChange,
  onCloseAutoFocus,
  initialTarget,
}: {
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onCloseAutoFocus?: (event: Event) => void;
  initialTarget?: { category: SettingsCategory; controlId?: string };
} = {}) {
  const { t } = useTranslation();
  const [savingLimit, setSavingLimit] = useState(false);
  const [limitDraft, setLimitDraft] = useState<string>();
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [internalOpen, setInternalOpen] = useState(false);
  const open = controlledOpen ?? internalOpen;
  const setOpen = onOpenChange ?? setInternalOpen;
  const [category, setCategory] = useState<SettingsCategory>("general");
  const [presetDraft, setPresetDraft] = useState<
    AppSettings["privacy_level"] | null
  >(null);
  const panel = useRef<HTMLDivElement>(null);
  const navigation = useRef<HTMLElement>(null);
  useNavigationMarker(navigation, open ? category : null);
  const focusTarget = useRef<string | null>(null);
  const controller = useSettingsController(open);
  const initialCategory =
    settingsCategoryForControl(initialTarget?.controlId) ??
    initialTarget?.category ??
    "general";
  const initialControlId = initialTarget?.controlId;
  useLayoutEffect(() => {
    if (!open) return;
    if (panel.current) panel.current.scrollTop = 0;
    focusTarget.current = initialControlId ? `#${initialControlId}` : null;
    setCategory(initialCategory);
  }, [open, controller.identity, initialCategory, initialControlId]);
  useLayoutEffect(() => {
    setConfirmDiscard(false);
    setPresetDraft(null);
    setLimitDraft(undefined);
    setSavingLimit(false);
  }, [open, controller.identity]);
  const generalOrigin = useRef("#setting-early-access");
  const recoverLayout = useRef<SettingsCategory | undefined>(undefined);
  useLayoutEffect(() => {
    if (
      !open ||
      (category !== "appearance" &&
        category !== "general" &&
        category !== "files") ||
      (recoverLayout.current && recoverLayout.current !== category)
    ) {
      recoverLayout.current = undefined;
      return;
    }
    if (
      controller.loadError?.kind === "refresh" ||
      (recoverLayout.current && controller.loadError)
    ) {
      const retry = panel.current?.querySelector<HTMLButtonElement>(
        '[data-testid="settings-error"] button',
      );
      if (
        document.activeElement === document.body ||
        document.activeElement === panel.current
      )
        retry?.focus();
    } else if (recoverLayout.current && controller.settings) {
      recoverLayout.current = undefined;
      if (
        document.activeElement === document.body ||
        document.activeElement === panel.current
      )
        focusTarget.current =
          category === "general"
            ? generalOrigin.current
            : category === "files"
              ? "button#setting-download-folder"
              : "#setting-chat-layout";
    }
  }, [category, open, controller.loadError, controller.settings]);
  const pendingFocus = useRef<MutationObserver | null>(null);
  useLayoutEffect(
    () => () => {
      pendingFocus.current?.disconnect();
      pendingFocus.current = null;
    },
    [open, category, controller.identity],
  );
  const focusRequestedControl = useCallback(() => {
    if (!focusTarget.current) return;
    if (
      [
        "#setting-ringtone",
        "#setting-media-device-check",
        "#setting-voice-relay",
      ].includes(focusTarget.current)
    ) {
      if (!controller.settings) return;
      if (!controller.settings.calls_enabled) {
        focusTarget.current = "#setting-calls";
        if (category !== "notifications") {
          setCategory("notifications");
          return;
        }
      }
    }
    const editor =
      panel.current?.querySelector<HTMLElement>(focusTarget.current) ??
      (focusTarget.current === generalOrigin.current
        ? panel.current?.querySelector<HTMLElement>("#setting-early-access")
        : null);
    if (!editor) return;
    const details = editor.closest("details");
    if (details) details.open = true;
    editor.scrollIntoView({ block: "nearest" });
    pendingFocus.current?.disconnect();
    if (editor.matches(":disabled")) {
      const fallback = panel.current;
      fallback?.focus({ preventScroll: true });
      if (
        (editor.id === "setting-attachment-receive" ||
          editor.id === "setting-attachment-limit") &&
        editor.getAttribute("aria-busy") === "true"
      ) {
        const observer = new MutationObserver(() => {
          if (editor.getAttribute("aria-busy") === "true") return;
          observer.disconnect();
          if (
            editor.isConnected &&
            document.activeElement === fallback &&
            !editor.matches(":disabled")
          )
            editor.focus({ preventScroll: true });
        });
        observer.observe(editor, {
          attributes: true,
          attributeFilter: ["aria-busy", "disabled"],
        });
        pendingFocus.current = observer;
      }
    } else editor.focus({ preventScroll: true });
    focusTarget.current = null;
  }, [category, controller.settings]);
  useLayoutEffect(() => {
    if (open) focusRequestedControl();
  }, [
    open,
    category,
    controller.settings,
    controller.identity,
    focusRequestedControl,
  ]);
  useLayoutEffect(() => {
    if (!open) return;
    const nav = navigation.current;
    if (!nav) return;
    const revealCategory = () => {
      const active = nav.querySelector<HTMLElement>('[aria-current="page"]');
      if (!active) return;
      const bounds = nav.getBoundingClientRect();
      const item = active.getBoundingClientRect();
      if (nav.scrollWidth > nav.clientWidth) {
        if (item.left < bounds.left) nav.scrollLeft += item.left - bounds.left;
        else if (item.right > bounds.left + nav.clientWidth)
          nav.scrollLeft += item.right - bounds.left - nav.clientWidth;
      }
      if (nav.scrollHeight > nav.clientHeight) {
        if (item.top < bounds.top) nav.scrollTop += item.top - bounds.top;
        else if (item.bottom > bounds.top + nav.clientHeight)
          nav.scrollTop += item.bottom - bounds.top - nav.clientHeight;
      }
    };
    revealCategory();
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(revealCategory);
    observer?.observe(nav);
    window.addEventListener("resize", revealCategory);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", revealCategory);
    };
  }, [open, category]);
  const navigate = (destination: SettingsCategory, controlId?: string) => {
    focusTarget.current = controlId ? "#" + controlId : null;
    if (panel.current) panel.current.scrollTop = 0;
    panel.current?.focus({ preventScroll: true });
    if (category === destination) focusRequestedControl();
    else setCategory(destination);
  };
  const savingPreset =
    !!presetDraft &&
    controller.saving &&
    controller.savingCategory === "privacy";
  useLayoutEffect(() => {
    if (
      presetDraft &&
      (presetDraft === controller.settings?.privacy_level ||
        presetDraft === controller.loadError?.savedPreset)
    )
      setPresetDraft(null);
  }, [presetDraft, controller.settings?.privacy_level, controller.loadError]);
  const showControl = (controlId: string) => {
    const destination = settingsCategoryForControl(controlId);
    if (!destination) return;
    navigate(destination, controlId);
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && (savingPreset || savingLimit)) return;
        if (!next && (presetDraft || limitDraft !== undefined)) {
          setConfirmDiscard(true);
          return;
        }
        setOpen(next);
      }}
    >
      {controlledOpen === undefined && (
        <DialogTrigger asChild>
          <Button
            variant="ghost"
            data-testid="sidebar-nav-settings"
            title={t("settings.title")}
            aria-label={t("settings.title")}
            className="h-10 w-full justify-start gap-3 px-3 text-muted-foreground hover:text-foreground"
          >
            <Settings className="h-4 w-4" />
            <span>{t("settings.title")}</span>
          </Button>
        </DialogTrigger>
      )}
      <DialogContent
        closeDisabled={savingPreset}
        onEscapeKeyDown={(event) => {
          if (
            event.isComposing ||
            event.keyCode === 229 ||
            (document.activeElement instanceof HTMLSelectElement &&
              CSS.supports("selector(:open)") &&
              document.activeElement.matches(":open"))
          ) {
            event.preventDefault();
            return;
          }
          if (
            event.target instanceof Element &&
            event.target.closest(
              '[data-shortcut-recording], [data-confirming-removal], [role="combobox"][aria-expanded="true"]',
            )
          )
            event.preventDefault();
        }}
        onOpenAutoFocus={(event) => {
          // A cached page can mount in the portal after the parent's layout
          // effect, without a category change or another lazy-load callback.
          if (initialCategory === "files" && initialControlId) {
            focusRequestedControl();
            if (panel.current?.contains(document.activeElement)) {
              event.preventDefault();
              return;
            }
          }
          const active = navigation.current?.querySelector<HTMLButtonElement>(
            '[aria-current="page"]',
          );
          if (active) {
            event.preventDefault();
            active.focus({ preventScroll: true });
          }
        }}
        onCloseAutoFocus={onCloseAutoFocus}
        className="grid h-[min(44rem,calc(100vh-2rem))] supports-[height:100dvh]:h-[min(44rem,calc(100dvh-2rem))] max-w-[min(56rem,calc(100vw-2rem))] grid-rows-[auto_minmax(0,1fr)_auto] gap-4 overflow-clip"
        data-testid="settings-dialog"
      >
        <DialogHeader className="relative flex-row items-center justify-between gap-2">
          <DialogTitle>{t("settings.title")}</DialogTitle>
          <DialogDescription className="sr-only">
            {t("settings.description")}
          </DialogDescription>
          <SettingsSearch key={controller.identity} onSelect={navigate} />
        </DialogHeader>
        <div className="flex min-h-0 min-w-0 gap-5 max-[700px]:flex-col max-[700px]:gap-3">
          <nav
            ref={navigation}
            onKeyDown={moveCategoryFocus}
            aria-label={t("redesign.settingsNav")}
            className="flex w-56 shrink-0 flex-col gap-1 overflow-y-auto overscroll-none border-r pr-3 max-[700px]:w-auto max-[700px]:flex-row max-[700px]:overflow-x-auto max-[700px]:border-b max-[700px]:border-r-0 max-[700px]:pb-2 max-[700px]:pr-0"
          >
            {SETTINGS_GROUPS.map((group) => (
              <div
                key={group.id}
                role="group"
                aria-labelledby={`settings-group-${group.id}`}
                className="mb-3 flex shrink-0 flex-col gap-1 last:mb-0 max-[700px]:mb-0 max-[700px]:flex-row max-[700px]:items-center max-[700px]:border-r max-[700px]:pr-3 max-[700px]:last:border-r-0 max-[700px]:last:pr-0"
              >
                <p
                  id={`settings-group-${group.id}`}
                  className="mb-1 px-2.5 text-xs font-medium text-muted-foreground max-[700px]:sr-only"
                >
                  {t(`settings.groups.${group.id}`)}
                </p>
                {group.categories.map((id) => {
                  const Icon = icons[id];
                  return (
                    <button
                      key={id}
                      type="button"
                      id={`settings-nav-${id}`}
                      {...(category === id ? {} : settingsIntent(id))}
                      data-testid={`settings-nav-${id}`}
                      aria-current={category === id ? "page" : undefined}
                      aria-controls="settings-category-panel"
                      onClick={() => {
                        focusTarget.current = null;
                        setCategory(id);
                      }}
                      className={`settings-category flex shrink-0 items-center gap-2 rounded-md px-2.5 py-2 text-left text-[13px] font-medium ${category === id ? "bg-accent text-foreground" : "text-muted-foreground hover:bg-accent hover:text-foreground"}`}
                    >
                      <Icon aria-hidden className="size-4 shrink-0" />
                      {t(`settings.categories.${id}`)}
                    </button>
                  );
                })}
              </div>
            ))}
          </nav>
          <div
            id="settings-category-panel"
            ref={panel}
            onFocusCapture={(event) => {
              if (category !== "general") return;
              const origin =
                event.target.closest<HTMLElement>('[id^="setting-"]');
              if (origin) generalOrigin.current = "#" + origin.id;
            }}
            role="region"
            aria-labelledby={`settings-nav-${category}`}
            tabIndex={0}
            className="min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-none pr-2 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <div
              key={`${controller.identity}:${category}`}
              data-testid={`settings-page-${category}`}
              className="min-w-0 space-y-3 pb-2"
            >
              <div>
                <h2 className="text-base font-semibold">
                  {t(`settings.categories.${category}`)}
                </h2>
                <p className="mt-1 text-[13px] leading-relaxed text-muted-foreground">
                  {t(
                    category === "appearance"
                      ? "settings.appearanceSyncHint"
                      : category === "general" ||
                          category === "permissions" ||
                          category === "shortcuts"
                        ? "settings.scopeComputer"
                        : "settings.scopeAccount",
                  )}
                  {category === "general" && (
                    <span className="block">
                      {t("earlyAccess.title")} · {t("settings.scopeAccount")}
                    </span>
                  )}
                </p>
              </div>
              <SettingsError
                error={controller.loadError}
                onRetry={() => {
                  recoverLayout.current =
                    (category === "appearance" ||
                      category === "general" ||
                      category === "files") &&
                    (recoverLayout.current === category ||
                      controller.loadError?.kind === "refresh")
                      ? category
                      : undefined;
                  controller.reload();
                }}
              />
              {!controller.settings && !controller.loadError && (
                <p role="status" className="text-[13px] text-muted-foreground">
                  {t("common.loading")}
                </p>
              )}
              {!controller.loadError && (
                <SettingsError
                  error={controller.errors[category] ?? null}
                  onRetry={controller.reload}
                  onDismiss={() => controller.clearError(category)}
                />
              )}
              <SettingsPage
                category={category}
                enabled={open}
                controller={controller}
                onReady={focusRequestedControl}
                limitDraft={limitDraft}
                onLimitDraft={setLimitDraft}
                onLimitSaving={setSavingLimit}
                presetDraft={presetDraft}
                onDraftChange={setPresetDraft}
                onAgentSettings={() =>
                  showControl("setting-local-agent-access")
                }
                onVisibility={() => navigate("connection", "manage-privacy")}
                onNotifications={() =>
                  showControl("setting-notification-preview")
                }
              />
            </div>
          </div>
        </div>
        <div
          role="status"
          aria-live="polite"
          tabIndex={
            category === "appearance" && !controller.layoutEdits?.[0].length
              ? undefined
              : 0
          }
          className="min-h-5 max-h-14 overflow-y-auto [overflow-wrap:anywhere] text-[13px] text-muted-foreground"
        >
          {category === "appearance" &&
            !!controller.layoutEdits?.[0].length && (
              <span className="block">
                {t("settings.chatLayout.title")} · {t("settings.saving")}
              </span>
            )}
          {savingLimit
            ? t("deviceSettings.savingLimit")
            : category === "files"
              ? limitDraft !== undefined
                ? t("deviceSettings.unsavedLimit")
                : null
              : category === "appearance" || controller.loadError
                ? null
                : controller.savingCategory === category && controller.saving
                  ? t("settings.saving")
                  : category === "privacy" && presetDraft
                    ? t("settings.presetNotApplied")
                    : controller.savedCategory === category
                      ? t("settings.saved")
                      : t("settings.saveImmediately")}
        </div>
        {confirmDiscard &&
          !savingLimit &&
          !savingPreset &&
          (presetDraft || limitDraft !== undefined) && (
            <Dialog open onOpenChange={setConfirmDiscard}>
              <DialogContent>
                <DialogHeader>
                  <DialogTitle>{t("notes.discardPrompt")}</DialogTitle>
                  <DialogDescription>
                    {presetDraft && t("settings.presetNotApplied")}{" "}
                    {limitDraft !== undefined &&
                      t("deviceSettings.unsavedLimit")}
                  </DialogDescription>
                </DialogHeader>
                <div className="flex flex-wrap justify-end gap-2">
                  <Button
                    autoFocus
                    variant="outline"
                    onClick={() => setConfirmDiscard(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    variant="destructive"
                    onClick={() => {
                      setConfirmDiscard(false);
                      setPresetDraft(null);
                      setOpen(false);
                    }}
                  >
                    {t("notes.discard")}
                  </Button>
                </div>
              </DialogContent>
            </Dialog>
          )}
      </DialogContent>
    </Dialog>
  );
}
