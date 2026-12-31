import { messageActions } from "./message-actions.ts";
// All interaction state belongs to this tab. Only queueText persists a send.
export interface Lookup {
  (id: "chat-search" | "query"): HTMLInputElement;
  (id: "selection"): HTMLTextAreaElement;
  (id: "message-actions"): HTMLDialogElement;
  (id: "older" | "newer" | "copy-message"): HTMLButtonElement;
  (id: string): HTMLElement;
}
type ChatKey = string | null | undefined;
export function describeTimes(
  {
    clock,
    officeAt,
    receivedAt,
    confirmedAt,
    receiptAt,
  }: import("./message-storage.js").MessageTimes & { clock: number },
  t: Translate,
  language?: string,
) {
  const fmt = new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
    timeStyle: "medium",
  });
  const valid = (at?: number): at is number =>
    typeof at === "number" &&
    Number.isSafeInteger(at) &&
    at > 0 &&
    at <= 8640000000000000;
  const rows = [
    [t("Sent", "发送时间"), clock],
    [t("Office confirmation received", "收到邮局存储确认"), officeAt],
    [t("Received on this device", "本机收到"), receivedAt],
    [t("Recipient device confirmed", "对方设备确认"), confirmedAt],
    [t("Receipt received", "本机收到回执"), receiptAt],
  ] as const;
  const lines = rows.flatMap(([label, at]) =>
    valid(at) ? [label + "  " + fmt.format(at)] : [],
  );
  const at = confirmedAt ?? receivedAt;
  if (valid(at) && valid(clock)) {
    if (at < clock || (valid(receiptAt) && receiptAt < at))
      lines.push(t("Device clocks may differ", "设备时间可能存在偏差"));
    else {
      const duration = (ms: number) =>
        " ≈ " +
        new Intl.NumberFormat(language, {
          style: "unit",
          unit: ms >= 60000 ? "minute" : "second",
          maximumFractionDigits: 1,
        }).format(ms / (ms >= 60000 ? 60000 : 1000));
      if (at - clock >= 1000)
        lines.push(t("Delivery time", "投递耗时") + duration(at - clock));
      if (valid(receiptAt) && receiptAt - at >= 1000)
        lines.push(t("Receipt delay", "回执延迟") + duration(receiptAt - at));
    }
  }
  return lines.join("\n");
}

