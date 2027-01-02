import { Component } from "react";
import { ease, motionTokens } from "@/lib/motion";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import type { ConversationListRow } from "./conversationList";

type Rows = readonly ConversationListRow[];
interface Props {
  nav: HTMLElement | null;
  motion: boolean;
  visible: Rows;
  folded: Rows;
  expanded: boolean;
  open: boolean;
}

function sameOrder(a: Rows, b: Rows) {
  return (
    a === b ||
    (a.length === b.length && a.every((row, i) => row.id === b[i].id))
  );
}

// Work only with mounted rows, including the current virtual window. Read all
// positions before writing transforms. Scroll movement isn't a list reorder.
function positions(nav: HTMLElement) {
  const viewport = nav.getBoundingClientRect();
  const result = new Map<string, { node: HTMLElement; top: number }>();
  for (const node of nav.querySelectorAll<HTMLElement>("[data-layout-key]")) {
    const rect = node.getBoundingClientRect();
    if (rect.height && rect.bottom > viewport.top && rect.top < viewport.bottom)
      result.set(node.dataset.layoutKey!, {
        node,
        top: rect.top - viewport.top,
      });
  }
  return result;
}

interface Snapshot {
  before: { scroll: number; rows: ReturnType<typeof positions> } | null;
  focused?: string;
}

/** Capture the outgoing DOM immediately before React moves or removes rows.
 * Close gaps by moving survivors. Never keep a deleted or hidden row alive. */
export class ConversationLayout extends Component<
  Props,
  unknown,
  Snapshot | null
> {
  private running = new Set<Animation>();
  private stopWatching?: () => void;

  private cancel() {
    this.stopWatching?.();
    this.stopWatching = undefined;
    for (const animation of this.running) animation.cancel();
    this.running.clear();
  }

  getSnapshotBeforeUpdate(previous: Props): Snapshot | null {
    const { nav, motion, visible, folded, expanded, open } = this.props;
    if (
      !nav ||
      previous.nav !== nav ||
      !open ||
      !previous.open ||
      (sameOrder(previous.visible, visible) &&
        previous.expanded === expanded &&
        (expanded
          ? sameOrder(previous.folded, folded)
          : !!previous.folded.length === !!folded.length))
    )
      return null;
    const active = nav.ownerDocument.activeElement;
    return {
      before:
        motion &&
        isRefreshVisible() &&
        (previous.visible.length || previous.folded.length)
          ? { scroll: nav.scrollTop, rows: positions(nav) }
          : null,
      focused:
        active && nav.contains(active) && active.matches("[data-conv-option]")
          ? (active.getAttribute("data-testid") ?? undefined)
          : undefined,
    };
  }

  componentDidUpdate(
    _previous: Props,
    _state: unknown,
    snapshot: Snapshot | null,
  ) {
    const { nav, motion, open } = this.props;
    if (!motion || !open || snapshot) this.cancel();
    if (!nav || !snapshot) return;
    if (
      snapshot.focused &&
      nav.ownerDocument.activeElement === nav.ownerDocument.body
    ) {
      const moved = Array.from(
        nav.querySelectorAll<HTMLElement>("[data-conv-option]"),
      ).find((row) => row.dataset.testid === snapshot.focused);
      (
        moved ??
        nav.querySelector<HTMLElement>(
          '[data-testid="offline-contacts-toggle"]',
        ) ??
        nav.querySelector<HTMLElement>('[data-testid="direct-messages-toggle"]')
      )?.focus({ preventScroll: true });
    }
    if (
      !snapshot.before ||
      !isRefreshVisible() ||
      snapshot.before.scroll !== nav.scrollTop
    )
      return;
    const after = positions(nav);
    const height = nav.clientHeight;
    for (const [key, { node, top }] of after) {
      if (!node.animate) continue;
      const old = snapshot.before.rows.get(key);
      const dy = old ? old.top - top : -6;
      if (Math.abs(dy) < 1 || Math.abs(dy) > height) continue;
      const animation = node.animate(
        [
          { transform: `translateY(${dy}px)`, opacity: old ? 1 : 0 },
          { transform: "translateY(0)", opacity: 1 },
        ],
        {
          duration: motionTokens.standard * 1000,
          easing: `cubic-bezier(${ease.join(",")})`,
        },
      );
      this.running.add(animation);
      // A hidden WebView can suspend the finish callback. Drop transforms
      // immediately and let the next visible reorder measure the current DOM.
      this.stopWatching ??= subscribeRefreshActivation(
        () => {
          if (!isRefreshVisible()) this.cancel();
        },
        { background: false },
      );
      const remove = () => {
        if (this.running.delete(animation) && !this.running.size) this.cancel();
      };
      animation.finished.then(remove, remove);
    }
  }

  componentWillUnmount() {
    this.cancel();
  }

  render() {
    return null;
  }
}
