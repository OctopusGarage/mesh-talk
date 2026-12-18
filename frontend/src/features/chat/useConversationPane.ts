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
      setNarrow(node.clientWidth < 620);
      if (!split) return;
      const other = node.parentElement?.querySelector<HTMLElement>(
        '[data-active-workspace="true"]',
      );
      const available = node.clientWidth + (other?.clientWidth ?? 0);
      if (available < 830) return;
      const next = splitBounds(available);
      setBounds((prev) =>
        prev.min === next.min && prev.max === next.max ? prev : next,
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [visible, split]);
  const toggle = () => {
    if (narrow) setPeek(!peek);
    else if (!saving) void save({ conversation_list_collapsed: !collapsed });
  };
  const shortcut = useEffectEvent((event: KeyboardEvent) => {
    if (
      (!(overlay && event.key === "Escape") && event.code !== "KeyB") ||
      event.defaultPrevented ||
      event.isComposing ||
      event.keyCode === 229 ||
      event.repeat ||
      document.querySelector(
        '[aria-modal="true"],[role="dialog"][data-state="open"]',
      )
    )
      return;
    if (overlay && event.key === "Escape") {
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
    if (!narrow && saving) return;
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
    const outside = (e: PointerEvent) => {
      if (
        e.target instanceof Element &&
        e.target.closest('[data-testid="chat-shell"]') &&
        !e.target.closest(".sidebar-container") &&
        !trigger.current?.contains(e.target)
      )
        setPeek(false);
    };
    document.addEventListener("pointerdown", outside, true);
    const unsubscribe = useChat.subscribe((current, previous) => {
      if (current.active !== previous.active) setPeek(false);
    });
    return () => {
      unsubscribe();
      document.removeEventListener("pointerdown", outside, true);
    };
  }, [overlay]);
  return {
    pane,
    trigger,
    bounds,
    toggle,
    saving: !narrow && saving,
    layout: overlay
      ? "overlay"
      : focused || collapsed || narrow
        ? "closed"
        : "inline",
  };
}
