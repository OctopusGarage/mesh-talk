import {
  visibleInPane,
  workspaceTools as tools,
  type WorkspaceTool,
} from "@/lib/chatLayout";
import { useConversationPane } from "./useConversationPane";
import { useSettings } from "@/store/settings";
import { WorkspaceNavigation } from "./WorkspaceNavigation";
import { ControlHint } from "@/components/ui/control-hint";
import {
  Activity,
  useState,
  useRef,
  useLayoutEffect,
  useEffectEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import {
  Maximize2,
  Minimize2,
  PanelLeftOpen,
  PanelLeftClose,
  HardDrive,
  Images,
  MessagesSquare,
  PanelRightOpen,
  PanelRightClose,
  Radar,
  Star,
} from "lucide-react";
import { useChat } from "@/store/chat";
import { useContactPolicy } from "@/store/contactPolicy";
import { restorePageFocus } from "@/components/ui/focus-restoration";
import { Dialog } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { FeatureTrigger } from "./FeatureStage";
import { WorkspaceProvider } from "./WorkspacePanel";
import { DrivePlacement } from "./drive/drivePlacement";
import { deferredView } from "./deferredView";

const Drive = deferredView(
  async () => (await import("./drive/DriveContents")).default,
  undefined,
  "page",
);
const Moments = deferredView(
  async () => (await import("./nearby/MomentsContents")).default,
  undefined,
  "page",
);
const Favorites = deferredView(
  async () => (await import("./favorites/FavoritesContents")).default,
  undefined,
  "page",
);
function Files({ owner, back }: { owner: string; back: () => void }) {
  const [uploading, setUploading] = useState<string>();
  const [placement] = useState(() => new DrivePlacement(setUploading));
  const accounts = useChat((s) => s.accounts);
  const channels = useChat((s) => s.channels);
  const hidden = useContactPolicy((s) => (s.loaded ? s.contacts : null));
  return (
    <Drive
      owner={owner}
      channels={channels}
      accounts={hidden ? accounts.filter((a) => !hidden[a.account_id]) : []}
      uploading={uploading}
      placement={placement}
      cancelLoad={back}
    />
  );
}
export type Destination = "chat" | (typeof tools)[number];
function ChatBadge({ count }: { count: number }) {
  return count > 0 ? (
    <span className="absolute right-0 top-0 rounded-full bg-primary px-1 text-[10px] text-primary-foreground">
      {count > 99 ? "99+" : count}
    </span>
  ) : null;
}
export function DesktopWorkspaces({
  ready = true,
  owner,
  active,
  go,
  split,
  focused = false,
  toggleFocus,
  wide,
  toggle,
  forum,
  children,
}: {
  ready?: boolean;
  owner?: string;
  active: Destination;
  go: (target: Destination) => void;
  split: boolean;
  focused?: boolean;
  toggleFocus?: () => void;
  wide: boolean;
  toggle: () => void;
  forum: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const [momentDraft, setMomentDraft] = useState({
    text: "",
    images: [] as string[],
  });
  const unread = useChat((s) =>
    Object.values(s.unread).reduce((a, b) => a + b, 0),
  );
  const unreadSummary = unread
    ? t("conversation.unreadSummary", { count: unread })
    : undefined;
  const [visited, visit] = useState<Destination[]>([]);
  if (active !== "chat" && !visited.includes(active))
    visit([...visited, active]);
  const back = () => {
    go("chat");
    const target = rail.current?.querySelector<HTMLElement>(
      `[data-tool="${active}"]`,
    );
    const destination =
      target ??
      rail.current?.querySelector<HTMLElement>("[data-navigation-trigger]");
    if (destination) restorePageFocus(destination);
  };
  const rail = useRef<HTMLElement>(null);
  const features = useSettings((s) => s.local.features);
  const enabled = (k: Destination) =>
    k === "favorites" || (k !== "chat" && features[k]);
  const workspaceFocused = useRef(false);
  const lastFocus = useRef(new Map<Destination, HTMLElement>());
  const order = useSettings((s) => s.workspaceOrder);
  const chatVisible = active === "chat" || split;
  const list = useConversationPane(
    !!owner && ready && chatVisible,
    split,
    focused,
  );
  const { min, max } = list.bounds;
  const [preferredWidth, setWidth] = useState(48);
  const width = Math.max(min, Math.min(max, preferredWidth));
  const closed = list.layout === "closed";
  const listLabel = t(closed ? "workspace.showList" : "workspace.hideList");
  const focusLabel = t(focused ? "workspace.exitFocus" : "workspace.focus");

  const drag = useRef<number | null>(null);
  const titles = {
    chat: t("workspace.chat"),
    forum: t("earlyAccess.forumAlias"),
    drive: t("meshDrive.title"),
    moments: t("moments.title"),
    favorites: t("messageFavorites.title"),
  };
  useLayoutEffect(() => {
    if (!split && active !== "chat" && document.activeElement === document.body)
      rail.current?.parentElement
        ?.querySelector<HTMLElement>('[data-active-workspace="true"]')
        ?.focus({ preventScroll: true });
  }, [split, active]);
  const escapeAfterRemoval = useEffectEvent((event: KeyboardEvent) => {
    // Removing a focused row (for example the last favorite) leaves focus on body.
    if (
      list.layout !== "overlay" &&
      event.target === document.body &&
      event.key === "Escape" &&
      !event.isComposing &&
      event.keyCode !== 229 &&
      !event.defaultPrevented &&
      (!split || workspaceFocused.current) &&
      !document.querySelector('[aria-modal="true"]')
    )
      back();
  });
  useLayoutEffect(() => {
    if (active === "chat") {
      if (workspaceFocused.current && document.activeElement === document.body)
        rail.current?.querySelector<HTMLElement>('[data-tool="chat"]')?.focus();
      return;
    }
    const region = rail.current?.parentElement?.querySelector<HTMLElement>(
      '[data-active-workspace="true"]',
    );
    const previous = lastFocus.current.get(active);
    if (
      previous &&
      region?.contains(previous) &&
      !previous.matches(":disabled,[data-skip-restore]") &&
      !previous.closest("[inert],[hidden]") &&
      getComputedStyle(previous).visibility === "visible" &&
      previous.getClientRects().length &&
      visibleInPane(previous, region)
    )
      previous.focus({ preventScroll: true });
    if (!region?.contains(document.activeElement))
      (
        region?.querySelector<HTMLElement>("[data-forum-surface]") ?? region
      )?.focus({ preventScroll: true });
    document.addEventListener("keydown", escapeAfterRemoval);
    return () => document.removeEventListener("keydown", escapeAfterRemoval);
  }, [active]);
  const shortcut = (k: WorkspaceTool) =>
    k === "favorites" ? (
      <ControlHint key={k} content={titles[k]} side="right">
        <Button
          data-tool={k}
          data-testid="open-message-favorites"
          aria-label={titles[k]}

          variant="ghost"
          aria-current={active === k ? "page" : undefined}
          className="sidebar-shortcut"
          onClick={() => go(k)}
          {...Favorites.intent}
        >
          <Star />
          <span className="max-w-full truncate">{titles[k]}</span>
        </Button>
      </ControlHint>
    ) : (
      <FeatureTrigger
        key={k}
        feature={k}
        icon={k === "forum" ? Radar : k === "drive" ? HardDrive : Images}
        data-tool={k}
        data-forum-shortcut={k === "forum" ? "" : undefined}
        aria-current={active === k ? "page" : undefined}
        onClick={() => go(k)}
        {...(k === "drive"
          ? Drive.intent
          : k === "moments"
            ? Moments.intent
            : {})}
      />
    );
  const extra = tools.filter((k) => enabled(k) && !order.includes(k));
  return (
    <>
      {owner && ready && (
        <WorkspaceNavigation
          focused={focused}
          toggleFocus={toggleFocus}
          extra={extra.length ? extra.map(shortcut) : null}
          rail={rail}
          split={split}
          active={active}
          back={back}
          unreadSummary={unreadSummary}
          badge={<ChatBadge count={unread} />}
        >
          <ControlHint content={titles.chat} side="right">
            <Button
              className="sidebar-shortcut"
              variant="ghost"
              data-tool="chat"
              aria-description={unreadSummary}
              aria-label={titles.chat}
              aria-current={active === "chat" ? "page" : undefined}
              onClick={() => go("chat")}
            >
              <MessagesSquare />
              <ChatBadge count={unread} />
              <span className="max-w-full truncate">{t("workspace.chat")}</span>
            </Button>
          </ControlHint>
          {order.filter(enabled).map(shortcut)}
          {wide && !focused && active !== "chat" && (
            <Button
              className="workspace-split-toggle mt-auto"
              variant="ghost"
              title={t(split ? "workspace.single" : "workspace.split")}
              aria-label={t(split ? "workspace.single" : "workspace.split")}
              aria-pressed={split}
              onClick={toggle}
            >
              {split ? <PanelRightClose /> : <PanelRightOpen />}
              <span>{t(split ? "workspace.single" : "workspace.split")}</span>
            </Button>
          )}
        </WorkspaceNavigation>
      )}
      {owner && ready && (
        <div className="workspace-layout-controls">
          {chatVisible && !focused && (
            <Button
              ref={list.trigger}
              variant="ghost"
              aria-label={listLabel}
              title={listLabel + " (⌘/Ctrl+B)"}
              aria-expanded={!closed}
              aria-keyshortcuts="Control+B Meta+B"
              aria-disabled={list.saving}
              onClick={list.toggle}
            >
              {closed ? <PanelLeftOpen /> : <PanelLeftClose />}
            </Button>
          )}
          {toggleFocus && (
            <Button
              variant="ghost"
              aria-label={focusLabel}
              aria-keyshortcuts={
                focused ? "Control+Shift+B Meta+Shift+B" : undefined
              }
              title={focused ? focusLabel + " (Ctrl/⌘+Shift+B)" : focusLabel}
              aria-pressed={focused}
              onClick={toggleFocus}
            >
              {focused ? <Minimize2 /> : <Maximize2 />}
            </Button>
          )}
        </div>
      )}
      <Activity mode={chatVisible ? "visible" : "hidden"}>
        <div
          ref={list.pane}
          data-list={list.layout}
          data-chat-pane=""
          style={split ? { flex: `${100 - width} 1 0%` } : undefined}
          onFocusCapture={() => {
            workspaceFocused.current = false;
          }}
          className="relative flex min-w-0 flex-1 overflow-hidden"
        >
          {children}
        </div>
      </Activity>
      {split && (
        <div
          role="separator"
          aria-label={t("workspace.resize")}
          aria-orientation="vertical"
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuenow={width}
          aria-valuetext={titles[active] + " " + width + "%"}
          tabIndex={0}
          className="w-1.5 shrink-0 cursor-col-resize touch-none bg-border hover:bg-primary focus-visible:bg-primary"
          onPointerDown={(e) => {
            drag.current = e.pointerId;
            e.currentTarget.setPointerCapture(e.pointerId);
          }}
          onLostPointerCapture={() => (drag.current = null)}
          onPointerMove={(e) => {
            if (drag.current !== e.pointerId) return;
            const shell = e.currentTarget.parentElement!;
            const r = shell.getBoundingClientRect();
            const available =
              r.width -
              (rail.current?.offsetWidth ?? 0) -
              e.currentTarget.offsetWidth;
            if (available <= 0) return;
            setWidth(
              Math.max(
                min,
                Math.min(
                  max,
                  Math.round(
                    (100 *
                      (r.right - e.clientX - e.currentTarget.offsetWidth / 2)) /
                      available,
                  ),
                ),
              ),
            );
          }}
          onKeyDown={(e) => {
            if (
              e.key === "Escape" &&
              list.layout !== "overlay" &&
              !e.defaultPrevented &&
              !e.nativeEvent.isComposing &&
              e.nativeEvent.keyCode !== 229
            ) {
              e.preventDefault();
              back();
              return;
            }
            if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
              e.preventDefault();
              setWidth(
                Math.max(
                  min,
                  Math.min(max, width + (e.key === "ArrowLeft" ? 2 : -2)),
                ),
              );
            }
          }}
        />
      )}
      {owner &&
        visited.filter(enabled).map((k) => (
          <Activity key={k} mode={active === k ? "visible" : "hidden"}>
            <div
              role="region"
              aria-label={titles[k]}
              data-active-workspace={active === k}
              onFocusCapture={(event) => {
                workspaceFocused.current = true;
                if (
                  event.currentTarget !== event.target &&
                  event.currentTarget.contains(event.target)
                )
                  lastFocus.current.set(k, event.target);
              }}
              data-workspace={k}
              data-tauri-drag-region
              data-titlebar-inset="workspace"
              tabIndex={-1}
              className={
                "@container flex min-h-0 min-w-0 overflow-hidden outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring " +
                (split ? "shrink-0" : "flex-1")
              }
              style={split ? { flex: `${width} 1 0%` } : undefined}
              onKeyDown={(e) => {
                if (
                  list.layout !== "overlay" &&
                  (k !== "forum" || e.target === e.currentTarget) &&
                  e.key === "Escape" &&
                  !e.nativeEvent.isComposing &&
                  e.nativeEvent.keyCode !== 229 &&
                  (!e.defaultPrevented || e.target === e.currentTarget) &&
                  e.currentTarget.contains(e.target as Node)
                )
                  back();
              }}
            >
              {k === "forum" ? (
                forum
              ) : (
                <WorkspaceProvider value={true}>
                  <Dialog
                    open
                    modal={false}
                    onOpenChange={(v) => {
                      if (!v) back();
                    }}
                  >
                    {k === "drive" ? (
                      <Files owner={owner!} back={back} />
                    ) : k === "moments" ? (
                      <Moments
                        {...momentDraft}
                        setText={(text) =>
                          setMomentDraft((current) => ({ ...current, text }))
                        }
                        setImages={(images) =>
                          setMomentDraft((current) => ({ ...current, images }))
                        }
                        onPublished={() =>
                          setMomentDraft((current) =>
                            current === momentDraft
                              ? { text: "", images: [] }
                              : current,
                          )
                        }
                        cancelLoad={back}
                      />
                    ) : (
                      <Favorites onClose={back} cancelLoad={back} />
                    )}
                  </Dialog>
                </WorkspaceProvider>
              )}
            </div>
          </Activity>
        ))}
    </>
  );
}
