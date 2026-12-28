// All interaction state belongs to this tab. Only queueText persists a send.
interface Lookup {
  (id: "chat-search" | "query"): HTMLInputElement;
  (id: "selection"): HTMLTextAreaElement;
  (id: "message-actions"): HTMLDialogElement;
  (id: "older" | "newer" | "reload-contacts"): HTMLButtonElement;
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
) {
  const fmt = new Intl.DateTimeFormat(undefined, {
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
        new Intl.NumberFormat(undefined, {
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
    actions = $("message-actions"),
    quote = $("quote"),
    excerpt = $("excerpt");

  const lookup = $("lookup"),
    query = $("query"),
    list = $("reply-list");
  function localize() {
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
    const term = query.value.trim().toLocaleLowerCase();
    const hits = [];
    for (const row of rows) {
      row.classList.remove("match");
      if (
        term &&
        row.firstElementChild?.textContent.toLocaleLowerCase().includes(term)
      )
        hits.push(row);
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
    current?.classList.add("match");
    if (scroll) current?.scrollIntoView({ block: "center" });
    $("matches").textContent = term
      ? count
        ? count - offset + " / " + count
        : t("None", "无结果")
      : "";
    $("older").disabled = $("newer").disabled = count < 2;
    return count;
  }
  function toggle(open: boolean) {
    if (open) {
      resetSwipe();
      onSearchOpened?.();
    }
    lookup.hidden = !open;
    $("find").setAttribute("aria-expanded", String(open));
    query.value = "";
    offset = 0;
    match(list.children);
    if (open) query.focus();
    else {
      $("find").focus();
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
  let key: ChatKey, selected: string | undefined;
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
      active === "all" ||
      (active === "draft"
        ? row.classList.contains("draft")
        : !!row.querySelector(".unread-count"));
    const matches = (row: Element) =>
      !term ||
      [...row.querySelectorAll(directory ? "strong" : "strong, small")].some(
        (part) => part.textContent.toLocaleLowerCase().includes(term),
      );
    // A fresh pairing offers the whole directory until the first chat opens.
    for (const row of contacts)
      row.hidden =
        !included(row) ||
        !matches(row) ||
        (!directory &&
          !!key &&
          !term &&
          !row.classList.contains("has-preview"));
    $("recent").hidden =
      !key ||
      (directory && !$("recent").hasAttribute("data-listed")) ||
      !included($("recent")) ||
      !matches($("recent"));
    const missing = contacts.every((row) => row.hidden);
    const ready = $("contact-hint").dataset.state === "ready";
    const empty = $("scope-empty");
    empty.hidden =
      active === "all" || !ready || !missing || !$("recent").hidden;
    if (!empty.hidden)
      empty.textContent =
        active === "draft"
          ? t("No drafts", "没有草稿")
          : t("You’re all caught up", "暂无未读消息");
    $("contact-hint").hidden =
      ready &&
      ((!!term && missing) ||
        ($("contact-hint").classList.contains("directory-label") &&
          (directory || active !== "all" || !!key || !!term)));
    $("clear-search").hidden = !term;
    $("no-results").hidden =
      !ready ||
      !term ||
      !missing ||
      !$("recent").hidden ||
      $("reload-contacts").disabled;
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

    if (actions.open) actions.close();
    if (!lookup.hidden) toggle(false);
    field.oninput?.(new Event("input"));
    field.focus();
  }
  $("quote-message").onclick = () => {
    if (selected !== undefined) quoteText(selected);
  };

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
  function resetSwipe() {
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
      if (!bubble || event.touches.length !== 1 || !key || !lookup.hidden)
        return;
      const { clientX: x, clientY: y } = event.touches[0];
      if (x > 40 && x < innerWidth - 24) swipe = { bubble, x, y, minX: x };
    },
    { passive: true },
  );
  list.addEventListener(
    "touchmove",
    (event) => {
      if (!swipe) return;
      const { bubble, x, y } = swipe;
      const point = event.touches[0];
      if (
        event.touches.length !== 1 ||
        Math.abs(point.clientY - y) > 18 ||
        point.clientX > swipe.minX + 8
      )
        return resetSwipe();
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
  let copyGeneration = 0;
  $("copy-message").onclick = async () => {
    const text = selected;
    const owner = actionSource;
    if (text === undefined || !owner || !actions.open) return;
    const request = ++copyGeneration;
    const current = () =>
      actions.open &&
      owner === actionSource &&
      owner.chat === key &&
      request === copyGeneration;
    $("copy-result").textContent = "";
    try {
      await navigator.clipboard.writeText(text);
      if (current()) $("copy-result").textContent = t("Copied", "已复制");
    } catch {
      if (!current()) return;
      $("copy-result").textContent = t(
        "Select Copy from the system menu.",
        "请在系统菜单中选择“复制”。",
      );
      $("selection").focus();
      $("selection").select();
    }
  };
  let actionSource:
    { chat: ChatKey; bubble: HTMLButtonElement; id?: string } | undefined;
  function closeActions() {
    const source = actionSource;
    actions.close();
    if (!source || source.chat !== key) return;
    // A receipt may replace the original bubble while the dialog is open.
    const target = source.bubble.isConnected
      ? source.bubble
      : source.id
        ? Array.from(list.querySelectorAll("li"))
            .find((item) => item.dataset.message === source.id)
            ?.querySelector("button")
        : undefined;
    target?.focus({ preventScroll: true });
  }
  // Keep selection and native scrolling available below the sheet title.
  const handle = $("actions-title");
  let drag: { id: number; y: number } | undefined;
  function resetSheet() {
    const id = drag?.id;
    drag = undefined;
    if (id !== undefined && handle.hasPointerCapture(id))
      handle.releasePointerCapture(id);
    actions.classList.remove("tracking-sheet");
    actions.style.removeProperty("--sheet-offset");
  }
  handle.onpointerdown = (event) => {
    if (!event.isPrimary || event.button !== 0) return resetSheet();
    if (!matchMedia("(max-width: 600px)").matches) return;
    handle.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, y: event.clientY };
  };
  handle.onpointermove = (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    actions.classList.add("tracking-sheet");
    actions.style.setProperty(
      "--sheet-offset",
      Math.max(0, event.clientY - drag.y) + "px",
    );
  };
  handle.onpointerup = (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const dismiss = event.clientY - drag.y >= 72;
    resetSheet();
    if (dismiss && actions.open) closeActions();
  };
  handle.onlostpointercapture = handle.onpointercancel = resetSheet;
  $("cancel-action").onclick = closeActions;
  actions.onclose = () => {
    if (actions.open) return;
    resetSheet();
    actionSource = undefined;
    selected = undefined;
    $("selection").value = "";
    $("message-times").textContent = "";
    $("copy-result").textContent = "";
  };
  $("reply-list").onclick = (event) => {
    const bubble =
      event.target instanceof Element && event.target.closest("button");
    if (!bubble || !key) return;
    const id = bubble.closest("li")?.dataset.message;
    $("copy-result").textContent = "";
    actionSource = { chat: key, bubble, id };
    selected = bubble.textContent;
    $("selection").value = selected;
    $("message-times").textContent = bubble.dataset.times
      ? describeTimes(JSON.parse(bubble.dataset.times), t)
      : "";
    bubble.focus({ preventScroll: true });
    actions.showModal();
    rememberSheet(actions);
  };
  const nearEnd = () =>
    scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 60;
  function update() {
    latest.hidden = !lookup.hidden || nearEnd();
  }
  scroller.onscroll = update;
  latest.onclick = () => {
    scroller.scrollTop = scroller.scrollHeight;
    update();
  };
  return {
    closeActions,
    filter,
    match,
    nearEnd,
    sameRow,
    localize,
    update,
    enter(nextKey: ChatKey) {
      resetSwipe();
      resetSheet();
      if (!lookup.hidden) toggle(false);
      if (key !== nextKey) scope = "all";
      key = nextKey;
      search.value = "";
      $("clear-search").hidden = $("no-results").hidden = true;
      $("scope-empty").hidden = true;
      $("contact-hint").hidden = false;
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
