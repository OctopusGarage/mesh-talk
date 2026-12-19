import { useLayoutEffect, useRef, useState, useEffectEvent } from "react";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { splitBounds } from "@/lib/chatLayout";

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
      if (
        compact &&
        node.dataset.list === "inline" &&
        node
          .querySelector(".sidebar-container")
          ?.contains(document.activeElement)
      )
        trigger.current?.focus({ preventScroll: true });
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
          trigger.current?.contains(event.target)
        )
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      setPeek(false);
      trigger.current?.focus({ preventScroll: true });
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
    if (narrow || document.activeElement?.closest(".sidebar-container"))
      trigger.current?.focus({ preventScroll: true });
    toggle();
  });
  useLayoutEffect(() => {
    if (!visible || focused) return;
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  }, [visible, focused]);
  useLayoutEffect(() => {
    if (!overlay) return;
    if (keyboardOpen.current) {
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
        !trigger.current?.contains(e.target)
      )
        setPeek(false);
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside, true);
    const unsubscribe = useChat.subscribe((current, previous) => {
      if (current.active !== previous.active) setPeek(false);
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
