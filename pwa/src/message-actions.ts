// One transient menu per window. Never put message text or geometry in history.
import type { Lookup } from "./chat-tools.js";

export function messageActions(
  $: Lookup,
  t: Translate,
  remember: (sheet: HTMLDialogElement) => void,
  quote: (body: string) => void,
  times: (source: string) => string,
) {
  const menu = $("message-actions"),
    selection = $("selection"),
    more = $("bubble-more"),
    notice = $("copy-notice"),
    result = $("copy-result"),
    details = $("message-times"),
    list = $("reply-list");
  let owner: { bubble: HTMLButtonElement; id?: string } | undefined;
  let tapped: HTMLButtonElement | undefined;
  let expiry: number | undefined;
  let request = 0;

  function original(source: NonNullable<typeof owner>) {
    if (list.contains(source.bubble)) return source.bubble;
    if (!source.id) return;
    return Array.from(list.querySelectorAll("li"))
      .find((row) => row.dataset.message === source.id)
      ?.querySelector("button");
  }
  function clearHint() {
    clearTimeout(expiry);
    more.hidden = true;
    tapped = undefined;
    notice.textContent = "";
  }
  function position(node: HTMLElement, bubble: HTMLElement) {
    const rect = bubble.getBoundingClientRect();
    const view = window.visualViewport;
    // A pinch changes the visible area without changing 100vw. Use the
    // same bounds for sizing and positioning, including landscape cutouts.
    const style = getComputedStyle(node);
    const padding = (edge: string) =>
      Math.max(10, parseFloat(style.getPropertyValue("--inset-" + edge)) || 0) /
      (view?.scale || 1);
    const x0 = view?.offsetLeft ?? 0,
      y0 = view?.offsetTop ?? 0;
    const edgeSpace = parseFloat(style.getPropertyValue("--edge-space")) || 0;
    const left = x0 + padding("left"),
      top = y0 + padding("top") + edgeSpace;
    const right = x0 + (view?.width ?? innerWidth) - padding("right");
    const bottom = y0 + (view?.height ?? innerHeight) - padding("bottom");
    if (node === menu) {
      menu.style.maxWidth = Math.floor(right - left) + "px";
      menu.style.maxHeight = Math.floor(bottom - top) + "px";
    }
    const w = node.offsetWidth,
      h = node.offsetHeight;
    const own = bubble.closest(".own");
    let x = own ? rect.right - w : rect.left;
    let y = rect.top - h - 8;
    if (node === more) {
      x = own ? rect.left - w - 3 : rect.right + 3;
      y = rect.top + (rect.height - h) / 2;
    } else if (y < top && bottom - rect.bottom > rect.top - top) {
      y = rect.bottom + 8;
    }
    node.style.left = Math.max(left, Math.min(right - w, x)) + "px";
    node.style.top = Math.max(top, Math.min(bottom - h, y)) + "px";
  }
  function reposition() {
    if (tapped && list.contains(tapped)) position(more, tapped);
    if (!owner || !menu.open) return;
    const bubble = original(owner);
    if (bubble) position(menu, bubble);
  }
  function reveal(bubble: HTMLButtonElement) {
    const toggleOff = tapped === bubble;
    clearHint();
    if (toggleOff || menu.open || !list.contains(bubble)) return;
    tapped = bubble;
    more.hidden = false;
    position(more, bubble);
    expiry = window.setTimeout(clearHint, 3000);
  }
  function localize() {
    for (const [id, title] of Object.entries({
      "bubble-more": t("Message actions", "消息操作"),
      "cancel-action": t("Close", "关闭"),
      "show-times": t("Message details", "消息详情"),
      selection: t("Select message text", "选择消息文字"),
    }))
      $(id).setAttribute("aria-label", title);
    label();
  }
  function label() {
    const choosing = !selection.hidden;
    const start = selection.selectionStart;
    const end = selection.selectionEnd;
    const part = choosing && (start > 0 || end < selection.value.length);
    $("copy-message").disabled = choosing && start === end;
    $("copy-label").textContent = part
      ? t("Copy selection", "复制所选")
      : t("Copy all", "复制全文");
  }
  function panel(page?: "select" | "details") {
    details.hidden = page !== "details";
    selection.hidden = page !== "select";
    $("select-all").hidden = selection.hidden;
    $("show-times").hidden = !selection.hidden || !details.textContent;
    $("show-times").setAttribute("aria-expanded", String(!details.hidden));
    $("select-text").setAttribute("aria-expanded", String(!selection.hidden));
    result.textContent = "";
    label();
    reposition();
  }
  function selectAll() {
    ++request;
    result.textContent = "";
    selection.focus({ preventScroll: true });
    selection.select();
    label();
  }
  $("select-all").onclick = selectAll;
  $("select-text").onclick = () => {
    ++request;
    panel(selection.hidden ? "select" : undefined);
    if (!selection.hidden) selectAll();
  };
  selection.onselect = label;
  selection.addEventListener("selectionchange", label);
  $("show-times").onclick = () => {
    ++request;
    panel(details.hidden ? "details" : undefined);
  };
  function open(bubble: HTMLButtonElement) {
    if (!list.contains(bubble) || document.querySelector("dialog[open]"))
      return;
    clearHint();
    owner = { bubble, id: bubble.closest("li")?.dataset.message };
    selection.value = bubble.textContent;
    details.textContent = bubble.dataset.times
      ? times(bubble.dataset.times)
      : "";
    panel();
    bubble.focus({ preventScroll: true });
    menu.showModal();
    menu.scrollTop = 0;
    reposition();
    remember(menu);
  }
  more.onclick = () => {
    if (tapped) open(tapped);
  };
  $("quote-message").onclick = () => {
    if (menu.open && owner) quote(selection.value);
  };
  function close() {
    const target = owner && original(owner);
    menu.close();
    target?.focus({ preventScroll: true });
  }
  $("copy-message").onclick = async () => {
    const source = owner;
    if (!source || !menu.open) return;
    const current = ++request;
    const start = selection.selectionStart,
      end = selection.selectionEnd;
    const range = !selection.hidden;
    // A tap between characters can collapse the range before selectionchange.
    // Never silently promote that caret to permission to copy everything.
    if (range && end <= start) return label();
    const text = range ? selection.value.slice(start, end) : selection.value;
    const live = () =>
      menu.open &&
      owner === source &&
      current === request &&
      (!range ||
        (selection.selectionStart === start && selection.selectionEnd === end));
    result.textContent = "";
    try {
      // Use the same activation as the tap. Do not await other work first.
      await navigator.clipboard.writeText(text);
    } catch {
      if (!live()) return;
      panel("select");
      result.textContent = t(
        "Select Copy from the system menu.",
        "请在系统菜单中选择“复制”。",
      );
      reposition();
      selection.focus({ preventScroll: true });
      selection.setSelectionRange(
        range ? start : 0,
        range ? end : selection.value.length,
      );
      label();
      return;
    }
    if (!live()) return;
    const target = original(source);
    close();
    if (!target) return;
    notice.textContent = t("Copied", "已复制");
    position(notice, target);
    expiry = window.setTimeout(clearHint, 1500);
  };
  // Keep selection and native scrolling available below the sheet title.
  const handle = $("actions-title");
  let drag: { id: number; y: number } | undefined;
  function resetSheet() {
    const id = drag?.id;
    drag = undefined;
    if (id !== undefined && handle.hasPointerCapture(id))
      handle.releasePointerCapture(id);
    menu.classList.remove("tracking-sheet");
    menu.style.removeProperty("--sheet-offset");
  }
  handle.onpointerdown = (event) => {
    if (!event.isPrimary || event.button !== 0) return resetSheet();
    if (!matchMedia("(max-width: 600px)").matches) return;
    handle.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, y: event.clientY };
  };
  handle.onpointermove = (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    menu.classList.add("tracking-sheet");
    menu.style.setProperty(
      "--sheet-offset",
      Math.max(0, event.clientY - drag.y) + "px",
    );
  };
  handle.onpointerup = (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const dismiss = event.clientY - drag.y >= 72;
    resetSheet();
    if (dismiss && menu.open) close();
  };
  handle.onlostpointercapture = handle.onpointercancel = resetSheet;
  $("cancel-action").onclick = close;
  const outside = (e: PointerEvent) => {
    const rect = menu.getBoundingClientRect();
    return (
      e.target === menu &&
      (e.clientX < rect.left ||
        e.clientX > rect.right ||
        e.clientY < rect.top ||
        e.clientY > rect.bottom)
    );
  };
  let backdrop: { id: number; x: number; y: number } | undefined;
  function isTap(e: PointerEvent) {
    return (
      backdrop?.id === e.pointerId &&
      Math.hypot(e.clientX - backdrop.x, e.clientY - backdrop.y) <= 8
    );
  }
  menu.onpointerdown = (e) => {
    if (!e.isPrimary) resetSheet();
    backdrop =
      e.isPrimary && e.button === 0 && outside(e)
        ? { id: e.pointerId, x: e.clientX, y: e.clientY }
        : undefined;
  };
  menu.onpointermove = (e) => {
    if (backdrop && !isTap(e)) backdrop = undefined;
  };
  menu.onpointerup = (e) => {
    if (isTap(e) && outside(e)) close();
    backdrop = undefined;
  };
  menu.onpointercancel = () => {
    backdrop = undefined;
  };
  function release() {
    request++;
    backdrop = undefined;
    resetSheet();
    owner = undefined;
    selection.value = details.textContent = result.textContent = "";
  }
  menu.onclose = () => {
    if (!menu.open) release();
  };
  return {
    menu,
    open,
    close,
    reveal,
    localize,
    reposition,
    clearHint,
    reset() {
      clearHint();
      if (menu.open) menu.close();
      release();
    },
  };
}
