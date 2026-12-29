import {
  createContext,
  useLayoutEffect,
  useRef,
  useState,
  useEffectEvent,
} from "react";
import { useSettings } from "@/store/settings";
import { restorePageFocus } from "@/components/ui/focus-restoration";
import { convKey, useChat } from "@/store/chat";
import { splitBounds } from "@/lib/chatLayout";

export const ConversationListVisible = createContext(true);

export function useConversationPane(
  visible: boolean,
  split: boolean,
  focused: boolean,
) {
  const pane = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const collapsed = useSettings((s) => s.conversationListCollapsed);
  const save = useSettings((s) => s.saveNavigation);
  const saving = useSettings(
    (s) => s.navigationSaving || s.preferenceState !== "loaded",
  );
  const restoreTrigger = () => {
    if (trigger.current) restorePageFocus(trigger.current);
  };
  const [narrow, setNarrow] = useState(false);
  const [peek, setPeek] = useState(false);
  const [bounds, setBounds] = useState({ min: 38, max: 62 });
  const overlay = visible && narrow && peek && !focused;
  if (peek && !overlay) setPeek(false);
  useLayoutEffect(() => {
    const node = pane.current;
    if (!visible || !node || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      if (!node.clientWidth) return;
      const compact = node.clientWidth < 620;
      // Widening a temporary list can also hide it when the saved layout
      // is collapsed. Transfer focus before the sidebar becomes display:none.
      const willHide = compact
        ? node.dataset.list === "inline"
        : node.dataset.list === "overlay" &&
          useSettings.getState().conversationListCollapsed;
      if (
        willHide &&
        node
          .querySelector(".sidebar-container")
          ?.contains(document.activeElement)
      )
        restoreTrigger();
      setNarrow(compact);
      if (!split) return;
      const other = node.parentElement?.querySelector<HTMLElement>(
        '[data-active-workspace="true"]',
      );
      const available = node.clientWidth + (other?.clientWidth ?? 0);
      // Below the combined minima, lock the ratio while the shell collapses.
      const next =
        available < 830 ? { min: 51, max: 51 } : splitBounds(available);
      setBounds((prev) =>
        prev.min === next.min && prev.max === next.max ? prev : next,
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [visible, split]);
  const toggleDisabled = !narrow && saving;
  const keyboardOpen = useRef(false);
  const toggle = (event?: { detail: number }) => {
    if (toggleDisabled) return;
    if (narrow) {
      keyboardOpen.current = !peek && !event?.detail;
      setPeek(!peek);
    } else void save({ conversation_list_collapsed: !collapsed });
  };
  const shortcut = useEffectEvent((event: KeyboardEvent) => {
    if (
      (!(overlay && event.key === "Escape") && event.code !== "KeyB") ||
      event.defaultPrevented ||
      (event.target instanceof HTMLSelectElement &&
        CSS.supports("selector(:open)") &&
        event.target.matches(":open")) ||
      event.isComposing ||
      event.keyCode === 229 ||
      event.repeat ||
      document.querySelector(
        '[aria-modal="true"],[role="dialog"][data-state="open"]',
      )
    )
      return;
    if (overlay && event.key === "Escape") {
      if (
        !(event.target instanceof Element) ||
        !(
          event.target === document.body ||
          event.target.closest(".sidebar-container") ||
          event.target.closest(".workspace-layout-controls")
        )
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      setPeek(false);
      restoreTrigger();
      return;
    }
    if (
      event.code !== "KeyB" ||
      event.shiftKey ||
      event.altKey ||
      !(event.ctrlKey || event.metaKey) ||
      (event.target instanceof Element &&
        event.target.closest("input,textarea,select,[contenteditable]"))
    )
      return;
    if (toggleDisabled) return;
    event.preventDefault();
    if (
      narrow ||
      document.activeElement?.closest(
        ".sidebar-container, .workspace-layout-controls .sidebar-brand",
      )
    )
      restoreTrigger();
    toggle();
  });
  useLayoutEffect(() => {
    if (!visible || focused) return;
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  }, [visible, focused]);
  useLayoutEffect(() => {
    if (!overlay) return;
    // WebKit can leave focus on a composer or sibling page after a click.
    // Keep Escape within the list or on the button that opened it.
    if (
      keyboardOpen.current ||
      !trigger.current?.contains(document.activeElement)
    ) {
      keyboardOpen.current = false;
      pane.current
        ?.querySelector<HTMLElement>(".sidebar-container")
        ?.focus({ preventScroll: true });
    }
    const outside = (e: PointerEvent | FocusEvent) => {
      if (
        e.target instanceof Element &&
        e.target.closest('[data-testid="chat-shell"]') &&
        !e.target.closest(".sidebar-container") &&
        !e.target.closest(".workspace-layout-controls")
      )
        setPeek(false);
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside, true);
    const unsubscribe = useChat.subscribe((current, previous) => {
      const target = current.searchTarget;
      const jumped =
        current.activeRequest !== previous.activeRequest &&
        target &&
        "reference" in target &&
        target.followUp;
      if (
        jumped ||
        (current.active !== previous.active &&
          (!current.active ||
            !previous.active ||
            convKey(current.active) !== convKey(previous.active)))
      ) {
        if (
          pane.current
            ?.querySelector(".sidebar-container")
            ?.contains(document.activeElement)
        )
          restoreTrigger();
        setPeek(false);
      }
    });
    return () => {
      unsubscribe();
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside, true);
    };
  }, [overlay]);
  return {
    pane,
    trigger,
    bounds,
    toggle,
    saving: toggleDisabled,
    layout: overlay
      ? "overlay"
      : focused || collapsed || narrow
        ? "closed"
        : "inline",
  };
}
