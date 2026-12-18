import { useSettings } from "@/store/settings";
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
function Feed({ back }: { back: () => void }) {
  const [text, setText] = useState("");
  const [images, setImages] = useState<string[]>([]);
  return (
    <Moments {...{ text, images, setText, setImages }} cancelLoad={back} />
  );
}
const tools = ["forum", "moments", "drive", "favorites"] as const;
export type Destination = "chat" | (typeof tools)[number];
function ChatBadge() {
  const count = useChat((s) =>
    Object.values(s.unread).reduce((a, b) => a + b, 0),
  );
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
  wide: boolean;
  toggle: () => void;
  forum: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const [visited, visit] = useState<Destination[]>([]);
  if (active !== "chat" && !visited.includes(active))
    visit([...visited, active]);
  const back = () => {
    go("chat");
    const target = rail.current?.querySelector<HTMLElement>(
      `[data-tool="${active}"]`,
    );
    if (target) restorePageFocus(target);
  };
  const rail = useRef<HTMLElement>(null);
  const features = useSettings((s) => s.local.features);
  const enabled = (k: Destination) =>
    k === "favorites" || (k !== "chat" && features[k]);
  const workspaceFocused = useRef(false);
  const lastFocus = useRef(new Map<Destination, HTMLElement>());
  const [width, setWidth] = useState(48);
  const drag = useRef<number | null>(null);
  const titles = {
    chat: t("workspace.chat"),
    forum: t("earlyAccess.forumAlias"),
    drive: t("meshDrive.title"),
    moments: t("moments.title"),
    favorites: t("messageFavorites.title"),
  };
  useLayoutEffect(() => {
    if (!wide && active !== "chat" && document.activeElement === document.body)
      rail.current?.parentElement
        ?.querySelector<HTMLElement>('[data-active-workspace="true"]')
        ?.focus({ preventScroll: true });
  }, [wide, active]);
  const escapeAfterRemoval = useEffectEvent((event: KeyboardEvent) => {
    // Removing a focused row (for example the last favorite) leaves focus on body.
    if (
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
      previous.getClientRects().length
    )
      previous.focus({ preventScroll: true });
    if (!region?.contains(document.activeElement))
      (
        region?.querySelector<HTMLElement>("[data-forum-surface]") ?? region
      )?.focus({ preventScroll: true });
    document.addEventListener("keydown", escapeAfterRemoval);
    return () => document.removeEventListener("keydown", escapeAfterRemoval);
  }, [active]);
  return (
    <>
      {owner && ready && (
        <nav
          aria-label={t("workspace.sections")}
          ref={rail}
          onKeyDown={(e) => {
            if (
              e.key === "Escape" &&
              !e.nativeEvent.isComposing &&
              e.nativeEvent.keyCode !== 229 &&
              !e.defaultPrevented &&
              active !== "chat"
            )
              back();
          }}
          data-testid="sidebar-shortcuts"
          className="flex w-18 shrink-0 flex-col items-stretch gap-1 border-e bg-[hsl(var(--shell-rail))] px-1 pt-9 pb-3 overflow-y-auto [&_button]:w-full [&_button[aria-current=page]]:bg-accent [&_button[aria-current=page]]:text-primary"
        >
          <Button
            className="sidebar-shortcut"
            variant="ghost"
            data-tool="chat"
            aria-label={titles.chat}
            title={titles.chat}
            aria-current={active === "chat" ? "page" : undefined}
            onClick={() => go("chat")}
          >
            <MessagesSquare />
            <ChatBadge />
            <span className="max-w-full truncate">{t("workspace.chat")}</span>
          </Button>
          {tools.filter(enabled).map((k) =>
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
                icon={
                  k === "forum" ? Radar : k === "drive" ? HardDrive : Images
                }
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
            ),
          )}
          {wide && active !== "chat" && (
            <Button
              className="mt-auto"
              variant="ghost"
              title={t(split ? "workspace.single" : "workspace.split")}
              aria-label={t("workspace.split")}
              aria-pressed={split}
              onClick={toggle}
            >
              {split ? <PanelRightClose /> : <PanelRightOpen />}
            </Button>
          )}
        </nav>
      )}
      <Activity mode={active === "chat" || split ? "visible" : "hidden"}>
        <div
          data-chat-pane=""
          onFocusCapture={() => {
            workspaceFocused.current = false;
          }}
          className={
            "flex min-w-0 flex-1 overflow-hidden " +
            (split ? "max-[1250px]:[&_.sidebar-container]:hidden" : "")
          }
        >
          {children}
        </div>
      </Activity>
      {split && (
        <div
          role="separator"
          aria-label={t("workspace.resize")}
          aria-orientation="vertical"
          aria-valuemin={38}
          aria-valuemax={62}
          aria-valuenow={width}
          tabIndex={0}
          className="w-1.5 shrink-0 cursor-col-resize touch-none bg-border hover:bg-primary focus-visible:bg-primary"
          onPointerDown={(e) => {
            drag.current = e.pointerId;
            e.currentTarget.setPointerCapture(e.pointerId);
          }}
          onLostPointerCapture={() => (drag.current = null)}
          onPointerMove={(e) => {
            if (drag.current !== e.pointerId) return;
            const r = e.currentTarget.parentElement!.getBoundingClientRect();
            setWidth(
              Math.max(
                38,
                Math.min(
                  62,
                  Math.round(
                    (100 *
                      (r.right - e.clientX - e.currentTarget.offsetWidth / 2)) /
                      r.width,
                  ),
                ),
              ),
            );
          }}
          onKeyDown={(e) => {
            if (
              e.key === "Escape" &&
              !e.nativeEvent.isComposing &&
              e.nativeEvent.keyCode !== 229
            ) {
              e.preventDefault();
              back();
              return;
            }
            if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
              e.preventDefault();
              setWidth((w) =>
                Math.max(
                  38,
                  Math.min(62, w + (e.key === "ArrowLeft" ? 2 : -2)),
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
              style={split ? { width: width + "%" } : undefined}
              onKeyDown={(e) => {
                if (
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
                      <Feed back={back} />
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