export function chatTools(
  $: Lookup,
  t: Translate,
  field: HTMLTextAreaElement,
  rememberSheet: (sheet: HTMLDialogElement) => void,
  onSearchClosed: () => void,
  onSearchOpened?: () => void,
) {
  const search = $("chat-search"),
    latest = $("latest"),
    scroller = $("history"),
    quote = $("quote"),
    excerpt = $("excerpt");

  const lookup = $("lookup"),
    query = $("query"),
    list = $("reply-list");
  const actions = messageActions($, t, rememberSheet, quoteText, (value) =>
    describeTimes(JSON.parse(value), t, document.documentElement.lang),
  );
  function localize() {
    actions.localize();
    $("discard").setAttribute("aria-label", t("Remove quote", "取消引用"));
    for (const [id, label] of Object.entries({
      find: t("Find in chat", "查找聊天消息"),
      older: t("Previous match", "上一个结果"),
      newer: t("Next match", "下一个结果"),
      "end-find": t("Close search", "关闭查找"),
      query: t("Search recent messages", "搜索近期消息"),
    }))
      $(id).setAttribute("aria-label", label);
    query.placeholder = t("Recent messages", "近期消息");
  }
  localize();
  let offset = 0;
  let matchedId: string | undefined;
  function match(rows: Iterable<Element>, scroll = false) {
    const term = query.value.trim();
    const phrase = term
      ? new RegExp(term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "iu")
      : null;
    const hits: Element[] = [];
    for (const row of rows) {
      const bubble = row.querySelector("button");
      if (!bubble) continue;
      if (bubble.firstElementChild) bubble.textContent = bubble.textContent;
      row.classList.remove("match");
      if (phrase?.test(bubble.textContent)) hits.push(row);
    }
    const count = hits.length;
    const prior =
      !scroll && matchedId
        ? hits.findIndex(
            (row) => row.getAttribute("data-message") === matchedId,
          )
        : -1;
    offset =
      prior >= 0 ? count - 1 - prior : Math.min(offset, Math.max(0, count - 1));
    const current = hits[count - 1 - offset];
    matchedId = current?.getAttribute("data-message") ?? undefined;
    const body = current?.querySelector("button");
    if (body && phrase) {
      current.classList.add("match");
      // Search counts messages. Mark literal text only, without parsing user
      // input as HTML or changing the text used for quotes and copying.
      const text = body.textContent;
      const parts = document.createDocumentFragment();
      let cursor = 0,
        marked = 0;
      for (const match of text.matchAll(new RegExp(phrase, "giu"))) {
        const mark = document.createElement("mark");
        mark.textContent = match[0];
        parts.append(text.slice(cursor, match.index), mark);
        cursor = match.index + match[0].length;
        if (++marked === 64) break;
      }
      parts.append(text.slice(cursor));
      body.replaceChildren(parts);
      if (scroll)
        body.querySelector("mark")?.scrollIntoView({ block: "center" });
    }
    $("matches").textContent = term
      ? count
        ? count - offset + " / " + count
        : t("None", "无结果")
      : "";
    $("older").disabled = $("newer").disabled = count < 2;
    return count;
  }
  // Reading and search share one anchor format. An older message can
  // arrive ahead of the visible row while the user is searching.
  function anchor() {
    const top = scroller.getBoundingClientRect().top;
    for (const row of list.querySelectorAll<HTMLElement>(
      ":scope > [data-message]",
    )) {
      const rect = row.getBoundingClientRect();
      if (row.dataset.message && rect.bottom > top)
        return { id: row.dataset.message, offset: Math.round(rect.top - top) };
    }
  }
  function restoreAnchor(position: ReturnType<typeof anchor>) {
    if (!position) return false;
    const row = Array.from(list.children).find(
      (item) => item.getAttribute("data-message") === position.id,
    );
    if (!row) return false;
    scroller.scrollTop +=
      row.getBoundingClientRect().top -
      scroller.getBoundingClientRect().top -
      position.offset;
    return true;
  }
  let readingTop = 0;
  let beforeSearch: ReturnType<typeof anchor>;
  function toggle(open: boolean) {
    if (open) {
      resetSwipe();
      actions.clearHint();
      readingTop = scroller.scrollTop;
      beforeSearch = anchor();
      onSearchOpened?.();
    }
    lookup.hidden = !open;
    $("find").setAttribute("aria-expanded", String(open));
    query.value = "";
    offset = 0;
    match(list.children);
    if (open) query.focus();
    else {
      if (!restoreAnchor(beforeSearch)) scroller.scrollTop = readingTop;
      beforeSearch = undefined;
      $("find").focus({ preventScroll: true });
      onSearchClosed();
    }
    update();
  }
  $("find").onclick = () => toggle(lookup.hidden);
  $("end-find").onclick = () => toggle(false);
  query.oninput = () => {
    offset = 0;
    match(list.children, true);
  };
  function step(delta: number) {
    const count = match(list.children);
    if (!count) return;
    offset = (offset + delta + count) % count;
    match(list.children, true);
  }
  $("older").onclick = () => step(1);
  $("newer").onclick = () => step(-1);
  query.onkeydown = (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") toggle(false);
    if (event.key === "Enter") step(event.shiftKey ? -1 : 1);
  };
  // Only the active editor owns a quote. Encrypted drafts own inactive chats.
  let quoted: { target: ChatKey; value: string } | undefined;
  const quoteFor = (target: ChatKey) =>
    quoted?.target === target ? quoted?.value : undefined;
  function setQuote(target: ChatKey, value?: string) {
    quoted = value ? { target, value } : undefined;
    if (target === key) renderQuote();
  }
  let key: ChatKey;
  const scopes = $("scopes");
  const buttons = [...scopes.children].filter(
    (item) => item instanceof HTMLElement,
  );
  let scope = "all";
  for (const button of buttons)
    button.onclick = () => {
      scope = button.dataset.scope ?? "all";
      $("choose").scrollTop = 0;
      filter();
    };
  const contactRows = () =>
    [...$("contacts").children].filter((item) => item instanceof HTMLElement);
  function filter() {
    const term = search.value.trim().toLocaleLowerCase();
    const contacts = contactRows();
    const directory = $("choose").classList.contains("directory");
    scopes.hidden = directory || !!term;
    const active = scopes.hidden ? "all" : scope;
    for (const button of buttons)
      button.setAttribute(
        "aria-pressed",
        String(button.dataset.scope === active),
      );
    const included = (row: Element) =>
      active === "all" || !!row.querySelector(".unread-count");
    const matches = (row: Element) =>
      !term ||
      [...row.querySelectorAll(directory ? "strong" : "strong, small")].some(
        (part) =>
          part.textContent.toLocaleLowerCase().includes(term) ||
          part.getAttribute("data-profile")?.toLocaleLowerCase().includes(term),
      );
    // A fresh pairing offers the whole directory until the first chat opens.
    for (const row of contacts)
      row.hidden =
        !included(row) ||
        !matches(row) ||
        (!directory &&
          !!key &&
          !term &&
          !row.hasAttribute("aria-current") &&
          !row.classList.contains("has-preview"));
    $("recent").hidden =
      !key ||
      $("recent").hasAttribute("data-in-list") ||
      (directory && !$("recent").hasAttribute("data-listed")) ||
      !included($("recent")) ||
      !matches($("recent"));
    const missing = contacts.every((row) => row.hidden);
    const ready = $("contact-hint").dataset.state === "ready";
    const empty = $("scope-empty");
    empty.hidden =
      active === "all" || !ready || !missing || !$("recent").hidden;
    if (!empty.hidden)
      empty.textContent = t("You’re all caught up", "暂无未读消息");
    $("contact-hint").hidden =
      ready &&
      ((!!term && missing) ||
        ($("contact-hint").classList.contains("directory-label") &&
          (directory || active !== "all" || !!key || !!term)));
    $("contact-help").hidden = !directory || !missing || !$("recent").hidden;
    $("clear-search").hidden = !term;
    $("no-results").hidden = !ready || !term || !missing || !$("recent").hidden;
  }
  search.oninput = filter;
  $("clear-search").onclick = () => {
    search.value = "";
    filter();
    search.focus();
  };
  search.onkeydown = (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") $("clear-search").click();
    if (event.key === "Enter") {
      const rows = [$("recent"), ...contactRows()].filter((row) => !row.hidden);
      if (rows.length === 1) rows[0].click();
    }
  };
  function renderQuote() {
    const pinned = nearEnd();
    const text = quoteFor(key);
    quote.hidden = !text;
    excerpt.textContent = text ?? "";
    if (pinned) scroller.scrollTop = scroller.scrollHeight;
    update();
  }
  function removeQuote() {
    setQuote(key, "");
  }
  $("discard").onclick = () => {
    removeQuote();
    field.oninput?.(new Event("input"));
    field.focus();
  };
  function quoteText(text: string) {
    const chars = Array.from(text.replace(/\s+/gu, " ").trim());
    setQuote(
      key,
      chars.slice(0, 120).join("") + (chars.length > 120 ? "…" : ""),
    );

    if (actions.menu.open) actions.close();
    if (!lookup.hidden) toggle(false);
    field.oninput?.(new Event("input"));
    field.focus();
  }
  // Only commit a single horizontal gesture on the same live bubble.
  // Leave vertical scrolling, system edges and multi-touch to the browser.
  let swipe:
    | { bubble: HTMLButtonElement; x: number; y: number; minX: number }
    | undefined;
  function clearDrag(bubble: HTMLButtonElement) {
    bubble.style.removeProperty("--drag");
    bubble.classList.remove("quote-ready", "tracking-quote");
    if (!bubble.style.length) bubble.removeAttribute("style");
    if (!bubble.classList.length) bubble.removeAttribute("class");
  }
  let hold: number | undefined;
  function cancelHold() {
    clearTimeout(hold);
    hold = undefined;
  }
  function resetSwipe() {
    cancelHold();
    if (swipe) clearDrag(swipe.bubble);
    swipe = undefined;
  }
  // Only the active bubble has temporary gesture styling. Compare a clean
  // copy of that row so an unchanged read cannot detach the touch target.
  function sameRow(current: Element, next: Element) {
    if (current.isEqualNode(next)) return true;
    if (swipe?.bubble.parentElement !== current) return false;
    const copy = current.cloneNode(true) as Element;
    clearDrag(copy.querySelector("button")!);
    return copy.isEqualNode(next);
  }
  list.addEventListener(
    "touchstart",
    (event) => {
      resetSwipe();
      const bubble =
        event.target instanceof Element && event.target.closest("button");
      if (!bubble || event.touches.length !== 1 || !key) return;
      const { clientX: x, clientY: y } = event.touches[0];
      if (x <= 16 || x >= innerWidth - 16) return;
      swipe = { bubble, x, y, minX: x };
      hold = window.setTimeout(() => {
        resetSwipe();
        if (!document.hidden) actions.open(bubble);
      }, 420);
    },
    { passive: true },
  );
  list.addEventListener(
    "touchmove",
    (event) => {
      if (!swipe) return;
      const { bubble, x, y } = swipe;
      if (event.touches.length !== 1) return resetSwipe();
      const point = event.touches[0];
      if (Math.hypot(point.clientX - x, point.clientY - y) > 8) cancelHold();
      if (Math.abs(point.clientY - y) > 18 || point.clientX > swipe.minX + 8)
        return resetSwipe();
      if (x <= 40 || x >= innerWidth - 24 || !lookup.hidden) return;
      swipe.minX = Math.min(swipe.minX, point.clientX);
      const distance = x - point.clientX;
      if (distance < 5 && !bubble.classList.contains("tracking-quote")) return;
      bubble.classList.add("tracking-quote");
      bubble.style.setProperty(
        "--drag",
        Math.max(-42, Math.min(0, -distance / 2)) + "px",
      );
      bubble.classList.toggle("quote-ready", distance >= 60);
    },
    { passive: true },
  );
  list.addEventListener("touchcancel", resetSwipe);
  list.addEventListener(
    "touchend",
    (event) => {
      if (!swipe) return;
      const { bubble, x, y } = swipe;
      const point = event.changedTouches[0];
      if (
        hold !== undefined &&
        point &&
        !event.touches.length &&
        Math.hypot(point.clientX - x, point.clientY - y) <= 8 &&
        event.cancelable
      ) {
        resetSwipe();
        event.preventDefault();
        actions.reveal(bubble);
        return;
      }
      const ready =
        bubble.classList.contains("quote-ready") &&
        point?.clientX <= swipe.minX + 8;
      resetSwipe();
      if (
        !ready ||
        !point ||
        event.touches.length ||
        x - point.clientX < 60 ||
        Math.abs(point.clientY - y) > 18 ||
        !list.contains(bubble) ||
        field.disabled ||
        !lookup.hidden ||
        document.querySelector("dialog[open]")
      )
        return;
      event.preventDefault();
      quoteText(bubble.textContent);
    },
    { passive: false },
  );
  // A light touch reveals one quiet shortcut. Mouse, keyboard and assistive
  // activation use the same menu directly, without a timed gesture.
  list.onclick = list.oncontextmenu = (event) => {
    const bubble =
      event.target instanceof Element && event.target.closest("button");
    if (!bubble || !key) return;
    event.preventDefault();
    resetSwipe();
    actions.open(bubble);
  };
  function cancelInteraction() {
    resetSwipe();
    actions.reset();
  }
  const nearEnd = () =>
    scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 60;
  function update() {
    latest.hidden = !lookup.hidden || nearEnd();
  }
  scroller.onscroll = () => {
    cancelHold();
    actions.clearHint();
    update();
  };
  latest.onclick = () => {
    scroller.scrollTop = scroller.scrollHeight;
    update();
  };
  return {
    closeActions: actions.close,
    positionActions: actions.reposition,
    dismissShortcut() {
      cancelHold();
      actions.clearHint();
    },
    cancelInteraction,
    filter,
    match,
    anchor,
    restoreAnchor,
    nearEnd,
    sameRow,
    localize,
    update,
    enter(nextKey: ChatKey, keepList = false) {
      cancelInteraction();
      if (!lookup.hidden) toggle(false);
      if (!nextKey) scope = "all";
      key = nextKey;
      if (!keepList) {
        search.value = "";
        $("clear-search").hidden = $("no-results").hidden = true;
        $("scope-empty").hidden = true;
        $("contact-hint").hidden = false;
      }
      renderQuote();
    },
    restoreQuote: setQuote,
    submission(text: string) {
      const original = quoteFor(key),
        owner = key;
      return {
        text: original ? "> " + original + "\n" + text : text,
        committed() {
          if (owner === key && original === quoteFor(owner)) removeQuote();
        },
      };
    },
  };
}
