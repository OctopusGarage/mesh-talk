/** Native profile settings for reading conversations on this device. */
export interface ChatLayout {
  chat_message_side: "left" | "right";
  chat_message_spacing: "comfortable" | "compact";
  chat_text_size: "standard" | "large" | "larger";
}

export const DEFAULT_CHAT_LAYOUT: ChatLayout = {
  chat_message_side: "right",
  chat_message_spacing: "comfortable",
  chat_text_size: "standard",
};

export function readChatLayout(settings: Partial<ChatLayout>): ChatLayout {
  return {
    chat_message_side:
      settings.chat_message_side ?? DEFAULT_CHAT_LAYOUT.chat_message_side,
    chat_message_spacing:
      settings.chat_message_spacing ?? DEFAULT_CHAT_LAYOUT.chat_message_spacing,
    chat_text_size:
      settings.chat_text_size ?? DEFAULT_CHAT_LAYOUT.chat_text_size,
  };
}

export const chatTextClass = {
  standard: "text-[0.9375rem]",
  large: "text-[1rem]",
  larger: "text-[1.125rem]",
} satisfies Record<ChatLayout["chat_text_size"], string>;

export type NavigationMode = "auto" | "labels" | "icons" | "hidden";

export function navigationDisplay(
  mode: NavigationMode,
  device: "touch" | "small" | "large",
  split: boolean,
  compactSplit: boolean,
) {
  if (mode !== "auto") return mode;
  return device !== "touch" && (device === "small" || (split && compactSplit))
    ? "icons"
    : "labels";
}

export const workspaceTools = [
  "forum",
  "moments",
  "drive",
  "favorites",
] as const;
export type WorkspaceTool = (typeof workspaceTools)[number];

export function splitBounds(available: number) {
  return {
    min: Math.max(38, Math.ceil(42000 / available)),
    max: Math.min(62, Math.floor(100 - 40000 / available)),
  };
}

export function visibleInPane(target: HTMLElement, region: HTMLElement) {
  const rect = target.getBoundingClientRect();
  let top = rect.top,
    bottom = rect.bottom,
    left = rect.left,
    right = rect.right;
  for (let el = target.parentElement; el; el = el.parentElement) {
    if (el === region || getComputedStyle(el).overflow !== "visible") {
      const clip = el.getBoundingClientRect();
      top = Math.max(top, clip.top);
      bottom = Math.min(bottom, clip.bottom);
      left = Math.max(left, clip.left);
      right = Math.min(right, clip.right);
      if (bottom <= top || right <= left) return false;
    }
    if (el === region) break;
  }
  return true;
}

// A parked page can rebuild its rows while checking local data. Only restore
// focus while the workspace fallback still owns it, never from another pane.
const pendingRow = new WeakMap<
  HTMLElement,
  {
    key: string;
    start?: number | null;
    end?: number | null;
    direction?: HTMLInputElement["selectionDirection"];
  }
>();
export function rememberWorkspaceRow(
  region: HTMLElement,
  previous?: HTMLElement,
) {
  const key = previous?.dataset.workspaceRow ?? previous?.dataset.forumFocus;
  if (key)
    pendingRow.set(
      region,
      previous instanceof HTMLInputElement
        ? {
            key,
            start: previous.selectionStart,
            end: previous.selectionEnd,
            direction: previous.selectionDirection,
          }
        : { key },
    );
  else pendingRow.delete(region);
}
export function resumeWorkspaceRow(list: HTMLElement, partial = false) {
  const region = list.closest<HTMLElement>('[data-active-workspace="true"]');
  if (
    !region ||
    (!list.clientHeight && getComputedStyle(list).display !== "contents")
  )
    return;
  const saved = pendingRow.get(region);
  if (!saved) return;
  if (!partial) pendingRow.delete(region);
  const focused = document.activeElement;
  if (
    focused !== region &&
    focused !== list &&
    focused !==
      region.querySelector("[data-forum-surface], [data-workspace-panel]")
  ) {
    pendingRow.delete(region);
    return;
  }
  const id = CSS.escape(saved.key);
  const row = list.querySelector<HTMLElement>(
    `[data-workspace-row="${id}"],[data-forum-focus="${id}"]`,
  );
  if (
    row &&
    !row.matches(":disabled") &&
    !row.closest("[inert],[hidden]") &&
    visibleInPane(row, region)
  ) {
    pendingRow.delete(region);
    row.focus({ preventScroll: true });
    if (
      row instanceof HTMLInputElement &&
      saved.start != null &&
      saved.end != null
    )
      row.setSelectionRange(
        saved.start,
        saved.end,
        saved.direction ?? undefined,
      );
  }
}

// Capture one visible row without measuring every loaded entry on scroll.
export function workspacePosition(pane: HTMLElement) {
  const top = pane.scrollTop;
  const bounds = pane.getBoundingClientRect();
  const row = pane.ownerDocument
    .elementFromPoint?.(
      bounds.left + pane.clientWidth / 2,
      bounds.top + Math.min(12, pane.clientHeight / 2),
    )
    ?.closest<HTMLElement>("[data-reading-row]");
  if (!row || !pane.contains(row) || !row.dataset.readingRow) return { top };
  return {
    top,
    id: row.dataset.readingRow,
    delta: row.getBoundingClientRect().top - bounds.top,
  };
}
export function restoreWorkspacePosition(
  pane: HTMLElement,
  position: ReturnType<typeof workspacePosition>,
) {
  const row =
    position.id &&
    pane.querySelector<HTMLElement>(
      `[data-reading-row="${CSS.escape(position.id)}"]`,
    );
  pane.scrollTop =
    row && position.delta !== undefined
      ? pane.scrollTop +
        row.getBoundingClientRect().top -
        pane.getBoundingClientRect().top -
        position.delta
      : position.top;
}
