// Radix focuses the trigger synchronously inside its close autofocus dispatch.
// Retain the event only through this turn, even when no trigger takes focus.
const restoring = new WeakMap<Document, Event>();

let pageTarget: HTMLElement | undefined;

/** A returning page focuses its remounted shortcut without opening its tooltip. */
export function restorePageFocus(target: HTMLElement) {
  const previous = pageTarget;
  pageTarget = target;
  try {
    target.focus({ preventScroll: true });
  } finally {
    pageTarget = previous;
  }
}

export function isRestoringFocus(document: Document) {
  if (pageTarget && document.activeElement === pageTarget) return true;
  const event = restoring.get(document);
  return !!event && event.eventPhase !== Event.NONE;
}

/** Preserve a newer connected focus owner when Radix releases an older scope. */
export function preserveNewerFocusOnClose(event: Event) {
  if (event.defaultPrevented) return;
  // FocusScope dispatches this event on the closing DOM element, after unmount.
  const closing = event.target as Element;
  const ownerDocument = closing.ownerDocument;
  const active = ownerDocument.activeElement;
  if (
    active?.isConnected &&
    active !== ownerDocument.body &&
    active !== ownerDocument.documentElement &&
    !active.hasAttribute("data-radix-focus-guard") &&
    !closing.contains(active)
  )
    return event.preventDefault();

  restoring.set(ownerDocument, event);
  queueMicrotask(() => {
    if (restoring.get(ownerDocument) === event) restoring.delete(ownerDocument);
  });
}

/** Stable mount ref. Updating panel contents must not reclaim focus. */
export function focusWithoutScroll(node: HTMLElement | null) {
  node?.focus({ preventScroll: true });
}
