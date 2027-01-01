import { decodedImageFor } from "./inlineMediaScrolling";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { ChatLayout } from "@/lib/chatLayout";
import type { VirtuosoHandle } from "react-virtuoso";
import type { ChatMessage, SearchTarget } from "@/store/chat";
import { jumpToLatest } from "./jumpToLatest";
import { decodeStickerMedia } from "@/lib/stickerMedia";
import { inlineImageFrame } from "@/lib/imageDimensions";
import { isImage, isVideo } from "@/lib/mediaTypes";
import { withinInlineCap } from "./mediaFile";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";

/** Seed the virtual list with the footprint of the presentation the viewer can see. */
export function estimateMessageRowHeights(
  messages: readonly ChatMessage[],
  isConcealed: (message: ChatMessage) => boolean,
  spacing: ChatLayout["chat_message_spacing"] = "comfortable",
  textSize: ChatLayout["chat_text_size"] = "standard",
) {
  if (!messages.some((message) => message.file?.media)) return undefined;
  return messages.map((message, index) => {
    const previous = messages[index - 1];
    const grouped =
      previous &&
      previous.who === message.who &&
      previous.fromMe === message.fromMe &&
      !message.recalled &&
      !previous.recalled &&
      Math.abs(message.wallClock - previous.wallClock) < 300_000;
    const rowPadding =
      spacing === "compact" ? (grouped ? 0 : 6) : grouped ? 4 : 12;
    const insets = 32 + rowPadding;
    // Virtuoso records rounded border-box heights. The incoming single-line
    // bubble measures 43.69 CSS pixels before row insets at the default size.
    const extraLineHeight = { standard: 0, large: 3, larger: 6 }[textSize];
    const singleLine = insets + (message.fromMe ? 41 : 44) + extraLineHeight;
    const file = message.file;
    if (
      !(file?.media || message.sticker) ||
      message.recalled ||
      message.protection ||
      isConcealed(message)
    )
      return singleLine;
    if (message.sticker || (file && decodeStickerMedia(file)))
      return insets + 128;
    if (!file || !withinInlineCap(file.name, file.size)) return singleLine;
    if (isImage(file.name)) {
      const height =
        inlineImageFrame(file.imageDimensions)?.height ??
        decodedImageFor(file.fileConv)?.presentation?.frame?.height ??
        (message.fromMe ? 144 : 240);
      return insets + Math.round(height);
    }
    return isVideo(file.name) ? insets + 180 : singleLine;
  });
}

export const messageRowKey = (message: ChatMessage, index: number) =>
  message.call?.call_id
    ? `call-${message.call.call_id}`
    : (message.clientId ?? message.id ?? `pending-${index}`);

type Target = (SearchTarget & { key: string; request: number }) | null;

const isAtBottom = (scroller: HTMLElement) =>
  scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop <= 48;

const canReachPosition = (scroller: HTMLElement, top: number | undefined) =>
  top === undefined || scroller.scrollHeight - scroller.clientHeight >= top;

const subscribeViewportVisibility = (notify: () => void) =>
  subscribeRefreshActivation(notify, { background: false });

/** Movement and restoration for the rendered virtual list, scoped by conversation. */
export function useConversationViewport(
  conversationKey: string,
  messages: ChatMessage[],
  loading: boolean,
  historyError: boolean,
  searchTarget: Target,
  onViewed?: (key: string, ids: string[]) => void,
  layout?: ChatLayout,
) {
  const viewportVisible = useSyncExternalStore(
    subscribeViewportVisibility,
    isRefreshVisible,
    isRefreshVisible,
  );
  const [showJump, setShowJump] = useState(false);
  const [isScrolling, setIsScrolling] = useState(false);
  const [userGestureActive, setUserGestureActive] = useState(false);
  const gestureDeadline = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [highlightedKey, setHighlightedKey] = useState<string | null>(null);
  const [searchMiss, setSearchMiss] = useState(false);
  const exactSearch =
    searchTarget?.key === conversationKey && "reference" in searchTarget;
  // Search uses a separate virtual list. Its measurements must not replace
  // the ordinary reading position when the reader switches conversations.
  const key = exactSearch ? `search:${conversationKey}` : conversationKey;
  const virtuosoRef = useRef<VirtuosoHandle>(null);
  const scrollerRef = useRef<HTMLElement | null>(null);
  // Virtuoso remeasures and rebinds its scroll listener when this ref changes.
  const bindScroller = useCallback((element: HTMLElement | Window | null) => {
    scrollerRef.current = element instanceof HTMLElement ? element : null;
  }, []);
  const scrollPositions = useRef(new Map<string, number>());
  const exactScrollPositions = useRef(new Map<string, number>());
  const restoringScroll = useRef<string | null>(null);
  const lastVisibleRows = useRef(new Map<string, number>());
  const atBottom = useRef(new Map<string, boolean>());
  const anchors = useRef(
    new Map<
      string,
      {
        id: string;
        index: number | null;
        offset: number;
        viewportTop: number;
        viewportHeight: number;
      }
    >(),
  );
  const userInteractionUntil = useRef(0);
  const pendingUserAnchor = useRef(false);
  const wheelDirection = useRef(0);
  const pendingScrollIntent = useRef(false);
  const stationaryMediaAnchor = useRef(false);
  const initialList = useRef<{
    key: string;
    index: number;
    searchRequest: number | null;
  } | null>(null);
  const rendered = useRef({ key, visible: viewportVisible });
  const switched = rendered.current.key !== key;
  if (switched || rendered.current.visible !== viewportVisible) {
    rendered.current = { key, visible: viewportVisible };
    // Child layout measurements precede parent effects. Protect the position
    // before a remounted or resumed list can report a temporary bottom.
    if (switched || (viewportVisible && !pendingScrollIntent.current))
      restoringScroll.current = exactScrollPositions.current.has(key)
        ? key
        : null;
  }
  const savedPosition = useCallback(
    () =>
      restoringScroll.current === key
        ? exactScrollPositions.current.get(key)
        : undefined,
    [key],
  );
  const pinLiveEdge = useCallback(() => {
    const scroller = scrollerRef.current;
    if (
      !scroller ||
      exactSearch ||
      anchors.current.has(key) ||
      pendingUserAnchor.current ||
      pendingScrollIntent.current ||
      atBottom.current.get(key) === false ||
      restoringScroll.current === key ||
      performance.now() < userInteractionUntil.current
    )
      return;
    const top = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
    // Keep Virtuoso's measurement state in sync with the requested movement.
    // Direct writes can fight its correction after an oversized row is measured.
    if (virtuosoRef.current)
      virtuosoRef.current.scrollTo({
        top: Number.MAX_SAFE_INTEGER,
        behavior: "auto",
      });
    else scroller.scrollTop = top;
  }, [key, exactSearch]);
  const restoreVisibleAnchor = useCallback(
    (wheelStep = 0) => {
      const scroller = scrollerRef.current;
      const anchor = anchors.current.get(key);
      if (
        !scroller ||
        !anchor ||
        (!wheelStep && pendingScrollIntent.current) ||
        !isRefreshVisible() ||
        !canReachPosition(scroller, savedPosition())
      )
        return;
      const bounds = scroller.getBoundingClientRect();
      const row = [
        ...scroller.querySelectorAll<HTMLElement>("[data-message-id]"),
      ].find((element) => element.dataset.messageId === anchor.id);
      if (!row) return;
      const delta =
        row.getBoundingClientRect().top - bounds.top - anchor.offset;
      // The row moves opposite the wheel delta. Preserve forward progress,
      // but do not adopt a virtualizer correction that reverses the gesture.
      if (wheelStep && delta * wheelStep <= 0) return;
      if (Math.abs(delta) > 0.5) {
        // This movement belongs to layout restoration, not the previous gesture.
        // Its delayed scroll event must not replace the retained reader anchor.
        if (!wheelStep) userInteractionUntil.current = 0;
        // WebKit can truncate fractional scrollTop writes. Round the target
        // so the residual stays within the half-pixel correction threshold.
        scroller.scrollTop = Math.round(scroller.scrollTop + delta);
      }
      anchor.viewportTop = bounds.top;
      anchor.viewportHeight = bounds.bottom - bounds.top;
      exactScrollPositions.current.set(key, scroller.scrollTop);
    },
    [key, savedPosition],
  );
  const viewedRef = useRef(onViewed);
  viewedRef.current = onViewed;
  const measureRows = useCallback(
    (mode: "observe" | "input" | "settled") => {
      const scroller = scrollerRef.current;
      if (!scroller || !isRefreshVisible()) return;
      // A late scroll-stop, image load or gesture deadline can run before
      // the restoration frame. Never adopt or report the interim rows.
      const saved = savedPosition();
      if (
        saved !== undefined &&
        (!canReachPosition(scroller, saved) ||
          Math.abs(scroller.scrollTop - saved) > 1)
      )
        return;
      const bounds = scroller.getBoundingClientRect();
      const rows = [
        ...scroller.querySelectorAll<HTMLElement>("[data-message-id]"),
      ];
      const visible = rows.filter((row) => {
        const rect = row.getBoundingClientRect();
        return rect.bottom > bounds.top && rect.top < bounds.bottom;
      });
      if (mode !== "observe" && visible[0] && !isAtBottom(scroller)) {
        pendingUserAnchor.current = false;
        const id = visible[0].dataset.messageId!;
        // Keep the original offset across successive loads and stop events.
        // Recapturing each rounding residual would let the same row drift.
        const retained = mode === "settled" ? anchors.current.get(key) : null;
        const itemIndex =
          visible[0].closest<HTMLElement>("[data-index]")?.dataset.index;
        anchors.current.set(key, {
          id,
          index:
            itemIndex !== undefined && Number.isInteger(Number(itemIndex))
              ? Number(itemIndex)
              : null,
          offset:
            retained?.id === id
              ? retained.offset
              : visible[0].getBoundingClientRect().top - bounds.top,
          viewportTop: bounds.top,
          viewportHeight: bounds.bottom - bounds.top,
        });
        if (anchors.current.size > 24)
          anchors.current.delete(anchors.current.keys().next().value!);
      }
      if (
        !loading &&
        !historyError &&
        document.visibilityState === "visible" &&
        document.hasFocus()
      )
        viewedRef.current?.(
          conversationKey,
          visible
            .filter((row) => {
              // Date separators belong to the anchor geometry, but seeing only a
              // separator is not evidence that the message itself was displayed.
              const article =
                row.querySelector<HTMLElement>('[role="article"]') ?? row;
              const rect = article.getBoundingClientRect();
              return rect.bottom > bounds.top && rect.top < bounds.bottom;
            })
            .map((row) => row.dataset.messageId!),
        );
    },
    [conversationKey, key, loading, historyError, savedPosition],
  );

  const latestMeasureRows = useRef(measureRows);
  latestMeasureRows.current = measureRows;

  // Restore by identity after any insertion, including rows inserted in the middle.
  // DOM geometry includes variable-height messages and date separators.
  useLayoutEffect(() => {
    const anchor = anchors.current.get(key);
    if (
      !viewportVisible ||
      !anchor ||
      loading ||
      historyError ||
      (searchTarget?.key === conversationKey &&
        handledSearch.current !== searchTarget.request)
    )
      return;
    const scroller = scrollerRef.current;
    if (!scroller) return;
    let frame = 0;
    let attempts = 0;
    const restoreAnchor = () => {
      if (
        !isRefreshVisible() ||
        anchors.current.get(key) !== anchor ||
        pendingScrollIntent.current
      )
        return;
      const row = [
        ...scroller.querySelectorAll<HTMLElement>("[data-message-id]"),
      ].find((element) => element.dataset.messageId === anchor.id);
      if (row) {
        restoreVisibleAnchor();
      } else if (attempts++ < 12) {
        const index = messages.findIndex(
          (m, i) => messageRowKey(m, i) === anchor.id,
        );
        if (index >= 0) {
          if (attempts === 1)
            virtuosoRef.current?.scrollToIndex({
              index,
              align: "start",
              offset: -anchor.offset,
              behavior: "auto",
            });
          frame = requestAnimationFrame(restoreAnchor);
        }
      }
    };
    restoreAnchor();
    return () => cancelAnimationFrame(frame);
  }, [
    viewportVisible,
    key,
    messages,
    loading,
    historyError,
    searchTarget,
    conversationKey,
    layout,
    restoreVisibleAnchor,
  ]);

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!viewportVisible || !scroller) return;
    let active = true;
    const canMeasure = () => active && isRefreshVisible();
    let frame = 0;
    let attempts = 0;
    let waitingForGeometry = false;
    const measure = () => {
      if (!canMeasure()) return;
      // Restore before reporting visible rows. A resumed virtualizer can
      // temporarily show unrelated messages while it rebuilds the list.
      const saved = savedPosition();
      waitingForGeometry = false;
      if (saved !== undefined && !loading && messages.length) {
        if (!canReachPosition(scroller, saved)) {
          // After this bounded window, only new geometry can resume the work.
          if (attempts++ < 30) frame = requestAnimationFrame(measure);
          else waitingForGeometry = true;
          return;
        }
        restoreVisibleAnchor();
        const top = exactScrollPositions.current.get(key) ?? saved;
        if (scroller.scrollTop !== top) scroller.scrollTop = top;
      }
      pinLiveEdge();
      measureRows(
        pendingUserAnchor.current && !pendingScrollIntent.current
          ? "input"
          : "observe",
      );
      // A deferred correction can move the viewport without a scroll event.
      const bottom = isAtBottom(scroller);
      if (saved !== undefined) atBottom.current.set(key, bottom);
      setShowJump(!bottom);
    };
    // The scroller stays the same size when decoded media resizes a row.
    // Observe its list too, including a list mounted after history arrives.
    let observedList: HTMLElement | null = null;
    const check = () => {
      if (!canMeasure()) return;
      const list = scroller.querySelector<HTMLElement>(
        '[data-testid="virtuoso-item-list"]',
      );
      if (list !== observedList) {
        if (observedList) resize?.unobserve(observedList);
        observedList = list;
        if (list) resize?.observe(list);
      }
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    const resize =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver((entries) => {
            if (!canMeasure()) return;
            const settleReaderAnchor =
              !pendingScrollIntent.current &&
              performance.now() >= userInteractionUntil.current;
            const onlyListChanged =
              entries.length > 0 &&
              entries.every((entry) => entry.target === observedList);
            // The virtualizer owns compensation during a wheel/touch gesture.
            // Retain our stationary anchor only after that input window ends.
            if (
              !onlyListChanged ||
              stationaryMediaAnchor.current ||
              settleReaderAnchor
            )
              restoreVisibleAnchor();
            check();
          });
    resize?.observe(scroller);
    const observer = new MutationObserver((records) => {
      if (!canMeasure()) return;
      if (records.some((record) => record.type === "childList")) check();
      else if (waitingForGeometry && restoringScroll.current === key) {
        // A late virtual row measurement can make the saved offset reachable
        // after frame retries have stopped. No new animation frame is needed.
        measure();
        return;
      }
      if (
        !observedList ||
        pendingScrollIntent.current ||
        !anchors.current.has(key)
      )
        return;

      // After resize compensation, Virtuoso can swap a decoded predecessor
      // for its old padding estimate before publishing the new size. Either
      // change can move the reader before the next scroll or resize event.
      const itemsChanged = records.some((record) =>
        record.type === "childList"
          ? record.target === observedList
          : record.target.parentElement === observedList,
      );
      if (!itemsChanged) return;
      if (performance.now() >= userInteractionUntil.current) {
        restoreVisibleAnchor();
      } else if (wheelDirection.current) {
        // Preserve forward movement during a wheel gesture.
        restoreVisibleAnchor(wheelDirection.current);
      }
    });
    observer.observe(scroller, {
      childList: true,
      subtree: true,
      attributeFilter: ["data-known-size"],
    });
    window.addEventListener("focus", check);
    check();
    return () => {
      active = false;
      observer.disconnect();
      resize?.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("focus", check);
    };
  }, [
    viewportVisible,
    key,
    messages,
    loading,
    historyError,
    measureRows,
    savedPosition,
    restoreVisibleAnchor,
    pinLiveEdge,
  ]);

  const searchCorrection = useRef<number | null>(null);
  const handledSearch = useRef<number | null>(null);

  useEffect(() => {
    pendingUserAnchor.current = false;
    pendingScrollIntent.current = false;
    stationaryMediaAnchor.current = false;
    userInteractionUntil.current = 0;
    setShowJump(false);
    setIsScrolling(false);
    setUserGestureActive(false);
    setSearchMiss(false);
    setHighlightedKey(null);
    return () => {
      if (gestureDeadline.current !== null)
        clearTimeout(gestureDeadline.current);
      gestureDeadline.current = null;
    };
  }, [key]);

  useEffect(() => {
    if (
      !searchTarget ||
      searchTarget.key !== conversationKey ||
      loading ||
      historyError
    )
      return;
    const index = messages.findIndex((message) =>
      "reference" in searchTarget
        ? searchTarget.reference.message_id !== null &&
          message.id === searchTarget.reference.message_id
        : message.wallClock === searchTarget.wallClock &&
          message.text === searchTarget.text &&
          message.fromMe === searchTarget.fromMe,
    );
    if (index < 0) {
      handledSearch.current = searchTarget.request;
      setSearchMiss(true);
      setHighlightedKey(null);
      return;
    }
    setSearchMiss(false);
    if (handledSearch.current === searchTarget.request) return;
    searchCorrection.current = exactSearch ? searchTarget.request : null;
    setHighlightedKey(messageRowKey(messages[index], index));
    const frame = requestAnimationFrame(() => {
      if (restoringScroll.current === key) restoringScroll.current = null;
      pendingUserAnchor.current = false;
      anchors.current.delete(key);
      atBottom.current.set(key, false);
      virtuosoRef.current?.scrollToIndex({
        index,
        align: "center",
        behavior: "auto",
      });
      handledSearch.current = searchTarget.request;
    });
    return () => cancelAnimationFrame(frame);
  }, [
    searchTarget,
    conversationKey,
    key,
    loading,
    historyError,
    messages,
    exactSearch,
  ]);

  useEffect(() => {
    if (!highlightedKey) return;
    const timer = window.setTimeout(() => setHighlightedKey(null), 2800);
    return () => clearTimeout(timer);
  }, [highlightedKey]);

  // initialTopMostItemIndex is an initial condition, not a reactive scroll target.
  // Later ledger updates or row measurements must not change it mid-mount.
  const searchRequest =
    searchTarget?.key === conversationKey && "reference" in searchTarget
      ? searchTarget.request
      : null;
  if (messages.length === 0) initialList.current = null;
  else if (
    initialList.current?.key !== key ||
    initialList.current?.searchRequest !== searchRequest
  ) {
    const anchor = anchors.current.get(key);
    const searchIndex =
      searchTarget?.key === conversationKey && "reference" in searchTarget
        ? messages.findIndex(
            (message) =>
              message.id !== null &&
              message.id === searchTarget.reference.message_id,
          )
        : -1;
    initialList.current = {
      key,
      searchRequest,
      index:
        searchIndex >= 0
          ? searchIndex
          : anchor
            ? Math.max(
                0,
                messages.findIndex((m, i) => messageRowKey(m, i) === anchor.id),
              )
            : exactScrollPositions.current.has(key)
              ? 0
              : Math.min(
                  messages.length - 1,
                  scrollPositions.current.get(key) ?? messages.length - 1,
                ),
    };
  }

  return {
    isScrolling: isScrolling || userGestureActive,
    onScrollingChange(scrolling: boolean) {
      const scroller = scrollerRef.current;
      // A delayed stop notification may follow a virtualizer correction.
      // Preserve the reader's anchor instead of adopting the shifted layout.
      if (
        !scrolling &&
        scroller &&
        anchors.current.has(key) &&
        !pendingScrollIntent.current &&
        isRefreshVisible()
      ) {
        const preserveWheelDirection =
          performance.now() < userInteractionUntil.current;
        userInteractionUntil.current = 0;
        stationaryMediaAnchor.current = true;
        const anchor = anchors.current.get(key);
        const row =
          anchor &&
          [...scroller.querySelectorAll<HTMLElement>("[data-message-id]")].find(
            (candidate) => candidate.dataset.messageId === anchor.id,
          );
        const itemIndex =
          row?.closest<HTMLElement>("[data-index]")?.dataset.index;
        const anchorIndexChanged =
          anchor?.index !== null &&
          anchor?.index !== undefined &&
          itemIndex !== undefined &&
          Number.isInteger(Number(itemIndex)) &&
          Number(itemIndex) !== anchor?.index;
        const wheelStep =
          anchorIndexChanged || !preserveWheelDirection
            ? 0
            : wheelDirection.current;
        restoreVisibleAnchor(wheelStep);
        measureRows(wheelStep ? "input" : "settled");
      }
      setIsScrolling(scrolling);
    },
    virtuosoRef,
    highlightedKey,
    searchMiss,
    showJump,
    scrollerRef: bindScroller,
    stopRestoring(event?: React.SyntheticEvent) {
      searchCorrection.current = null;
      wheelDirection.current =
        event?.type === "wheel"
          ? Math.sign((event as React.WheelEvent).deltaY)
          : 0;
      // Input arrives before the virtualizer's scrolling notification. Keep
      // decode deferred across that gap and short pauses within one gesture.
      setUserGestureActive(true);
      if (gestureDeadline.current !== null)
        clearTimeout(gestureDeadline.current);
      gestureDeadline.current = setTimeout(() => {
        gestureDeadline.current = null;
        if (anchors.current.has(key) && !pendingScrollIntent.current) {
          stationaryMediaAnchor.current = true;
          restoreVisibleAnchor();
          latestMeasureRows.current("settled");
        }
        setUserGestureActive(false);
      }, 250);
      stationaryMediaAnchor.current = false;
      userInteractionUntil.current = performance.now() + 250;
      pendingUserAnchor.current = true;
      pendingScrollIntent.current = true;
      if (restoringScroll.current === key) restoringScroll.current = null;
    },
    onLoadCapture(event: React.SyntheticEvent) {
      // Preserve the stationary reader anchor before child decode handlers
      // publish natural dimensions. Active gestures retain their own anchor.
      if (
        event.target instanceof HTMLImageElement &&
        anchors.current.has(key) &&
        !pendingScrollIntent.current &&
        performance.now() >= userInteractionUntil.current
      ) {
        stationaryMediaAnchor.current = true;
        restoreVisibleAnchor();
        measureRows("settled");
      }
    },
    onClickCapture(event: React.MouseEvent) {
      if (
        !(event.target instanceof Element) ||
        !event.target.closest("[aria-expanded]")
      )
        return;
      // Only completed activation requests reveal. Pointer/touch preparation
      // may instead become a swipe or canceled click and must keep its anchor.
      // Cancel before the child expands and emits an intermediate scroll that
      // would otherwise become a reading anchor and undo the browser's reveal.
      restoringScroll.current = null;
      anchors.current.delete(key);
      pendingUserAnchor.current = false;
      pendingScrollIntent.current = false;
      userInteractionUntil.current = 0;
    },
    initialIndex: initialList.current?.index ?? 0,
    atBottomStateChange(bottom: boolean) {
      if (!isRefreshVisible()) return;
      if (
        scrollerRef.current &&
        !canReachPosition(scrollerRef.current, savedPosition())
      )
        return;
      // Virtuoso can report a previous measurement after a long row changes height.
      // The DOM scroller is the source of truth for whether the reader scrolled up.
      const observedBottom = scrollerRef.current
        ? isAtBottom(scrollerRef.current)
        : bottom;
      if (restoringScroll.current === key) {
        atBottom.current.set(key, observedBottom);
        setShowJump(!observedBottom);
        return;
      }
      if (
        !observedBottom &&
        atBottom.current.get(key) !== false &&
        !anchors.current.has(key) &&
        performance.now() >= userInteractionUntil.current
      ) {
        // Measurement drift is not a reader scroll, but the actual gap still
        // needs a usable jump control until live-edge correction completes.
        setShowJump(true);
        return;
      }
      atBottom.current.set(key, observedBottom);
      if (observedBottom) {
        anchors.current.delete(key);
        scrollPositions.current.delete(key);
        exactScrollPositions.current.delete(key);
      } else {
        scrollPositions.current.set(key, lastVisibleRows.current.get(key) ?? 0);
      }
      setShowJump(!observedBottom);
    },
    rangeChanged(startIndex: number, endIndex?: number) {
      lastVisibleRows.current.set(key, startIndex);
      if (atBottom.current.get(key) === false)
        scrollPositions.current.set(key, startIndex);

      // Measuring a tall predecessor can evict the highlighted row after
      // the initial scroll. Correct once, only while this request owns it.
      if (
        endIndex === undefined ||
        !exactSearch ||
        !highlightedKey ||
        searchCorrection.current !== searchTarget.request ||
        handledSearch.current !== searchTarget.request
      )
        return;
      const index = messages.findIndex(
        (row) => row.id === searchTarget.reference.message_id,
      );
      if (
        index < 0 ||
        (index >= startIndex && index <= endIndex) ||
        messageRowKey(messages[index], index) !== highlightedKey
      )
        return;
      searchCorrection.current = null;
      virtuosoRef.current?.scrollToIndex({
        index,
        align: "center",
        behavior: "auto",
      });
    },
    onScroll(event: React.UIEvent<HTMLElement>) {
      if (!isRefreshVisible()) return;
      if (restoringScroll.current === key) {
        const top = savedPosition();
        const scroller = event.currentTarget;
        if (
          top !== undefined &&
          canReachPosition(scroller, top) &&
          Math.abs(scroller.scrollTop - top) > 1
        )
          scroller.scrollTop = top;
        return;
      }
      const scroller = event.currentTarget;
      pinLiveEdge();
      const anchor = anchors.current.get(key);
      const bounds = scroller.getBoundingClientRect();
      const geometryChanged =
        !!anchor &&
        (anchor.viewportTop !== bounds.top ||
          anchor.viewportHeight !== bounds.bottom - bounds.top);
      // Retain the first scroll intent until a visible anchor is captured: a
      // busy event loop can deliver the scroll well after the momentum window.
      const userScrolling =
        pendingScrollIntent.current ||
        pendingUserAnchor.current ||
        performance.now() < userInteractionUntil.current;
      // A browser or virtualizer adjustment is not a new reading position.
      // Restore before observing rows when the viewport changed under the reader.
      if (geometryChanged || (!userScrolling && anchor)) restoreVisibleAnchor();
      if (userScrolling && !geometryChanged) {
        if (anchor && wheelDirection.current)
          restoreVisibleAnchor(wheelDirection.current);
        anchors.current.delete(key);
        pendingUserAnchor.current = true;
      }
      measureRows(userScrolling && !geometryChanged ? "input" : "observe");
      pendingScrollIntent.current = false;
      if (userScrolling) userInteractionUntil.current = performance.now() + 250;
      const bottom = isAtBottom(scroller);
      atBottom.current.set(key, bottom);
      setShowJump(!bottom);
      if (bottom) {
        pendingUserAnchor.current = false;
        pendingScrollIntent.current = false;
        anchors.current.delete(key);
        scrollPositions.current.delete(key);
        exactScrollPositions.current.delete(key);
        return;
      }
      exactScrollPositions.current.delete(key);
      exactScrollPositions.current.set(key, scroller.scrollTop);
      if (exactScrollPositions.current.size > 24)
        exactScrollPositions.current.delete(
          exactScrollPositions.current.keys().next().value!,
        );
    },
    jumpToMessage(id: string) {
      const index = messages.findIndex((m, i) => messageRowKey(m, i) === id);
      if (index >= 0) {
        restoringScroll.current = null;
        pendingUserAnchor.current = false;
        pendingScrollIntent.current = false;
        atBottom.current.set(key, false);
        anchors.current.delete(key);
        setHighlightedKey(id);
        virtuosoRef.current?.scrollToIndex({
          index,
          align: "center",
          behavior: "auto",
        });
        return true;
      }
      return false;
    },
    jumpToLatest() {
      // Explicit navigation supersedes the recent wheel/pointer momentum window.
      userInteractionUntil.current = 0;
      pendingUserAnchor.current = false;
      pendingScrollIntent.current = false;
      // An explicit return from search targets the remounted recent list.
      atBottom.current.set(conversationKey, true);
      anchors.current.delete(conversationKey);
      exactScrollPositions.current.delete(conversationKey);
      scrollPositions.current.delete(conversationKey);
      if (restoringScroll.current === conversationKey)
        restoringScroll.current = null;
      jumpToLatest(() => virtuosoRef.current);
    },
  };
}
