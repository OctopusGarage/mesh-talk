import { recordNote, syncNotes, type NoteLink } from "./contact-notes.js";
import { directoryForRefresh } from "./message-storage.js";
import { historyReader } from "./history-reader.js";
import {
  gatewayExchange,
  nearbyListeners,
  accountOfficeKey,
  inboxIndex,
  sameAddresses,
} from "./directory.js";
import { voiceSession } from "./voice-session.js";
import { privacy } from "./privacy.js";
import { alerts } from "./alerts.js";
import { notificationSettings, notificationTarget, watchNoticeWake } from "./notifications.js";
import { prepareOfflineLaunch } from "./offline.js";
import { hostedOffice, retiredOffice, sharedOffice, hostedHomes, desktopDownload, installControls } from "./install.js";
import { chatNavigation } from "./chat-navigation.js";
import { chatTools } from "./chat-tools.js";
import {
  allowVerifiedOffice, changeAccess, filterChoice, officeWrite, readRestrictions,
  type OfficeAction, type OfficeChoice,
} from "./office-access.js";
import { addressScope, routePanel, submissionRoutes, orderedOffices as rankOffices } from "./routes.js";
import { connectionSetup, type SavedOffice } from "./office-setup.js";
import { readCodeImage, scanCode } from "./scanner.js";
import { readRoot, rootSetup } from "./root-setup.js";
import {
  certificateHint,
  connectionGuide,
  ConnectionProblem,
  desktopBrowser,
  desktopConnectionGuide,
} from "./connection.js";
import {
  directoryExchange,
  renewPhone,
  deliverPending,
  pendingWork,
  pendingDestinations,
  temporaryDeliveryFailure,
  openHistory,
  resumeSentHistory,
  verifySentHistory,
  hasOfficeWork,
  queueText,
  saveDraft,
  replies,
  localPreference,
} from "./outbox.js";
import {
  checkOffice,
  mailRequest,
  mailProof,
  officeRetryDelay,
  leaseDelay,
  leasePeer,
  OnlineObservations,
  presencePermissions,
  inboxQueue,
  officeListener,
  officeEndpoints,
  longPollListener,
} from "./office.js";
import { federatedMailbox } from "./mailbox.js";
import { fingerprint, hex, unhex } from "./wire.js";
import {
  GatewayError,
  accountChat,
  saveRemark,
  findRecipient,
  legacyOfficeHints,
  listContacts,
  readGateways,
  suggestionLimit,
  gatewayChallenge,
  desktopProof,
  activeDesktop,
  desktopSelector,
  type Gateway,
} from "./recipient.js";
import { enroll, PairingDeclined } from "./enroll.js";
import { DeviceDatabaseError, deviceId, loadDevice, savedBinding } from "./device.js";

// A scan is untrusted input. Never enroll from navigation alone.
// Only an explicit reload of a chat retains its navigation context.
const reloadChat =
  (
    performance.getEntriesByType("navigation")[0] as
      PerformanceNavigationTiming | undefined
  )?.type === "reload" && ["chat", "details"].includes(history.state?.view);
if (!reloadChat && history.state?.view === "chat")
  history.replaceState(null, "");
if (history.state?.view === "details") history.replaceState(null, "");
if (history.state?.sheet)
  history.replaceState({ view: history.state.view }, "");
// Register before any startup await, including the local passkey gate. Keep
// only the latest tap in this document. No contact data crosses the worker.
const alertFragment = /^#alert=([a-f0-9]{32})$/;
let notification: string | undefined;
let consumeNotification = () => {};
const noticeReads = new Map<string, number>();
let flushNoticeReads = () => {};
function requestNoticeRead(token: string) {
  noticeReads.delete(token);
  noticeReads.set(token, Date.now());
  if (noticeReads.size > 2) noticeReads.delete(noticeReads.keys().next().value!);
  flushNoticeReads();
}
let inferred: { token: string; issuedAt: number } | undefined;
let explicitAt = 0, relocking = false;
function tapped(token: string) {
  explicitAt = Date.now();
  inferred = undefined;
  notification = token;
  consumeNotification();
}
function takeFragment() {
  const token = alertFragment.exec(location.hash)?.[1];
  if (!token) return false;
  history.replaceState(history.state, "", location.pathname + location.search);
  tapped(token);
  return true;
}
let scan = takeFragment() ? "" : location.hash;
window.addEventListener("hashchange", takeFragment);
navigator.serviceWorker?.addEventListener("message", (event) => {
  if (!event.source || event.source !== navigator.serviceWorker.controller ||
      typeof event.data?.token !== "string" || !/^[a-f0-9]{32}$/.test(event.data.token))
    return;
  if (event.data.type === "inbox-notice") requestNoticeRead(event.data.token);
  else if (event.data.type === "open-notification") tapped(event.data.token);
});
watchNoticeWake((hint) => {
  if (hint.issuedAt <= explicitAt || notification) return;
  inferred = hint;
  consumeNotification();
}, () => relocking, requestNoticeRead);

if (scan) history.replaceState(null, "", location.pathname + location.search);

// A pending render-blocking sheet can freeze WebKit's first frame, including
// the repair link. Start fetching in HTML and wait only for the two UI sheets.
const styles = Array.from(
  document.querySelectorAll<HTMLLinkElement>(
    'link[rel="stylesheet"][media="not all"]',
  ),
);
await Promise.all(
  styles.map(async (link) => {
    if (!link.sheet && document.readyState !== "complete") {
      await new Promise<void>((resolve) => {
        function settled() {
          link.removeEventListener("load", settled);
          link.removeEventListener("error", settled);
          window.removeEventListener("load", settled);
          resolve();
        }
        // A failure may have happened before this module was evaluated.
        window.addEventListener("load", settled);
        link.addEventListener("load", settled);
        link.addEventListener("error", settled);
      });
    }
    // Even a failed request can create a sheet. Both same-origin UI
    // sheets must have readable rules before we uncover the controls.
    try {
      if (link.sheet?.cssRules.length) return;
    } catch {
      // A network error can leave an inaccessible placeholder sheet.
    }
    throw Error("Phone styles unavailable");
  }),
);
for (const link of styles) link.media = "all";

async function scannedInvitation(fragment: string) {
  if (fragment.length > 2048) throw Error("Invalid desktop invitation");
  if (/^#link=(?:[a-f0-9]+\.){4}http:\/\//.test(fragment))
    throw Error("HTTPS required");
  const fields =
    /^#link=([0-9a-f]{32})\.([0-9a-f]{64})\.([0-9a-f]{64})\.([0-9a-f]{64})\.(https:\/\/[^/?#&]+)(?:&tls=(none|1\.[vu]\.\d{1,12}\.\d{1,12}\.[a-f0-9]{64}))?(?:&ca=([0-9a-f]{64}\.[A-Za-z0-9_-]{400,1024}))?(?:&to=([a-f0-9]{32}))?$/.exec(
      fragment,
    );
  if (!fields || new URL(fields[5]).origin !== fields[5])
    throw Error("Invalid desktop invitation");
  const [, code, account, ed, x, gateway, tls, ca, target] = fields;
  // All incoming links, including camera and paste, share this identity gate.
  // Read the stored binding even if the initial UI restore is still in flight.
  const binding = target && (linked || (await savedBinding()));
  if (
    binding &&
    (gateway !== binding.gateway ||
      account !== hex(binding.certificate.account_ed25519_pub) ||
      ed !== hex(binding.source.ed25519_pub) ||
      x !== hex(binding.source.x25519_pub))
  )
    throw Error("Gateway identity changed");
  if (tls && tls !== "none") {
    const [, , start, end] = tls.split(".");
    if (Number(start) >= Number(end)) throw Error("Invalid desktop invitation");
  }
  return {
    target,
    tls,
    root: await readRoot(ca, gateway),
    scannedAt: Date.now(),
    checkOnly: false,
    invitation: {
      version: 1,
      code,
      gateway,
      account: [...unhex(account, 32)],
      source: {
        ed25519_pub: [...unhex(ed, 32)],
        x25519_pub: [...unhex(x, 32)],
      },
    },
  };
}
function required<T>(value: T | null | undefined): T {
  if (value == null) throw Error("Missing application context");
  return value;
}
function httpStatus(error: unknown) {
  return error && typeof error === "object" && "status" in error
    ? error.status
    : undefined;
}
import type { Contact } from "./recipient.js";
import type { Binding } from "./device.js";
import type { Office } from "./office-request.js";
import type { View } from "./outbox.js";
type Directory = NonNullable<Parameters<typeof directoryExchange>[2]>;
type Draft = Pick<Editor, "text" | "quote" | "revision">;
type Suggestion = Office & { root?: string };
type Recent = Preview &
  Partial<Pick<Reading, "incoming" | "unread">> & {
    anchor?: { id: string; offset: number };
  };
type Recents = Array<[string, Recent]>;
type Endpoint = Office | undefined;
type Scan = Awaited<ReturnType<typeof scannedInvitation>>;
interface Editor {
  name: string;
  peer: Contact;
  generation: number;
  revision?: string;
  dirty?: boolean;
  text?: string;
  quote?: string;
  saved?: string;
  savedQuote?: string;
  pendingRefresh?: boolean;
  refreshing?: boolean;
}
type Preview = { id?: string; text: string; own: boolean; clock: number };
type Reading = {
  key: string;
  last: Preview;
  incoming: (string | undefined)[];
  unread: (string | undefined)[];
};
type HistoryCheck = {
  peer: Contact;
  binding: Binding;
  epoch: number;
  id: string;
  until: number;
  request?: ReturnType<typeof verifySentHistory>;
};
function $(
  id:
    | "verify-network"
    | "privacy-action"
    | "privacy-cancel"
    | "return"
    | "find"
    | "reload-contacts"
    | "compatibility-refresh"
    | "compatibility-dismiss"
    | "settings"
    | "save-nickname"
    | "refresh"
    | "later"
    | "upgrade"
    | "retry-launch"
    | "scan"
    | "install"
    | "all-platforms"
    | "rescan"
    | "clear-search"
    | "recent"
    | "app-lock"
    | "chats-tab"
    | "people-tab"
    | "prefs-tab"
    | "new-chat"
    | "older"
    | "newer"
    | "end-find"
    | "greet"
    | "latest"
    | "deliver"
    | "discard"
    | "send"
    | "quote-message"
    | "copy-message"
    | "cancel-action"
    | "stop-scan"
    | "close"
    | "sync-access"
    | "transit-change"
    | "transit-account"
    | "transit-follow"
    | "setup-offices"
    | "refresh-offices"
    | "verify-all"
    | "use-backup"
    | "deposit"
    | "pull-mail"
    | "grant-info"
    | "history-grant"
    | "copy-grant"
    | "check-update"
    | "apply-update"
    | "repair"
    | "copy-home"
    | "share-home"
    | "relink",
): HTMLElementTagNameMap["button"];
function $(
  id:
    | "nickname"
    | "chat-search"
    | "query"
    | "office-url"
    | "alternate-url"
    | "office-key"
    | "public-address",
): HTMLElementTagNameMap["input"];
function $(
  id: "desktop-address" | "invitation" | "message-text" | "selection" | "grant-data",
): HTMLElementTagNameMap["textarea"];
function $(
  id: "lock-delay" | "language" | "offices",
): HTMLElementTagNameMap["select"];
function $(
  id: "privacy-gate" | "message-actions" | "camera" | "details",
): HTMLElementTagNameMap["dialog"];
function $(
  id:
    | "install-tip"
    | "manual"
    | "transit"
    | "office-settings"
    | "alerts"
    | "manual-office"
    | "desktop-code"
    | "public-link"
    | "device-settings",
): HTMLElementTagNameMap["details"];
function $(
  id: "pair" | "compose" | "office-form",
): HTMLElementTagNameMap["form"];
function $(id: "brand"): HTMLElementTagNameMap["img"];
function $(id: "office-delivery"): HTMLFieldSetElement;
function $(id: string): HTMLElement;
function $(id: string) {
  const node = document.getElementById(id);
  if (!node) throw Error("Missing element " + id);
  return node;
}
const language = $("language");
try {
  const choice = localStorage.getItem("mesh-talk.language");
  if (choice && ["en", "zh-Hans"].includes(choice)) language.value = choice;
} catch {}
const systemLocale = () =>
  navigator.languages?.find((code) => /^(zh|en)(-|$)/i.test(code)) ??
  navigator.language;
let locale = language.value === "system" ? systemLocale() : language.value,
  zh = /^zh/i.test(locale);
const t: Translate = (en, cn) => (zh ? cn : en);
function clearCompatibilityNotice() {
  $("compatibility-note").hidden = true;
}
function showCompatibilityNotice(error: unknown) {
  const reason = error instanceof Error ? error.message : String(error);
  if (
    !/update mesh talk on your computer|compatible client|history paging/i.test(
      reason,
    )
  )
    return;
  $("compatibility-title").textContent = t(
    "Update Mesh Talk on your computer",
    "请更新电脑上的 Mesh Talk",
  );
  $("compatibility-help").textContent = t(
    "The current computer client cannot provide this contact capability yet. Update it, open it once, then refresh contacts.",
    "当前电脑客户端暂不支持此联系人能力。请更新客户端并打开一次，然后刷新联系人。",
  );
  $("compatibility-note").hidden = false;
}
$("compatibility-refresh").onclick = () => {
  clearCompatibilityNotice();
  $("reload-contacts").click();
};
$("compatibility-dismiss").onclick = clearCompatibilityNotice;
const captions = [...document.querySelectorAll<HTMLElement>("[data-zh]")].map(
  (node) => [node, node.textContent ?? ""] as const,
);
const labels = Object.entries({
  dock: "主导航",
  "new-chat": "发起聊天",
  return: "返回",
  settings: "设置",
  "share-app": "分享 Mesh Talk",
  close: "关闭",
  send: "发送",
  refresh: "检查新消息",
  "reload-contacts": "刷新联系人",
  "grant-data": "邮箱授权信息",
  "reply-list": "最近消息",
  "message-text": "消息",
}).map(
  ([id, cn]) => [$(id), $(id).getAttribute("aria-label") ?? "", cn] as const,
);
const placeholders = [
  $("invitation").placeholder,
  $("message-text").placeholder,
];
function applyLanguage() {
  document.documentElement.lang = zh ? "zh-Hans" : "en";
  for (const [node, en] of captions) {
    // Leave populated previews, errors and dynamic actions to their owners.
    if (node.textContent === en || node.textContent === node.dataset.zh)
      node.textContent = t(en, node.dataset.zh ?? en);
  }
  for (const [node, en, cn] of labels)
    node.setAttribute("aria-label", t(en, cn));
  $("invitation").placeholder = t(placeholders[0], "粘贴完整邀请");
  $("message-text").placeholder = t(placeholders[1], "输入消息");
}
applyLanguage();
const localizePairing = installControls($, t);
const dialog = $("details"),
  field = $("message-text"),
  status = $("send-status");
const retry = $("deliver"),
  refresh = $("refresh");
const panel = routePanel(t, locale);
let savedOffices: SavedOffice[] = [];
const endpoints = officeEndpoints(checkOffice, key => {
  if (officeRoute?.key === key) officeRoute = endpoints.resolve(officeRoute);
  backups = backups.map(endpoints.resolve);
  backupOffice = backups[0];
  longPoll.reset();
  updateNodes(false);
  scheduleLease();
});
function configureEndpoints() {
  const pairs = new Map<string, {lan: string; remote: string}>();
  for (const o of savedOffices) {
    if (!o.alternate || !allowedOffice(o)) continue;
    const lan = addressScope(o.url) === "lan" ? o.url : o.alternate;
    const remote = lan === o.url ? o.alternate : o.url;
    if (addressScope(lan) === "lan" && remoteAddress(remote))
      pairs.set(o.key, {lan, remote});
  }
  endpoints.configure(pairs);
  if (officeRoute) officeRoute = endpoints.resolve(officeRoute);
  backups = backups.map(endpoints.resolve);
  backupOffice = backups[0];
}

let restrictions: Awaited<ReturnType<typeof readRestrictions>> = [];
const allowedOffice = (office: Office) => !retiredOffice(office) && !restrictions.some(r => r.key === office.key);
const officeLives = new Map<string, AbortController>();
function activeOffice(office: Office) {
  office = endpoints.resolve(office);
  let life = officeLives.get(office.key);
  if (!life) officeLives.set(office.key, life = new AbortController());
  if (office.lifetimeSignal === life.signal) return office;
  return { ...office, lifetimeSignal: life.signal };
}
function orderedOffices(choices: readonly (Office | undefined)[], preferred?: Office) {
  return rankOffices(choices.filter(o => o && allowedOffice(o)),
    preferred && allowedOffice(preferred) ? preferred : undefined).map(activeOffice);
}
function availableChoice(choice?: OfficeChoice) {
  const routes = filterChoice(choice, allowedOffice);
  // A paused preferred route may still have a verified alternative for this
  // conversation. Keep the desktop preferred when it was the user's route.
  const preferred = routes.office ?? (choice?.office && routes.backup);
  return { ...routes, office: preferred && activeOffice(preferred) };
}
function applyRestrictions(rows: typeof restrictions) {
  restrictions = rows;
  configureEndpoints();
  for (const { key } of rows) {
    officeLives.get(key)?.abort();
    officeLives.delete(key);
    listener.disconnectOffice(key);
    pendingNearby.delete(key);
    nearby.delete(key);
  }
}
function updateNodes(report = true) {
  const peer = screen === "chat" ? recipient : undefined;
  panel.configure(
    linked,
    peer,
    peer && officeRoute,
    peer && backupOffice,
    [...new Map([...savedOffices, ...backups, ...accountOffices]
      .filter(allowedOffice).map(o => [o.key, endpoints.resolve(o)])).values()],
    listener.desktopStates(),
    restrictions.flatMap(r => r.url ? [{ key: r.key, url: r.url }] : []),
    manageOffice,
    new Map(savedOffices.flatMap(o => o.label ? [[o.key, o.label] as const] : [])),
  );
  if (dialog.open && !$("connections").hidden) refreshSetup();
  if (report) listener.report();
}
// One foreground timer owns both reads and recovery. A null step means
// a refusal, invalid proof or other failure requires explicit user action.
const recoveryDelays = [1500, 3000, 6000, 12000];
let recoveryStep: number | null = null;
let notices: ReturnType<typeof notificationSettings> | undefined;
let recipient: Contact | undefined,
  accountEndpoint: Contact | undefined,
  accountOffices: Office[] = [],
  linked: Binding | undefined,
  screen: string,
  timer: number | undefined,
  reading = false,
  sending: { committing: boolean } | undefined,
  officeRoute: Endpoint,
  backups: Office[] = [],
  backupOffice: Endpoint,
  nextProbe = 0,
  routeEpoch = 0,
  delay = 5000;
function rememberSheet(sheet: HTMLDialogElement) {
  history.pushState({ ...history.state, sheet: sheet.id }, "");
  sheet.addEventListener(
    "close",
    () => {
      if (history.state?.sheet === sheet.id) history.back();
    },
    { once: true },
  );
}
const voice = voiceSession(t, rememberSheet);
const tools = chatTools(
  $,
  t,
  field,
  rememberSheet,
  schedulePosition,
  resetEdge,
);
let dayFormat: Intl.DateTimeFormat, timeFormat: Intl.DateTimeFormat;
function dateFormats() {
  dayFormat = new Intl.DateTimeFormat(locale, {
    dateStyle: "medium",
  });
  timeFormat = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
  });
}
dateFormats();
let viewportFrame: number | undefined;
function scheduleViewport() {
  if (!viewportFrame) viewportFrame = requestAnimationFrame(viewport);
}
function viewport() {
  viewportFrame = undefined;
  const viewport = window.visualViewport;
  if (document.hidden) return;
  const focus = document.activeElement;
  const editing = focus instanceof HTMLElement &&
    (focus.isContentEditable ||
      focus.matches("textarea:read-write, input:read-write:not([type=checkbox],[type=radio])")) &&
    !focus.closest("[hidden], [inert]");
  // Home Screen WebKit may replay the keyboard-sized visual viewport after
  // blur. Give sizing back to CSS until an editor actually owns the keyboard.
  const fitWindow = document.documentElement.dataset.standalone === "apple" && !editing;
  if (!fitWindow && (!viewport || viewport.scale !== 1)) return tools.positionActions();
  const messages = $("history");
  const pinned = $("lookup").hidden && !messages.closest("[hidden]") && tools.nearEnd();
  const root = document.documentElement.style;
  const main = required(document.querySelector("main"));
  if (fitWindow || !viewport) {
    root.removeProperty("--visible-height");
    root.removeProperty("--visible-top");
    root.removeProperty("--keyboard-gap");
    main.style.removeProperty("height");
  } else {
    root.setProperty("--visible-height", viewport.height + "px");
    root.setProperty("--visible-top", viewport.offsetTop + "px");
    root.setProperty(
      "--keyboard-gap",
      Math.max(0, innerHeight - viewport.height - viewport.offsetTop) + "px",
    );
    main.style.height = viewport.height + "px";
  }
  if (pinned) messages.scrollTop = messages.scrollHeight;
  tools.update();
  // Resizing and pinning can both move the selected bubble.
  tools.positionActions();
}
window.visualViewport?.addEventListener("resize", scheduleViewport);
window.visualViewport?.addEventListener("scroll", scheduleViewport);
viewport();
window.addEventListener("pageshow", scheduleViewport);
window.addEventListener("resize", scheduleViewport);
document.addEventListener("visibilitychange", scheduleViewport);
document.addEventListener("focusin", scheduleViewport);
document.addEventListener("focusout", scheduleViewport);
const navigation = chatNavigation(
  $("choose"),
  $("dock"),
  $("chat"),
  () =>
    screen === "chat" &&
    !wide.matches &&
    !sending?.committing &&
    $("lookup").hidden &&
    !document.hidden &&
    !document.querySelector("dialog[open]"),
  () => (history.state?.view === "chat" ? history.back() : returnToList()),
);
function resetEdge() {
  navigation.reset();
}
// Root destinations share the verified directory. Switching tabs stays local.
const destinations = [
  ...$("destinations").querySelectorAll<HTMLElement>(":scope > *"),
];
const rootViews = [$("choose"), $("choose"), $("preferences")];
const searches = ["", ""],
  offsets = [0, 0, 0];
let rootIndex = 0;
const wide = matchMedia("(min-width: 900px)");
const main = required(document.querySelector("main"));
const header = required(main.querySelector("header"));
const besideChat = () => screen === "chat" && wide.matches;
const listVisible = () => screen === "choose" || besideChat();

// The tablet keeps one real, searchable directory. Changing width must not
// select a peer, read any history, or restart the current transport.
function arrangePanes() {
  const split = wide.matches && listVisible();
  const side = besideChat();
  main.classList.toggle("split", split);
  $("chat-placeholder").hidden = !split || side;
  $("list-bar").hidden = !side;
  const bar = side ? $("list-bar") : header;
  if ($("new-chat").parentElement !== bar)
    bar.append($("reload-contacts"), $("new-chat"));
  $("dock").hidden = !listVisible();
  $("preferences").hidden = !listVisible() || rootIndex !== 2;
  $("choose").hidden = !listVisible() || rootIndex === 2;
  $("new-chat").hidden = !listVisible() || rootIndex !== 0;
  $("reload-contacts").hidden = !listVisible() || rootIndex !== 1;
  if (side) $("list-title").textContent = destinations[rootIndex].textContent.trim();
}
wide.addEventListener("change", () => {
  resetEdge();
  if (!listVisible() && screen !== "chat") return;
  arrangePanes();
  if (besideChat()) showSidebar();
  else if (screen === "chat") {
    sidebarReady = false;
    visibility.disconnect();
    visibleAccounts.clear();
  }
  scheduleViewport();
});
function selectRoot(index: number, reset = false) {
  if (!listVisible() || $("contacts").inert) return;
  const search = $("chat-search");
  if (reset) {
    searches.fill("");
    offsets.fill(0);
  } else if (index !== rootIndex || !returning) {
    offsets[rootIndex] = rootViews[rootIndex].scrollTop;
    if (rootIndex !== 2) searches[rootIndex] = search.value;
    if (rootIndex === index) offsets[index] = 0;
  }
  rootIndex = index;
  destinations.forEach((button, i) => {
    if (i === index) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  });
  if (!besideChat()) $("title").textContent = destinations[index].textContent.trim();
  arrangePanes();
  $("settings").hidden = !besideChat();
  if (index !== 0) dismissWelcome();
  if (index === 2) {
    void navigator.storage
      ?.estimate?.()
      .then(({ usage, quota }) => {
        const low =
          usage !== undefined &&
          quota &&
          (usage > quota * 0.9 || quota - usage < 16 * 1024 * 1024);
        $("storage-status").hidden = !low;
        if (low)
          $("storage-status").textContent = t(
            "Storage is low. Free space on this device. Keep Mesh Talk site data to preserve your keys.",
            "存储空间不足。请释放设备空间，保留 Mesh Talk 网站数据以免丢失密钥。",
          );
      })
      .catch(() => {});
  } else {
    $("choose").classList.toggle("directory", index === 1);
    orderContacts();
    previewTime($("recent"), recipient);
    search.placeholder =
      index === 1
        ? t("Search contacts", "搜索联系人")
        : t("Search names and previews", "搜索联系人和消息预览");
    search.setAttribute("aria-label", search.placeholder);
    search.value = searches[index];
    tools.filter();
  }
  rootViews[index].scrollTop = offsets[index];
  scheduleViewport();
}
destinations.forEach((button, i) => (button.onclick = () => selectRoot(i)));
$("new-chat").onclick = () => {
  if ($("contacts").inert) return;
  selectRoot(1);
  $("chat-search").value = "";
  tools.filter();
  $("chat-search").focus();
};
$("start-chat").onclick = () => $("new-chat").click();
for (const button of $("preferences").querySelectorAll<HTMLElement>(
  "[data-detail]",
)) {
  button.onclick = () => {
    const target = $(required(button.dataset.detail));
    openDetails(button, target.id);
  };
}
let returning = false,
  returnDevice: string | undefined;
function show(next: string) {
  resetEdge();
  if (next === "link") $("directory-warning").hidden = true;
  if (next !== "chat") ($("older-history") as HTMLDialogElement).close();
  voice.reset();
  returning = screen === "chat" && next === "choose";
  const keepList = (screen === "choose" || besideChat()) && next === "chat" && rootIndex !== 2;
  navigation.remember(keepList ? $("title").textContent : undefined);
  if (keepList) {
    offsets[rootIndex] = $("choose").scrollTop;
    searches[rootIndex] = $("chat-search").value;
    returnDevice = recipient?.device;
  }
  if (screen === "chat" && next !== "chat") {
    longPoll.reset();
    savePosition();
    void flushDraft();
  }

  clearTimeout(timer);
  if (
    next === "chat" &&
    history.state?.view !== "chat" &&
    !history.state?.preferences
  )
    history.pushState({ view: "chat" }, "");
  screen = next;
  if (returning) void recoverAccount();
  if (next === "link") {
    suspendListener();
    dismissWelcome();
  }
  scheduleLease();
  setupPrompt();
  tools.enter(recipient && chatKey(recipient), keepList);
  updateNodes();
  $("link").hidden = next !== "link";
  $("chat").hidden = next !== "chat";
  arrangePanes();
  const chatting = next === "chat";
  $("settings").hidden = next === "choose";
  $("share-app").hidden = next !== "link" || !!linked;
  $("settings").setAttribute(
    "aria-label",
    chatting ? t("More", "更多") : t("Settings", "设置"),
  );
  if (chatting) dismissWelcome();
  if (chatting && !recipient) throw Error("Choose a verified recipient first");
  $("return").hidden = !(chatting || (next === "link" && linked));
  $("brand").hidden = chatting;
  $("avatar").hidden = $("subtitle").hidden = $("find").hidden = !chatting;
  $("title").textContent =
    chatting && recipient
      ? displayName(recipient)
      : next === "choose"
        ? t("Chats", "聊天")
        : "Mesh Talk";
  $("title").dir = "auto";
  required(document.querySelector("main")).dataset.view = next;
  contactView++;
  // A previous view may still be waiting for a gateway response.
  finishDirectoryRead();
  if (!besideChat()) {
    sidebarReady = false;
    visibility.disconnect();
    visibleAccounts.clear();
    selectedRow?.removeAttribute("aria-current");
    selectedRow = undefined;
    $("recent").removeAttribute("data-in-list");
  }
  // The inert back layer retains only the already rendered list. A real
  // return still revalidates the directory and rebuilds current previews.
  if (!keepList || besideChat()) {
    if (!besideChat()) {
      delete $("contact-hint").dataset.state;
      contactList.replaceChildren();
    }
    $("recent-suffix").hidden = true;
    $("recent").hidden = !recipient;
    $("recent").removeAttribute("data-listed");
    $("recent").classList.toggle(
      "draft",
      !!recipient && drafts.has(chatKey(recipient)),
    );
    $("preview").textContent =
      next === "choose" && recipient ? previewFor(recipient) : "";
  }
  if (recipient) {
    const initial = Array.from(recipient.name.trim())[0]?.toUpperCase() || "?";
    const avatars = [$("avatar"), $("empty-avatar")];
    if (!keepList || besideChat()) {
      avatars.push(required($("recent").querySelector<HTMLElement>(".avatar")));
      labelContact(required($("recent").querySelector("strong")), recipient);
    }
    for (const avatar of avatars) {
      avatar.textContent = initial;
      drawAvatar(avatar, recipient);
    }
  }
  $("peer-details").textContent =
    chatting && recipient
      ? recipient.name +
        t(" · Account ", " · 账号 ") +
        recipient.account +
        "\n" +
        t("Device ", "设备 ") +
        recipient.device
      : "";
  $("relink").hidden = !linked || next === "link";
  $("sync-access").hidden = !chatting;
  $("office-settings").hidden = !chatting;
  if (!chatting) $("office-settings").open = false;
  $("recipient-status").textContent = "";
  if (next !== "link") {
    cancelImage();
    manual.open = false;
    scanned = undefined;
    $("link").classList.remove("diagnosing");
    displayScan();
    $("pair-guide").hidden = true;
    $("invitation").value = "";
  }
  if (next === "choose") {
    selectRoot(returning ? rootIndex : 0, !returning);
    if (!returning) returnDevice = undefined;
  }
  returning = false;
  if (chatting) {
    if (besideChat()) showSidebar();
    resize();
    tools.update();
    connection();
    schedule();
  }
}
let presenceTimer: number | undefined;
function connection(presence?: boolean | number) {
  clearTimeout(presenceTimer);
  panel.refresh();
  const now = Date.now();
  const live = recipient && active() ? onlineUntil.get(recipient.account, now) : undefined;
  const direct = presence === true ? now + 10000 : typeof presence === "number" ? presence : 0;
  const remaining = Math.max(direct, live?.until ?? 0) - now;
  const label =
    remaining <= 0 && navigator.onLine && presence === false
      ? t("Offline", "离线")
      : direct > now || (live && !live.slow)
        ? t("Online", "在线")
        : live?.slow
          ? t("Online · slow connection", "在线 · 连接较慢")
          : t("Direct chat", "私聊");
  const subtitle = $("subtitle");
  if (subtitle.textContent !== label) subtitle.textContent = label;
  if (remaining > 0) presenceTimer = setTimeout(connection, remaining);
}

// A connection notice shares the editor's layout. Measure before changing
// its height, and never pull a reader out of search or older messages.
function chatStatus(text: string) {
  if (!text && $("connection-issue").textContent)
    $("connection-issue").textContent = "";
  if (status.textContent === text) return;
  const follow = screen === "chat" && $("lookup").hidden && tools.nearEnd();
  status.textContent = text;
  if (follow) $("history").scrollTop = $("history").scrollHeight;
  if (screen === "chat") tools.update();
}
function chatProblem(error: unknown, queued = false) {
  $("connection-issue").textContent = describe(error, !!officeRoute);
  const code = httpStatus(error);
  if (
    error instanceof Error &&
    /Invalid desktop response|identity changed/.test(error.message)
  )
    return t(
      "Couldn’t verify the response. Check Chat details.",
      "无法验证响应，请查看聊天详情。",
    );
  if (code === 403 || code === 401)
    return t(
      "Access denied. Check permissions in Chat details.",
      "访问被拒绝，请在聊天详情中检查授权。",
    );
  if (code === 429)
    return t("Please wait a minute before retrying.", "请稍等一分钟再试。");
  if (
    error instanceof ConnectionProblem ||
    error instanceof GatewayError ||
    code ||
    (error instanceof Error && error.name === "TimeoutError")
  )
    return queued
      ? t(
          "Message saved. Delivery not confirmed.",
          "消息已保存，尚未确认送达。",
        )
      : t(
          "Couldn’t check new messages. Try again later.",
          "暂时无法检查新消息，请稍后再试。",
        );
  const explanation = $("connection-issue").textContent;
  $("connection-issue").textContent = "";
  return explanation;
}
function gatewayProblem({ path, status }: GatewayError) {
  const sending = path === "/v1/submit" || path === "/v1/account-chat";
  const suffix = " (" + status + ")";
  if (status === 403)
    return (
      t(
        "Check device and contact permissions on your computer.",
        "请在电脑上检查设备授权和联系人权限。",
      ) + suffix
    );
  if (sending || path === "/v1/account-chat") {
    if (status === 503)
      return (
        t(
          "Your computer is busy. Retry in a moment.",
          "电脑正忙，请稍后重试。",
        ) + suffix
      );
    if (status === 502)
      return (
        t(
          "Your computer could not forward the message. Retry shortly.",
          "电脑暂时无法转发消息，请稍后重试。",
        ) + suffix
      );
    if (status === 504)
      return (
        t(
          "Your computer timed out waiting for a response. Try again shortly.",
          "电脑等待响应超时，请稍后重试。",
        ) + suffix
      );
  }
  return (
    t("Your computer couldn’t process this request.", "电脑未能处理请求。") +
    suffix
  );
}

function describe(error: unknown, office = false) {
  showCompatibilityNotice(error);
  if (error instanceof GatewayError) return gatewayProblem(error);
  if (!(error instanceof Error)) return String(error);
  if (office && error.name === "OperationError")
    return t(
      "Couldn’t verify encrypted data. Keep this chat linked and retry sync.",
      "无法验证加密数据。请保留配对，重新同步。",
    );
  const reason = error.message;
  if (
    office &&
    (httpStatus(error) === 403 ||
      reason === "Post office declined the request (403)")
  )
    return t(
      "Ask the office operator to check account and mailbox access (403). Keep your pairing and certificate.",
      "邮局拒绝访问（403）。请联系邮局管理员核对账号和邮箱权限，无需重新配对或安装证书。",
    );
  if (office && reason === "Post office declined the request (429)")
    return t(
      "Too many post office requests. Wait a minute and retry. (429)",
      "邮局请求过于频繁，请等一分钟再试。(429)",
    );
  if (office && (error instanceof TypeError || error.name === "TimeoutError"))
    return t(
      "Cannot reach the post office. Check its address and connection.",
      "无法连接邮局，请检查地址及网络。",
    );
  if (error instanceof TypeError || error.name === "TimeoutError")
    return t(
      "Can't reach your computer. Check its connection and try again.",
      "无法连接电脑，请检查网络及电脑端是否在线。",
    );
  if (!zh && reason === "HTTPS required")
    return "This invitation uses HTTP. Enable HTTPS on the computer and create a new code.";
  if (error instanceof ConnectionProblem)
    return error.status
      ? t("HTTPS responded", "已收到 HTTPS 响应") + " · " + error.status
      : t(
          "Cannot reach the selected node over HTTPS.",
          "无法通过 HTTPS 连接所选节点。",
        );
  if (reason === "Message must contain 1–8192 UTF-8 bytes")
    return t(
      "Shorten your message or remove the quote.",
      "请缩短消息或取消引用。",
    );
  if (!zh) return reason;
  const translations: Record<string, string> = {
    "Retry the saved message first": "发送已暂停，请先重试已保存的消息。",
    "Post-office identity changed": "邮局身份验证失败，请核对签名公钥。",
    "Enter an HTTPS origin for the post office":
      "请输入邮局的 HTTPS 地址，不要包含路径。",
    "Verify the post office first": "请先验证邮局。",
    "HTTPS required": "此邀请使用 HTTP，请先在电脑端配置 HTTPS，再生成二维码。",
    "Gateway identity changed": "电脑身份已变化，请核实后重新配对。",
    "Update Mesh Talk on your computer to load contacts.":
      "请更新电脑上的 Mesh Talk 以加载联系人。",
    "Device unavailable through this gateway":
      "暂时找不到对方。请确认对方在线，然后刷新联系人。",
    "Invalid recipient delivery receipt":
      "无法验证送达回执，消息仍保存在本机。",
    "Invalid reply signature": "回复签名无效，未显示该消息。",
    "Recipient signature verification failed":
      "对方身份验证失败，请在电脑上核实联系人。",
    "Desktop declined pairing. Request a fresh invitation.":
      "电脑已连接，但未接受本次配对。请重新生成邀请并保持配对窗口打开。",
    "Invalid desktop directory": "无法验证电脑与邮局列表，已保留原有设置。",
    "Invalid desktop origin": "同账号电脑的地址无效。",
    "Invalid desktop invitation": "邀请无效，请重新扫描电脑上的二维码。",
  };
  return (
    translations[reason] ||
    (reason.startsWith("Could not reach")
      ? "无法连接电脑，请检查网络、本地网络权限及 HTTPS 证书，然后使用新邀请重试。"
      : reason)
  );
}

const identity = $("device-id");
const pair = $("pair");
const message = $("pair-status");
let deviceReady = false;
try {
  const missing = [];
  if (!globalThis.indexedDB?.open) missing.push("IndexedDB");
  if (!navigator.locks?.request) missing.push("Web Locks");
  if (
    !globalThis.isSecureContext ||
    !globalThis.crypto?.subtle ||
    !globalThis.crypto?.getRandomValues
  )
    missing.push("Web Crypto");
  if (missing.length) {
    message.textContent = t(
      "This browser session blocks " +
      missing.join(" and ") +
      ". Allow site storage and open this page over HTTPS in a recent version of Safari or Chrome. Then reload.",
      "当前浏览器无法使用 " + missing.join("、") + "。请允许网站存储，并用新版 Safari 或 Chrome 通过 HTTPS 重新打开。",
    );
  } else {
    await privacy(t, () => {
      // A tap may be queued while iPadOS resumes a suspended, expired
      // window. Hand it to the new document through the normal launch path.
      relocking = true;
      if (notification) history.replaceState(null, "", "#alert=" + notification);
    });
    notices = notificationSettings(t, () => ({
      binding: linked,
      source: accountEndpoint,
      peer: recipient,
      offices: [...accountOffices, ...backups, ...(officeRoute ? [officeRoute] : [])]
        .filter(o => addressScope(o.url) === "public" && !o.availabilityOnly &&
          !o.notesOnly && !o.participantOnly && !o.transitOnly),
    }), page => {
      detailPage(page);
      $("close").focus({preventScroll:true});
    });
    alerts(t, () => ({
      peer: recipient,
      office:
        orderedOffices(backups, officeRoute).find(
          (o) => addressScope(o.url) === "public",
        ) ?? officeRoute,
    }));
    identity.textContent = await deviceId(await loadDevice());
    deviceReady = true;
  }
} catch (error) {
  if (error instanceof DeviceDatabaseError) {
    message.textContent = error.reason === "blocked"
      ? t("Close other Mesh Talk windows and tabs, then reload here to finish updating.",
          "请关闭其他 Mesh Talk 窗口和标签页，再在此重新加载以完成升级。")
      : error.reason === "newer"
        ? t("This window is running an older version. Close all Mesh Talk windows and reopen online. Keep site data.",
            "此窗口的版本过旧。请关闭所有 Mesh Talk 窗口，联网后重新打开。请保留网站数据。")
        : t("This browser can’t upgrade the saved device. Keep site data and share this code with support.",
            "浏览器无法升级已保存的设备。请保留网站数据，将此代码提供给支持人员。") +
          " (" + error.detail + ")";
  } else {
    message.textContent =
      error instanceof Error && error.name === "NotSupportedError"
        ? t("This browser lacks a required encryption feature. Use a browser with native Ed25519 and X25519 support to link this device.",
            "此浏览器缺少必要的加密功能。请使用支持 Ed25519 和 X25519 的新版浏览器。")
        : t("Device keys unavailable. Check site storage permissions and reload. Do not clear site data.",
            "无法读取设备密钥。请检查网站存储权限后重新加载。请勿清除网站数据。");
  }
}
if (!deviceReady) {
  $("launch").hidden = true;
  $("unsupported").hidden = false;
  $("retry-launch").onclick = () => location.reload();
  $("unsupported").append(message, $("retry-launch"));
  $("link").hidden = false;
  identity.textContent = t("Unavailable", "不可用");
  pair.hidden = true;
  $("pair-intro").hidden = true;
}
prepareOfflineLaunch($, t, deviceReady, canReload);
function canReload(): boolean;
function canReload(prepare: true): boolean | Promise<boolean>;
function canReload(prepare = false) {
  if (prepare && editor?.dirty) return flushDraft().then(() => safe());
  return safe();
  function safe() {
    return (
      !sending &&
      !restoring &&
      (!field.value || (!!editor && !editor.dirty)) &&
      !$("invitation").value &&
      !urlField.readOnly &&
      !urlField.value && !keyField.value &&
      !$("alternate-url").value &&
      !field.hasAttribute("data-saving") &&
      $("quote").hidden &&
      !editor?.dirty &&
      !draftWarning.textContent &&
      !$("camera").open &&
      !scanned &&
      !$("privacy-gate").open
    );
  }
}
let desktops: Gateway[] = [];
const directoryKey = (binding: Binding) =>
  "desktop-gateways/" + hex(binding.certificate.signature);
function desktopRoutes(binding: Binding) {
  return [binding, ...desktops].map((route) => ({
    desktopId: hex(route.source.ed25519_pub),
    scope:
      hex(binding.certificate.signature) + "/" + hex(route.source.x25519_pub),
    url: route.gateway,
    proof: () => desktopProof(route),
  }));
}
let welcomePending = false;
async function bind(binding: Binding, fresh = false) {
  // Use the certified source device for the initial mailbox challenge, even
  // with no conversation selected. Never create a chat or mark it read.
  accountEndpoint = binding.source.x25519_pub
    ? {
        name: "",
        device: await fingerprint(
          "mesh-talk-id-v1",
          Uint8Array.from(binding.source.ed25519_pub),
        ),
        account: await fingerprint(
          "mesh-talk-account-v1",
          Uint8Array.from(binding.certificate.account_ed25519_pub),
        ),
        public: binding.source,
      }
    : undefined;
  const [access, account, list, lastOffice] = await Promise.all([
    readRestrictions(), localPreference<Office[]>(accountOfficeKey(binding)),
    localPreference<Office[]>("office-list"), localPreference<Office>("post-office"),
  ]);
  const legacy = [...(account ?? []), ...(list ?? []), ...(lastOffice ? [lastOffice] : []),
    ...access.flatMap(r => r.url ? [{key:r.key, url:r.url}] : [])].find(retiredOffice);
  applyRestrictions(legacy ? await changeAccess(legacy, "delete") : access);
  accountOffices = (account ?? []).filter(allowedOffice);
  endpoints.configure(new Map());
  savedOffices = (list ?? []).filter(allowedOffice);
  configureEndpoints();
  backups = orderedOffices(accountOffices);
  backupOffice = backups[0];
  directoryRead = undefined;
  gatewayRevision = undefined;
  gatewayRead = undefined;
  gatewayDue = false;
  directoryDue = !navigator.onLine;
  welcomePending = fresh;
  $("network-welcome").hidden = true;
  desktopView = undefined;
  displayedDirectory = undefined;
  onlineUntil.clear();
  setPermissions([]);
  linked = binding;
  void notices?.bind(binding).then(() => {
    if (linked === binding) flushNoticeReads();
  });
  clearTrust();
  nearby.clear();
  pendingNearby.clear();
  baseHints = [];
  baseHintsLoaded = false;
  gatewayCopy = undefined;
  renderHints([]);
  desktops = [];
  const initial = desktops;
  void localPreference<Gateway[]>(directoryKey(binding))
    .then((cached) => {
      if (
        linked !== binding ||
        gatewayRevision ||
        initial !== desktops ||
        !cached?.length
      )
        return;
      desktops = cached;
      scheduleLease();
      updateNodes();
    })
    .catch(() => {});
  $("linked").textContent =
    t("Paired computer · ", "已配对电脑 · ") + binding.gateway;
  show("choose");
}
const readWindowMs = 5000;
let deliveredCopy: { peer: Contact; id?: string } | undefined,
  historyCheck: HistoryCheck | undefined,
  detailsSession = 0;
async function checkSentCopy() {
  const label = $("history-sync");
  const session = ++detailsSession;
  const peer = recipient,
    binding = linked,
    copy = deliveredCopy;
  label.hidden = true;
  if (screen !== "chat" || !peer || !binding || copy?.peer !== peer || !copy.id)
    return;
  const current = () =>
    session === detailsSession &&
    dialog.open &&
    peer === recipient &&
    binding === linked &&
    deliveredCopy?.id === copy.id;
  label.hidden = false;
  label.textContent = t(
    "Checking the last delivered post office message on My PC…",
    "正在检查最近经邮局送达的消息是否已同步到电脑…",
  );
  try {
    if (
      !historyCheck ||
      historyCheck.peer !== peer ||
      historyCheck.id !== copy.id ||
      historyCheck.binding !== binding ||
      historyCheck.epoch !== routeEpoch ||
      historyCheck.until <= performance.now()
    ) {
      // Share an in-flight check. Only a confirmed copy earns a short reuse
      // window. Missing, denied and offline results remain immediately retryable.
      const entry: HistoryCheck = {
        peer,
        binding,
        id: copy.id,
        epoch: routeEpoch,
        until: Infinity,
      };
      entry.request = verifySentHistory(peer, binding, copy.id)
        .then((value) => {
          if (value === "confirmed")
            entry.until = performance.now() + readWindowMs;
          return value;
        })
        .finally(() => {
          if (historyCheck === entry && entry.until === Infinity)
            historyCheck = undefined;
        });
      historyCheck = entry;
    }
    const result = await historyCheck.request;
    if (!current()) return;
    label.textContent =
      result === "confirmed"
        ? t(
            "My PC has the last delivered post office message.",
            "最近经邮局送达的消息已同步到电脑。",
          )
        : result === "disabled"
          ? t("History sync is off on My PC.", "电脑未开启聊天记录同步。")
          : t(
              "The message is missing from recent PC history.",
              "电脑最近的聊天记录中未找到这条消息。",
            );
  } catch (error) {
    if (!current()) return;
    label.textContent =
      httpStatus(error) === 403
        ? t(
            "My PC denied history sync. Check linked devices and contact access.",
            "电脑拒绝同步，请检查已关联设备和联系人权限。",
          )
        : error instanceof ConnectionProblem && !error.status
          ? t(
              "History sync pending. Reconnect to your computer’s Wi-Fi and reopen details.",
              "等待同步。连接电脑所在的 Wi-Fi 后重新打开详情。",
            )
          : t(
              "Couldn’t verify PC history. Reopen details to retry.",
              "无法确认电脑上的记录，重新打开详情可重试。",
            );
  }
}
function dismissWelcome() {
  welcomePending = false;
  $("network-welcome").hidden = true;
}
function networkSummary(hints: Suggestion[]) {
  if (!linked) return;
  const computers = [linked, ...desktops];
  const counts = t(
    computers.length + (computers.length === 1 ? " computer" : " computers") +
      " · " + hints.length + (hints.length === 1 ? " suggested office" : " suggested offices"),
    computers.length + " 台电脑 · " + hints.length + " 个推荐邮局",
  );
  $("welcome-counts").textContent = counts;
  if (!dialog.open) return;
  $("network-counts").textContent = counts;
  $("network-summary").hidden = !hints.length && !desktops.length;
  $("network-addresses").replaceChildren();
  for (const node of [...computers, ...hints]) {
    const row = document.createElement("li");
    const desktop = "gateway" in node;
    const url = desktop ? node.gateway : node.url;
    const kind = desktop
      ? t("Computer", "电脑")
      : {
          public: t("Public office", "公网邮局"),
          lan: t("LAN office", "局域网邮局"),
          local: t("Local office", "本机邮局"),
          unknown: t("Office", "邮局"),
        }[addressScope(url)];
    const address = document.createElement("bdi");
    address.textContent = new URL(url).host;
    row.append(kind + " · ", address, document.createElement("span"));
    $("network-addresses").append(row);
  }
}
$("skip-network").onclick = dismissWelcome;
$("review-network").onclick = () => openDetails($("review-network"));
const trustDownloads: Array<() => void> = [];
let trustRevision = 0;
function clearTrust() {
  trustRevision++;
  $("verify-network").onclick = null;
  $("verify-network").disabled = false;
  $("network-result").hidden = true;
  $("network-result").textContent = "";
  for (const release of trustDownloads.splice(0)) release();
  $("network-addresses").replaceChildren();
  $("network-summary").hidden = true;
  $("network-roots").replaceChildren();
  $("network-trust").hidden = true;
}
async function showTrust() {
  clearTrust();
  if (!linked || screen === "link" || !dialog.open || $("connections").hidden)
    return;
  const revision = trustRevision;
  const current = () => dialog.open && revision === trustRevision;
  const hints: Suggestion[] = shownHints ? JSON.parse(shownHints) : [];
  networkSummary(hints);
  const rows = $("network-addresses").querySelectorAll("span");
  const nodes = [
    ...[linked, ...desktops].map((route: Gateway) => ({
      desktop: true,
      url: route.gateway,
      root: route.root,
      check: () => gatewayChallenge(route, 3000),
    })),
    ...hints.map((hint) => ({
      desktop: false,
      url: hint.url,
      root: hint.root,
      check: () => checkOffice({ ...hint, signal: AbortSignal.timeout(3000) }),
    })),
  ].map((node, index) => ({ ...node, row: rows[index] }));
  const all = $("verify-network");
  const status = $("network-result");
  const canCheck = () =>
    current() &&
    !document.hidden &&
    navigator.onLine &&
    !$("privacy-gate").open;
  async function verify(batch: typeof nodes) {
    if (all.disabled) return t("Already checking…", "正在验证…");
    all.disabled = true;
    status.hidden = true;
    const queue = [...batch];
    let verified = 0;
    for (const node of batch) node.row.textContent = "";
    async function worker() {
      while (canCheck() && queue.length) {
        const node = required(queue.shift());
        let ok = false;
        try {
          // A valid signature proves identity even for a restricted office.
          await node.check();
          ok = true;
        } catch {
          // Browser network errors cannot distinguish TLS trust from reachability.
        }
        if (!canCheck()) return;
        if (ok) verified++;
        node.row.textContent = ok
          ? t("Verified", "已验证")
          : t("Check connection", "请检查连接");
      }
    }
    await Promise.all([worker(), worker()]);
    if (!current()) return "";
    all.disabled = false;
    if (!canCheck())
      return t(
        "Check interrupted. Retry when online.",
        "验证中断，请联网后重试。",
      );
    if (verified) {
      discovery = undefined;
      scheduleLease();
    }
    return (
      t("Verified ", "已验证 ") +
      verified +
      " / " +
      batch.length +
      (verified === batch.length
        ? ""
        : t(
            ". Check Wi-Fi, trust and node availability.",
            "。请检查 Wi-Fi、证书信任和节点是否在线。",
          ))
    );
  }
  all.onclick = async () => {
    required($("network-addresses").closest("details")).open = true;
    const check = verify(nodes);
    status.hidden = false;
    status.textContent = t("Verifying identities…", "正在核对节点身份…");
    const result = await check;
    if (current()) status.textContent = result;
  };
  const groups = new Map<
    string,
    {
      ca: NonNullable<Awaited<ReturnType<typeof readRoot>>>;
      nodes: typeof nodes;
    }
  >();
  for (const node of nodes) {
    if (!current()) return;
    if (!node.root) continue;
    const ca = await readRoot(node.root, node.url).catch(() => undefined);
    if (!ca) continue;
    const group = groups.get(ca.hash) ?? { ca, nodes: [] as typeof nodes };
    group.nodes.push(node);
    groups.set(ca.hash, group);
  }
  if (!current()) return;
  for (const { ca, nodes } of groups.values()) {
    // In chat the office panel also owns access requests for restricted nodes.
    if (
      !welcomePending &&
      screen === "chat" &&
      nodes.length === 1 &&
      !nodes[0].desktop
    )
      continue;
    const hosts = [...new Set(nodes.map((n) => new URL(n.url).host))];
    const panel = document.createElement("div");
    panel.className = "connection-guide office-root";
    $("network-roots").append(panel);
    const release = rootSetup(
      panel,
      ca,
      t,
      () => verify(nodes),
      new URL(nodes[0].url).hostname,
      hosts,
    );
    if (release) trustDownloads.push(release);
  }
  $("network-trust").hidden = !trustDownloads.length;
}
// Only the selected settings pane owns its checks. Opening the chat menu
// must not fetch history, check assets or enumerate connection credentials.
function detailPage(page: string) {
  const linking = page === "link";
  const network = page === "nodes";
  $("chat-info").hidden = page !== "chat";
  $("notifications").hidden = page !== "notifications";
  notices?.show(page);
  $("connections").hidden = !network;
  officeSetup.reset();
  if (network) refreshSetup();
  $("app-updates").hidden = !linking && page !== "app-updates";
  $("desktop-download").hidden = page !== "desktop-download";
  $("desktop-return").hidden = screen !== "link" || !!linked;
  $("desktop-code").open = false;
  const sharing = $("public-link");
  sharing.hidden = !linking && page !== "public-link";
  sharing.querySelector("summary")!.hidden = !linking;
  if (page !== "public-link") sharing.open = false;
  $("device-settings").hidden = !(
    linking ||
    page === "device-settings" ||
    (network && screen === "chat")
  );
  $("details-title").textContent =
    page === "chat"
      ? t("Chat details", "聊天详情")
      : network
        ? t("Connection settings", "连接与诊断")
        : linking
          ? t("Settings", "设置")
          : required($(page).querySelector("summary, h2")).textContent;
  if (page === "chat" && recipient) {
    const icon = $("profile-avatar");
    icon.textContent = $("avatar").textContent;
    drawAvatar(icon, recipient);
    $("profile-name").textContent = recipient.name;
    $("nickname-form").hidden = recipient.remark === undefined;
    $("nickname").value = recipient.remark ?? "";
    $("nickname").placeholder = recipient.name;
    const choices = recipient.noteConflict;
    $("nickname-result").textContent = choices?.length
      ? t("Other edits · Choose a value or type a new one, then save.", "有不同的修改，选择一项或重新输入后保存。") : "";
    for (const value of choices ?? []) {
      const choice = document.createElement("button");
      choice.type = "button";
      choice.textContent = value || t("Clear nickname", "清空备注");
      choice.onclick = () => {
        nickname.value = value;
        $("save-nickname").disabled = false;
      };
      $("nickname-result").append(choice);
    }
    $("save-nickname").disabled = !choices?.length;
  }
  $("transit").open = false;
  $("transit").hidden = !network || !linked || !transitOffice();
  if (network) {
    showRoute();
    panel.refresh();
    if (panel.desktopStale() && !gatewayRead && !gatewayTimer && !directoryRead)
      void refreshGateways().catch(() => {});
    void showTrust();
    void checkSentCopy();
    if (officeRoute && $("office-settings").open) void refreshSuggestions();
  }
  if (!$("app-updates").hidden)
    dialog.dispatchEvent(new Event("check-offline"));
  const target = document.getElementById(page);
  if (target instanceof HTMLDetailsElement) target.open = true;
  dialog.scrollTop = 0;
}
function openDetails(
  opener?: HTMLElement,
  page = screen === "chat" ? "chat" : screen === "link" ? "link" : "nodes",
) {
  if (dialog.open) return;
  resetEdge();
  tools.dismissShortcut();
  clearTimeout(timer);
  opener?.focus({ preventScroll: true });
  longPoll.reset();
  dialog.showModal();
  detailPage(page);
  if (history.state?.view !== "details")
    history.pushState({ view: "details", page }, "");
}
$("settings").onclick = () => openDetails($("settings"));
$("share-app").onclick = () => openDetails($("share-app"), "public-link");
$("get-desktop").onclick = () => openDetails($("get-desktop"), "desktop-download");
$("desktop-ready").onclick = () => {
  dialog.close();
  $("scan").focus();
};
$("chat-find").onclick = () => {
  dialog.close();
  if ($("lookup").hidden) $("find").click();
};
$("chat-connection").onclick = () => {
  detailPage("nodes");
  $("close").focus({ preventScroll: true });
};
// The header is visible while the first device keys are still loading.
$("settings").disabled = false;
$("close").onclick = () => dialog.close();
dialog.onclose = () => {
  officeSetup.reset();
  if (!$("network-welcome").hidden) dismissWelcome();
  clearTrust();
  $("setup-result").hidden = true;
  detailsSession++;
  $("manual-office").open = false;
  $("office-save-status").textContent = "";
  $("office-guide").hidden = true;
  $("transit").open = false;
  stopHintRefresh();
  hideGrant();
  discoverAccountOffices();
  if (history.state?.view === "details") history.back();
  if (directoryDue && !directoryTimer) flushDirectoryChange();
  schedule();
};
window.addEventListener("popstate", () => {
  if (takeFragment()) return;
  resetEdge();
  if (manager.open) { manager.close(); return; }
  // A programmatic sheet close restores the underlying settings entry.
  if (dialog.open && history.state?.view === "details") return;
  if (voice.closeIfOpen()) return;
  if ($("camera").open) {
    $("stop-scan").click();
    return;
  }
  if ($("message-actions").open) {
    tools.closeActions();
    return;
  }
  if (dialog.open) {
    dialog.close();
    return;
  }
  if (
    screen === "chat" &&
    !$("lookup").hidden &&
    history.state?.view !== "chat"
  ) {
    $("end-find").click();
    history.pushState({ view: "chat" }, "");
    return;
  }
  if (
    sending?.committing &&
    screen === "chat" &&
    history.state?.view !== "chat"
  ) {
    history.pushState({ view: "chat" }, "");
    return;
  }
  if (history.state?.view === "details")
    return openDetails(undefined, history.state.page);
  if (!linked || screen === "link") return;
  if (history.state?.view === "chat" && screen === "choose" && recipient)
    $("recent").click();
  else if (screen === "chat" && history.state?.view !== "chat") {
    returnToList();
  }
});
function returnToList() {
  show("choose");
  const snapshot = desktopView;
  if (snapshot && snapshot.projection === listener.projection() && !directoryDue &&
      !directoryRead && !document.hidden && !$("privacy-gate").open) {
    renderDirectory(snapshot.contacts, false, false, false);
    tools.filter();
    restoreContactFocus();
  } else void loadContacts();
}
$("relink").onclick = () => {
  dialog.close();
  message.textContent = "";
  show("link");
};
$("return").onclick = () => {
  if (!$("lookup").hidden) return $("end-find").click();
  if (screen === "link" && recipient) return show("chat");
  if (besideChat()) return history.state?.view === "chat" ? history.back() : returnToList();
  if (screen === "chat") return navigation.leave();
  returnToList();
};
let unopenedRecent: Contact | undefined;
$("recent").onclick = async () => {
  if (sending?.committing) return;
  const target = recipient;
  if (!target) return;
  if (unopenedRecent === target)
    return withRecipientSelection(() => openChat(target, true));
  show("chat");
  if (sending) return;
  clearTimeout(timer);
  try {
    await restoreRetry(target);
    if (screen !== "chat" || recipient !== target || sending) return;
    if (retry.hidden) checkOnOpen();
    else schedule();
  } catch (error) {
    if (recipient === target) chatStatus(describe(error));
  }
};
let scanned: Scan | undefined,
  displayedRoot: Scan["root"] | undefined,
  releaseRoot: (() => void) | undefined;
const manual = $("manual"),
  linkButton = required(pair.querySelector("button"));
function displayScan() {
  $("qr-feedback").hidden = true;
  if (displayedRoot !== scanned?.root) {
    releaseRoot?.();
    displayedRoot = scanned?.root;
    const owner = scanned;
    releaseRoot = rootSetup(
      $("root-setup"),
      displayedRoot,
      t,
      async (action) => {
        if (!owner || owner !== scanned || linkButton.disabled) return "";
        if (owner.checkOnly || (owner.invitation.code && Date.now() - owner.scannedAt < 120000)) {
          pair.requestSubmit();
          return "";
        }
        owner.invitation.code = "";
        linkButton.hidden = true;
        try {
          await gatewayChallenge(owner.invitation);
          if (scanned !== owner) return "";
          action.textContent = t("Scan a new code", "重新扫码");
          action.onclick = () => $("rescan").click();
          $("pair-guide").hidden = true;
          message.textContent = "";
          return t(
            "Computer verified. Scan a fresh code to link. No need to reinstall.",
            "电脑已验证。请重新扫码配对，无需重复安装证书。",
          );
        } catch (error) {
          return describe(error);
        }
      },
    );
  }
  certificateHint($("gateway-certificate"),
    scanned?.tls === "none" && desktopBrowser() ? undefined : scanned?.tls, t);
  required($("pair-intro").querySelector("h1")).textContent =
    linked && scanned?.target
      ? t("Open the selected chat", "打开所选对话")
      : t("Link this device", "连接电脑，开始聊天");
  $("scan-note").hidden = $("scan-host").hidden = !scanned;
  $("scan-note").textContent = scanned?.target
    ? t(
        "Confirm to open the selected chat. The code works once within two minutes.",
        "确认后打开所选对话。二维码仅用一次，两分钟有效。",
      )
    : t(
        "Your chats will open after linking. Keep this one-use code private.",
        "连接后进入聊天。请勿分享一次性二维码。",
      );
  $("scan-guide").hidden = manual.hidden = !!scanned;
  if (scanned) $("install-tip").open = false;
  $("rescan").hidden = !scanned && !$("link").classList.contains("diagnosing");
  if (!$("qr-image").hidden)
    $("rescan").textContent = t("Use a new QR code", "换一个二维码");
  $("link").classList.toggle("confirming", !!scanned);
  linkButton.hidden = !scanned && !manual.open;
  if (linked && scanned?.target)
    linkButton.textContent = t("Open chat", "打开对话");
  else if (!scanned)
    linkButton.textContent = t("Link this device", "连接此设备");
  $("scan-host").textContent = scanned
    ? t("Confirm this is your computer\n", "请确认这是你自己的电脑\n") +
      scanned.invitation.gateway
    : "";
}
manual.ontoggle = () => {
  cancelImage();
  displayScan();
  if (manual.open && !manual.hidden && screen === "link") {
    message.textContent = "";
    $("invitation").focus();
  }
};
$("rescan").onclick = () => {
  if (linkButton.disabled) return;
  scanned = undefined;
  manual.open = false;
  $("invitation").value = "";
  message.textContent = "";
  $("link").classList.remove("diagnosing");
  $("pair-guide").hidden = true;
  displayScan();
  if ($("qr-image").hidden) $("scan").click();
  else {
    $("link").scrollTop = 0;
    $("choose-qr").focus({ preventScroll: true });
  }
};
async function acceptCode(text: string, current: () => boolean) {
  if (text === desktopDownload || hostedHomes.includes(text) ||
      text === new URL("./", location.href).href)
    throw Error(t(
      "This code opens an app page. Scan the private code under Link a device → Mobile & web on your computer.",
      "这是应用链接。请扫描电脑版「关联设备 → 手机与网页」中的私密配对码。",
    ));
  if (text.length > 2304 || !text.startsWith(location.origin + location.pathname + "#link="))
    throw Error("Invalid desktop invitation");
  const next = await scannedInvitation(new URL(text).hash);
  if (!current()) return;
  scanned = next;
  displayScan();
  focusComputer();
}
function focusComputer() {
  $("link").scrollTop = 0;
  $("scan-host").focus({ preventScroll: true });
}
const imageFile = required(document.querySelector<HTMLInputElement>("#qr-file"));
let imageRead: AbortController | undefined;
function cancelImage() {
  imageRead?.abort();
  imageRead = undefined;
}
function canReadImage() {
  return deviceReady && screen === "link" && !scanned && !linkButton.disabled &&
    !$("qr-image").hidden && !$("scan-guide").hidden && !document.hidden &&
    !document.querySelector("dialog[open]") && !manual.open;
}
async function readImage(file: File) {
  if (!canReadImage() || imageRead) return;
  const owner = imageRead = new AbortController();
  const current = () => imageRead === owner && canReadImage();
  const timeout = setTimeout(() => owner.abort(), 5000);
  const retry = t(
    "Choose a clear PNG or JPEG of just the pairing code (up to 4 MB).",
    "请截取清晰完整的配对二维码，使用不超过 4 MB 的 PNG 或 JPEG。",
  );
  message.textContent = "";
  $("qr-feedback").hidden = true;
  $("qr-progress").hidden = false;
  $("qr-image").setAttribute("aria-busy", "true");
  try {
    const code = await readCodeImage(file, owner.signal).catch(() => null);
    if (!current()) return;
    if (!code || owner.signal.aborted) message.textContent = retry;
    else await acceptCode(code, () => current() && !owner.signal.aborted);
  } catch (error) {
    if (current()) message.textContent = describe(error);
  } finally {
    clearTimeout(timeout);
    if (imageRead === owner) {
      if (message.textContent) message.scrollIntoView({ block: "nearest" });
      cancelImage();
    }
    if (!imageRead) {
      $("qr-progress").hidden = true;
      $("qr-image").removeAttribute("aria-busy");
    }
  }
}
$("choose-qr").onclick = () => {
  if (manual.open) manual.open = false;
  if (!imageRead) imageFile.click();
};
imageFile.onchange = () => {
  const file = imageFile.files?.[0];
  imageFile.value = "";
  if (file) void readImage(file);
};
// Only the visible screenshot target consumes a drop. Ignore text, URLs
// and batches. Never follow a dropped URL or request clipboard access.
const drop = $("qr-drop");
drop.ondragover = event => {
  event.preventDefault();
  if (!event.dataTransfer) return;
  const accept = canReadImage() && !imageRead && event.dataTransfer.types.includes("Files");
  event.dataTransfer.dropEffect = accept ? "copy" : "none";
  drop.toggleAttribute("data-drag", accept);
};
drop.ondragleave = event => {
  if (!(event.relatedTarget instanceof Node && drop.contains(event.relatedTarget)))
    drop.removeAttribute("data-drag");
};
drop.ondrop = event => {
  event.preventDefault();
  drop.removeAttribute("data-drag");
  const files = event.dataTransfer?.files;
  if (!canReadImage() || imageRead || !files?.length) return;
  if (files.length !== 1) {
    message.textContent = t("Drop one QR screenshot at a time.", "请一次拖入一张二维码截图。");
    message.scrollIntoView({ block: "nearest" });
    return;
  }
  void readImage(files[0]);
};
document.addEventListener("paste", event => {
  if (!canReadImage()) return;
  const file = event.clipboardData?.files[0];
  if (!file?.type.startsWith("image/")) return;
  event.preventDefault();
  void readImage(file);
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) cancelImage();
});
$("scan").onclick = async () => {
  cancelImage();
  message.textContent = "";
  try {
    $("scan").focus({ preventScroll: true });
    const scanning = scanCode($("camera"), t);
    if ($("camera").open) rememberSheet($("camera"));
    const text = await scanning;
    if (!text || screen !== "link") return;
    await acceptCode(text, () => screen === "link");
  } catch (error) {
    message.textContent = describe(error);
    message.scrollIntoView({ block: "nearest" });
  }
};
pair.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = required(pair.querySelector("button"));
  if (!deviceReady || button.disabled) return;
  const pending = scanned;
  const target = pending?.target;
  if (
    pending && !pending.checkOnly &&
    (!pending.invitation.code || Date.now() - pending.scannedAt >= 120000)
  ) {
    pending.invitation.code = "";
    linkButton.hidden = true;
    message.textContent = desktopBrowser()
      ? t("Code expired. Choose Use a new QR code and keep the new code open on your computer.",
          "配对码已过期。请选择「换一个二维码」，在电脑上生成新码并保持窗口打开。")
      : t("Pairing code expired. Finish setup, then scan a new code from your computer.",
          "配对码已过期。可继续安装证书，完成后请在电脑上生成新码并重新扫描。");
    return;
  }
  if (pending?.checkOnly) {
    // Retain the invitation while testing a fresh nonce. Never submit a code
    // or enroll from a connection test, even when trust has just been fixed.
    button.disabled = $("rescan").disabled = $("return").disabled = true;
    pair.setAttribute("aria-busy", "true");
    message.textContent = t("Checking this browser’s connection…", "正在检测当前浏览器的连接…");
    try {
      await gatewayChallenge(pending.invitation, 8000);
      if (pending !== scanned || screen !== "link") return;
      pending.checkOnly = false;
      const expired = !pending.invitation.code || Date.now() - pending.scannedAt >= 120000;
      if (expired) pending.invitation.code = "";
      displayScan();
      linkButton.hidden = expired;
      if (!expired && !(linked && pending.target))
        linkButton.textContent = t("Link this device", "连接此设备");
      $("link").classList.remove("diagnosing");
      $("pair-guide").hidden = true;
      $("scan-note").hidden = false;
      $("scan-note").textContent = expired
        ? t("Computer verified. The code expired. Use a new QR code. Your certificate is working.",
            "电脑身份已验证，证书可用。配对码已过期，请换一个二维码。")
        : t("Computer verified. Confirm below to link this browser.",
            "电脑身份已验证。请确认连接此浏览器。");
      message.textContent = "";
      $("link").scrollTop = 0;
    } catch (error) {
      if (pending !== scanned || screen !== "link") return;
      if (error instanceof ConnectionProblem && error.status) {
        connectionGuide($("pair-guide"), error, t, !!pending.root);
        message.textContent = t("The computer responded. Check its settings.", "已连通电脑，请检查桌面端设置。");
      } else {
        if (error instanceof ConnectionProblem)
          desktopConnectionGuide($("pair-guide"), error.origin, t, !!pending.root);
        message.textContent = error instanceof ConnectionProblem
          ? t("Still unable to connect. Check the steps below.", "仍未连通，请按下方提示排查。")
          : describe(error);
      }
    } finally {
      button.disabled = $("rescan").disabled = $("return").disabled = false;
      pair.removeAttribute("aria-busy");
    }
    return;
  }
  $("pair-guide").hidden = true;
  $("link").classList.remove("diagnosing");
  linkButton.textContent = t("Link this device", "连接此设备");
  const invitation = scanned
    ? JSON.stringify(scanned.invitation)
    : $("invitation").value.trim();
  scanned = undefined;
  $("invitation").value = "";
  button.disabled = $("rescan").disabled = $("return").disabled = true;
  pair.setAttribute("aria-busy", "true");
  message.textContent = t("Verifying invitation…", "正在验证邀请…");
  try {
    if (invitation.startsWith("https://")) {
      const url = new URL(invitation);
      if (url.origin !== location.origin || url.pathname !== location.pathname)
        throw Error("Invalid desktop invitation");
      scanned = await scannedInvitation(url.hash);
      displayScan();
      focusComputer();
      message.textContent = "";
      return;
    }
    message.textContent = t(
      "Checking HTTPS and computer identity…",
      "正在检查 HTTPS 和电脑身份…",
    );
    await enroll(invitation, () => {
      message.textContent = t(
        "Computer verified. Linking…",
        "电脑身份已验证，正在连接…",
      );
    });
    displayScan();
    message.textContent = "";
    await bind(required(await savedBinding()), true);
    await localPreference(hintKey() + "/automatic", true).catch(() => {});
    if (target) {
      await selectRecipient(target);
      if (screen === "chat") refreshNetworkDirectory();
      else await loadContacts();
    } else await loadContacts();
  } catch (error) {
    if (error instanceof ConnectionProblem) {
      scanned = pending;
      displayScan();
      if (scanned) linkButton.textContent = t("Retry connection", "重试连接");
      $("link").classList.add("diagnosing");
      $("rescan").hidden = false;
      if (scanned && !error.status && desktopBrowser() &&
          desktopConnectionGuide($("pair-guide"), error.origin, t, !!scanned.root)) {
        scanned.checkOnly = true;
        linkButton.textContent = t("Test connection", "检测连接");
        message.textContent = t(
          "This browser couldn’t reach the computer. Testing won’t use your pairing code.",
          "当前浏览器未连通电脑。检测连接不会使用配对码。",
        );
        $("link").scrollTop = 0;
        return;
      }
      message.textContent = error.status
        ? t("Pairing paused.", "暂时无法连接。")
        : t(
            "Could not reach the desktop gateway over HTTPS. Check the steps below.",
            "HTTPS 连接失败，请检查以下设置。",
          );
      connectionGuide($("pair-guide"), error, t, !!scanned?.root);
      if (scanned?.root && !error.status) {
        required($("root-setup").querySelector("details")).open = true;
        const more = document.createElement("details");
        const summary = document.createElement("summary");
        summary.textContent = t("Still unable to connect?", "仍然无法连接？");
        more.append(summary, ...$("pair-guide").childNodes);
        $("pair-guide").append(more);
      }
      if (scanned && !scanned.root) {
        const hint = document.createElement("p");
        hint.textContent = t(
          "If two minutes have passed, generate a new code on the computer and scan it again.",
          "如果已超过两分钟，请在电脑重新生成二维码并扫码。",
        );
        $("pair-guide").append(hint);
      }
      $("link").scrollTop = 0;
      return;
    }
    displayScan();
    if (pending && error instanceof PairingDeclined && !manual.open) {
      message.textContent = "";
      $("qr-feedback").hidden = false;
      $("link").scrollTop = 0;
      $($("qr-image").hidden ? "scan" : "choose-qr").focus({ preventScroll: true });
      return;
    }
    message.textContent =
      t("Pairing failed. ", "连接失败。") +
      (error instanceof SyntaxError || error instanceof TypeError
        ? t(
            "Paste the full invitation from /pwa-invite.",
            "请粘贴 /pwa-invite 生成的完整邀请。",
          )
        : describe(error));
  } finally {
    button.disabled = $("rescan").disabled = $("return").disabled = false;
    pair.removeAttribute("aria-busy");
    if (screen === "link" && message.textContent)
      message.scrollIntoView({ block: "nearest" });
  }
});
required(pair.querySelector("button")).disabled = !deviceReady;
function avatarTone(peer: Contact) {
  return String(peer.account.charCodeAt(0) % 4);
}
let contactView = 0;
const contactPeers = new WeakMap<Element, Contact>();
const contactList = $("contacts"),
  reloadContacts = $("reload-contacts");
// Keep the last opened chat as a shortcut. Only reorder the other rows
// when the local view changes, never on every search keystroke.
function orderContacts() {
  if (contactList.childElementCount < 2) return;
  const directory = $("choose").classList.contains("directory");
  const names = directory
    ? new Intl.Collator(locale, { numeric: true, sensitivity: "base" })
    : null;
  const rows = Array.from(
    contactList.querySelectorAll<HTMLElement>(":scope > *"),
  );
  rows.sort((left, right) => {
    const a = required(contactPeers.get(left)),
      b = required(contactPeers.get(right));
    return names
      ? names.compare(displayName(a).trim(), displayName(b).trim())
      : (recents.get(chatKey(b))?.clock ?? 0) -
          (recents.get(chatKey(a))?.clock ?? 0);
  });
  if (rows.some((row, i) => contactList.children[i] !== row))
    contactList.replaceChildren(...rows);
}
function finishDirectoryRead() {
  reloadContacts.disabled = contactList.inert;
  reloadContacts.removeAttribute("aria-busy");
  reloadContacts.removeAttribute("data-automatic");
  contactList.removeAttribute("aria-busy");
}
reloadContacts.onclick = () => loadContacts(false, undefined, true);
$("directory-retry").onclick = () => reloadContacts.click();
function directoryFailureHint(unreachable: boolean) {
  return unreachable
    ? t("Paired. Contacts will load when your computer reconnects.",
        "配对已保存，电脑恢复连接后会自动加载联系人。")
    : t("Paired, but contacts couldn’t load.", "配对已保存，暂时无法加载联系人。");
}
// Never store live presence in contact snapshots. One deadline for the
// visible list clears every expired observation without polling contacts.
const onlineUntil = new OnlineObservations();
type Permission = NonNullable<Contact["availability"]>;
let permissions: ReadonlyMap<string, Permission | undefined> = new Map();
const visibleAccounts = new Set<string>();
const visibility = new IntersectionObserver(entries => {
  for (const entry of entries) {
    const peer = contactPeers.get(entry.target);
    if (!peer || !entry.target.isConnected) continue;
    if (entry.isIntersecting) visibleAccounts.add(peer.account);
    else visibleAccounts.delete(peer.account);
  }
},{rootMargin:"120px"});
function setPermissions(contacts: Contact[]) {
  permissions = presencePermissions(permissions, contacts);
  onlineUntil.forgetMissing(permissions);
}
function presenceInterests() {
  const selected = new Map<string,Permission | undefined>();
  const add = (id:string) => {
    const permission = permissions.get(id);
    if (permissions.has(id) && selected.size < 64) selected.set(id,permission);
  };
  if (recipient) add(recipient.account);
  for (const id of visibleAccounts) add(id);
  for (const id of permissions.keys()) {
    if (selected.size === 64) break;
    add(id);
  }
  return selected;
}
let expiry: number | undefined;
function showOnline() {
  clearTimeout(expiry);
  const now = Date.now();
  // Suspending a page stops renewals and timers. On a short return keep
  // only observations still valid at their original absolute deadline.
  if (!navigator.onLine || $("privacy-gate").open) onlineUntil.clear();
  if (document.hidden) return;
  const next = onlineUntil.nextChange(now);
  if (!listVisible()) return;
  for (const row of [
    $("recent"),
    ...contactList.querySelectorAll<HTMLElement>(":scope > *"),
  ]) {
    const peer = row === $("recent") ? recipient : contactPeers.get(row);
    const icon = row.querySelector(".avatar");
    if (!icon) continue;
    const state = peer && onlineUntil.get(peer.account, now);
    icon.classList.toggle("online", !!state);
    if (state) {
      const label = state.slow
        ? t("Online · slow connection", "在线 · 连接较慢")
        : t("Online", "在线");
      if (row.getAttribute("aria-description") !== label)
        row.setAttribute("aria-description", label);
    } else row.removeAttribute("aria-description");
  }
  if (Number.isFinite(next)) expiry = setTimeout(showOnline, Math.max(1, next - now));
}
function observe(account: string, until: number, routed = false) {
  onlineUntil.observe(account, until, routed);
}
let onlineFrame: number | undefined;
function scheduleOnline() {
  if (onlineFrame !== undefined || !listVisible()) return;
  onlineFrame = requestAnimationFrame(() => {
    onlineFrame = undefined;
    showOnline();
  });
}
window.addEventListener("offline", showOnline);
document.addEventListener("visibilitychange", showOnline);
function drawAvatar(element: HTMLElement, peer: Contact) {
  element.dataset.tone = avatarTone(peer);
  if (!peer.avatar) return;
  const image = document.createElement("img");
  image.alt = "";
  image.onerror = () => image.remove();
  image.src = peer.avatar;
  element.append(image);
}
function approvedDirectoryNodes() {
  return orderedOffices(backups, officeRoute).filter((o) => o.presence);
}
function directoryNodes() {
  // Keep periodic presence and directory copies within the existing fanout.
  const nodes = approvedDirectoryNodes();
  if (nodes.length <= 8) return nodes;
  const pinned = officeRoute?.presence ? nodes.splice(0, 1) : [];
  return [...pinned, ...listener.rank(nodes)].slice(0, 8);
}
let linkGeneration = 0;
let lease: { owner: Binding; target: Contact; routes: string; timer?: number } | undefined;
function stopLease() {
  clearTimeout(lease?.timer);
  lease = undefined;
}
function scheduleLease() {
  const generation = ++linkGeneration;
  const peer = recipient ?? accountEndpoint;
  const owner = linked;
  const foreground = () =>
    owner === linked && !document.hidden && navigator.onLine &&
    !$("privacy-gate").open && screen !== "link";
  if (!owner || !foreground()) return stopLease();
  if (!peer) {
    stopLease();
    listener.sync(desktopRoutes(owner));
    return;
  }
  // Chat watches follow selection. The renewal clock belongs to the
  // authorized mailbox and offices, independently of the selected view.
  void maintainLinks(peer, owner, () => foreground() && generation === linkGeneration &&
    peer === (recipient ?? accountEndpoint)).catch(() => {});
  const nodes = directoryNodes().map(o => ({
    ...o,
    participantOnly: accountOffices.some(route => route.presence && route.key === o.key &&
      endpoints.resolve(route).url === o.url) ? true as const : undefined,
  }));
  if (!nodes.length) return stopLease();
  const target = leasePeer(
    peer, accountEndpoint, nodes,
    screen === "chat" ? { via: officeRoute, inRoster: permissions.has(peer.account) } : undefined,
  );
  const routes = JSON.stringify(nodes.map(o => [o.key, o.url, o.participantOnly]).sort());
  if (lease?.owner === owner && lease.target === target && lease.routes === routes) return;
  stopLease();
  const turn: NonNullable<typeof lease> = { owner, target, routes };
  lease = turn;
  const ready = () => lease === turn && foreground();
  const tick = async () => {
    if (!ready()) return;
    const started = performance.now();
    const grants = permissions;
    const available = nodes.filter(o => !officeRetryDelay(o));
    if (available.length)
      await renewPhone(
        available.map(office => ({
          ...office,
          routeHint(mailbox, forwarding, until, peerRouteMs) {
            if (!ready() || grants !== permissions || !allowedOffice(office)) return;
            listener.routeHint(office, mailbox, forwarding, target === recipient ? until : undefined,
              target === recipient ? peerRouteMs : undefined);
          },
        })),
        target,
        () => {
          if (grants !== permissions || !ready()) throw new DOMException("Inactive", "AbortError");
        },
        (until) => {
          if (!ready() || grants !== permissions || target !== recipient) return;
          observe(target.account, until);
          showOnline();
          if (active() && officeRoute) connection(until);
        },
        presenceInterests(),
        (account, until, routed) => {
          if (grants !== permissions || !ready()) return;
          observe(account, until, routed);
          scheduleOnline();
          if (active() && recipient?.account === account) connection(until);
        },
      ).catch(() => {});
    if (ready())
      turn.timer = setTimeout(tick, leaseDelay(performance.now() - started));
  };
  turn.timer = setTimeout(tick, 250);
}
window.addEventListener("pageshow", scheduleLease);
window.addEventListener("online", scheduleLease);
document.addEventListener("visibilitychange", scheduleLease);
// Reuse the signed roster without replacing contact rows, changing the
// current chat or interrupting a draft when a desktop reconnects.
let directoryRead: object | undefined;
// This projection belongs to one continuous, authenticated desktop
// subscription. It cannot be restored from an office or a disk snapshot.
let desktopView: { projection: object; contacts: Contact[]; online: Set<string> } | undefined;
let directoryDue = false;
// A directory change may arrive while a sheet or the privacy gate is open.
// Reuse the foreground reader without replacing a draft or starting a poll.
function flushDirectoryChange() {
  if (
    !directoryDue ||
    !linked ||
    document.hidden ||
    dialog.open ||
    $("privacy-gate").open ||
    !navigator.onLine
  )
    return;
  if (active() && !directoryRead) {
    directoryDue = false;
    refreshNetworkDirectory();
  } else if (screen === "choose" && !reloadContacts.disabled) {
    directoryDue = false;
    void loadContacts(true);
  }
}
function refreshNetworkDirectory() {
  if (!linked || directoryRead || !active()) return;
  const binding = linked;
  const run = (directoryRead = {});
  const view = contactView;
  const guard = () => {
    if (
      run !== directoryRead ||
      linked !== binding ||
      view !== contactView ||
      !active()
    )
      throw new DOMException("Inactive", "AbortError");
  };
  void directoryForRefresh<Directory>(
    "directory/" + hex(binding.certificate.signature),
  )
    .then(async (local) => {
      try {
        await syncDirectory(binding, local, guard, refreshChatProfile);
      } catch (error) {
        guard();
        if (local && !local.denied && temporaryFailure(error)) {
          const projected = await phoneNotes(binding, local, false, guard);
          guard();
          refreshChatProfile(projected);
        } else if (local && !local.denied && directoryProofFailed(error)) {
          // Keep the warning with the directory, outside the conversation.
          $("directory-warning").hidden = false;
        }
      }
    })
    .catch(() => {})
    .finally(() => {
      if (directoryRead !== run) return;
      directoryRead = undefined;
      if (directoryDue && !directoryTimer && active()) {
        directoryDue = false;
        refreshNetworkDirectory();
      }
    });
}
function refreshChatProfile(contacts: Contact[]) {
  displayedDirectory = { contacts, cached: true, fromOffice: false };
  if (besideChat()) renderDirectory(contacts, true, false, true);
  const current = contacts.find(
    (p) => p.account === recipient?.account && p.device === recipient?.device,
  );
  if (!recipient || !current) return;
  recipient.noteConflict = current.noteConflict;
  // Keep the session, recipient keys, scroll position and draft intact.
  const sameAvatar =
    current.avatarRevision === recipient.avatarRevision &&
    current.avatar === recipient.avatar;
  if (
    sameAvatar &&
    current.name === recipient.name &&
    current.remark === recipient.remark
  )
    return;
  recipient.remark = current.remark;
  recipient.name = current.name;
  $("title").textContent = displayName(current);
  $("peer-details").textContent =
    current.name +
    t(" · Account ", " · 账号 ") +
    current.account +
    "\n" +
    t("Device ", "设备 ") +
    current.device;
  if (
    current.avatarRevision &&
    BigInt(current.avatarRevision) >= BigInt(recipient.avatarRevision ?? -1)
  ) {
    Object.assign(recipient, {
      avatar: current.avatar,
      avatarRevision: current.avatarRevision,
    });
  }
  for (const icon of [$("avatar"), $("empty-avatar")]) {
    icon.textContent = Array.from(current.name.trim())[0]?.toUpperCase() || "?";
    drawAvatar(icon, recipient);
  }
}
function directoryProofFailed(error: unknown) {
  return error instanceof Error && [
    "Gateway identity changed",
    "Paired account changed",
    "Desktop changed during directory refresh",
    "Recipient identity mismatch",
    "Recipient signature verification failed",
    "Invalid desktop directory",
    "Incomplete desktop directory",
    "Invalid desktop origin",
    "Invalid desktop response",
  ].includes(error.message);
}
function temporaryFailure(error: unknown) {
  const status = httpStatus(error);
  return (error instanceof ConnectionProblem && !status) || status === 408 ||
    status === 429 || (typeof status === "number" && status >= 500);
}
async function phoneNotes(binding: Binding, local: Directory, direct: boolean, guard: () => void, manual = false) {
  if (local.denied || !local.noteLinks?.length) return local.contacts;
  const offices = directoryNodes().filter(node =>
    accountOffices.some(route => route.key === node.key && route.url === node.url));
  return syncNotes(binding,local.noteLinks,offices,local.contacts,direct,guard,!manual).catch(() => local.contacts);
}
async function syncDirectory(
  binding: Binding,
  local: Directory | undefined,
  guard: () => void,
  onChatRefresh?: (contacts: Contact[]) => void,
  manual = false,
) {
  guard();
  const key = "directory/" + hex(binding.certificate.signature);
  const previous = local?.contacts ?? [];
  const online = new Set<string>();
  const projection = listener.projection();
  let source: string | undefined;
  let discovered: Gateway[] = [],
    offices: unknown[] = [];
  let noteLinks: NoteLink[] | undefined;
  const reportDesktop = panel.desktopRead();
  const contacts = await listContacts(
    previous,
    online,
    (routes, hints, gateway) => {
      source = gateway;
      offices = hints;
      discovered = routes;
    },
    { owner: binding, guard, availability: approvedDirectoryNodes().length > 0, onLinks: (links) => { noteLinks = links; } },
  ).catch(async (error) => {
    guard();
    desktopView = undefined;
    if ([401, 403].includes(Number(httpStatus(error)))) {
      displayedDirectory = undefined;
      setPermissions([]);
      notices?.denied();
      onlineUntil.clear();
      if (besideChat()) {
        sidebarReady = false;
        selectedRow = undefined;
        visibility.disconnect();
        visibleAccounts.clear();
        contactList.replaceChildren();
        $("recent").removeAttribute("data-listed");
        $("contact-hint").dataset.state = "failed";
        delete $("contact-hint").dataset.unreachable;
        $("contact-hint").textContent = describe(error);
        tools.filter();
      }
      if (local?.denied) throw error;
      // Keep the encrypted snapshot for repair, but prevent offline or office
      // restore until a current desktop authorizes a complete refresh.
      await localPreference(key, {
        revision: local?.revision ?? 0,
        contacts: previous,
        denied: true,
      });
    }
    throw error;
  });
  guard();
  const answered = activeDesktop(binding);
  if (source === hex(answered.source.ed25519_pub)) reportDesktop(answered.gateway);
  if (!gatewayRevision)
    await applyDirectory(binding, discovered, offices, guard);
  guard();
  for (const id of online) observe(id, Date.now() + 10000);
  if (!local || local.denied || JSON.stringify(local.noteLinks) !== JSON.stringify(noteLinks) || JSON.stringify(local.contacts) !== JSON.stringify(contacts)) {
    local = {
      revision: Math.max(Date.now(), (local?.revision ?? 0) + 1),
      noteLinks,
      contacts,
    };
    await localPreference(key, local);
    guard();
    refreshInbox(previous, contacts);
  }
  guard();
  if (onChatRefresh) {
    setPermissions(contacts);
    notices?.directory(contacts);
    flushNoticeReads();
  }
  onChatRefresh?.(contacts);
  if (!onChatRefresh || local.contacts === contacts) {
    const replication = directoryExchange(
      directoryNodes(),
      recipient ?? accountEndpoint,
      local,
      guard,
      !manual,
    ).catch(() => {});
    if (onChatRefresh) await replication;
  }
  const projected = await phoneNotes(binding,local,true,guard,manual);
  guard();
  desktopView = projection && projection === listener.projection() && source === listener.desktopId()
    ? { projection, contacts: projected, online }
    : undefined;
  if (projected !== contacts) onChatRefresh?.(projected);
  $("directory-warning").hidden = true;
  return projected;
}
async function applyDirectory(
  binding: Binding,
  discovered: Gateway[],
  offices: unknown[],
  guard: () => void,
) {
  guard();
  const candidates = new Map<string, Gateway>();
  const original = hex(binding.source.ed25519_pub);
  // The original desktop owns the current sibling set. An isolated
  // standby can add routes but cannot retire the other desktops.
  const primary =
    discovered[0]?.gateway === binding.gateway &&
    hex(discovered[0].source.ed25519_pub) === original;
  for (const route of primary ? discovered : [...discovered, ...desktops]) {
    const id = hex(route.source.ed25519_pub);
    if (
      id === original ||
      candidates.has(id) ||
      route.gateway === binding.gateway
    )
      continue;
    // Sibling discovery must not opt a phone into public networking.
    if (
      addressScope(route.gateway) !== "lan" &&
      addressScope(route.gateway) !== "local"
    )
      continue;
    candidates.set(id, route);
    if (candidates.size === 63) break;
  }
  const next = [...candidates.values()].sort((a, b) =>
    hex(a.source.ed25519_pub).localeCompare(hex(b.source.ed25519_pub)),
  );
  const desktopsChanged = JSON.stringify(next) !== JSON.stringify(desktops);
  if (desktopsChanged) {
    desktops = next;
    scheduleLease();
    updateNodes();
    await localPreference(directoryKey(binding), next);
    guard();
  }

  const priorHints = shownHints;
  await updateHints(offices);
  guard();
  if (
    welcomePending &&
    screen === "choose" &&
    rootIndex === 0 &&
    !dialog.open &&
    (desktops.length || offices.length)
  ) {
    networkSummary(JSON.parse(shownHints ?? "[]"));
    $("network-welcome").hidden = false;
  }
  // An unchanged background snapshot must not cancel an active trust check.
  if (desktopsChanged && dialog.open && priorHints === shownHints)
    void showTrust();
}
// An unchanged snapshot may move from offline to live without replacing rows.
let cachedSelection = false;
let displayedDirectory: { contacts: Contact[]; cached: boolean; fromOffice: boolean } | undefined;
let selectedRow: HTMLElement | undefined;
let sidebarReady = false;
function showSidebar() {
  const snapshot = displayedDirectory;
  if (snapshot && !sidebarReady) {
    renderDirectory(snapshot.contacts, snapshot.cached, snapshot.fromOffice, false);
  } else {
    markSidebarSelection();
  }
}
function markSidebarSelection() {
  if (!besideChat()) return;
  selectedRow?.removeAttribute("aria-current");
  selectedRow = Array.from(contactList.querySelectorAll<HTMLElement>(":scope > button"))
    .find((row) => {
      const peer = contactPeers.get(row);
      return peer && recipient && chatKey(peer) === chatKey(recipient);
    });
  $("recent").toggleAttribute("data-in-list", !!selectedRow);
  $("recent").toggleAttribute("data-listed", !!selectedRow);
  if (recipient) {
    selectedRow ??= $("recent");
    updatePreview(selectedRow, recipient);
    selectedRow.setAttribute("aria-current", "true");
  }
  tools.filter();
}
function renderDirectory(
  contacts: Contact[],
  cached: boolean,
  fromOffice: boolean,
  quiet: boolean,
) {
  displayedDirectory = { contacts, cached, fromOffice };
  sidebarReady = besideChat();
  setPermissions(contacts);
  notices?.directory(contacts);
  flushNoticeReads();
  const hint = $("contact-hint");
  const current = contacts.find((p) => p.account === recipient?.account);
  const recent = $("recent");
  const listed = !!current && current.device === recipient?.device;
  // A recent conversation can outlive its directory row. A different
  // certified device for that account must keep its own keys and history.
  const peers = besideChat() ? contacts : contacts.filter((peer) => !listed || peer !== current);
  function describeDirectory() {
    cachedSelection = cached;
    hint.dataset.cached = String(cached);
    hint.dataset.office = String(fromOffice);
    hint.dataset.state = contacts.length ? "ready" : "empty";
    delete hint.dataset.unreachable;
    hint.classList.toggle("directory-label", !!peers.length);
    hint.textContent = peers.length
      ? t("Start a chat", "发起聊天")
      : recipient && contacts.length
        ? ""
        : t(
            "No contacts available. Keep your computer and a contact online, then refresh.",
            "暂无可用联系人。请保持电脑和对方在线，然后点刷新。",
          );
  }
  if (
    quiet &&
    (besideChat() || recent.hasAttribute("data-listed") === listed) &&
    contactList.childElementCount === peers.length
  ) {
    const byAccount = new Map(contacts.map((peer) => [peer.account, peer]));
    const same = (peer?: Contact) => {
      const next = peer && byAccount.get(peer.account);
      return (
        !!peer &&
        !!next &&
        peer.device === next.device &&
        peer.name === next.name &&
        JSON.stringify(peer.noteConflict) === JSON.stringify(next.noteConflict) &&
        peer.remark === next.remark &&
        peer.avatarRevision === next.avatarRevision &&
        peer.avatar === next.avatar &&
        hex(peer.public.x25519_pub) === hex(next.public.x25519_pub)
      );
    };
    if (
      (besideChat() || !listed || same(recipient)) &&
      [...contactList.children].every((row) => same(contactPeers.get(row)))
    ) {
      if (
        cachedSelection !== cached ||
        hint.dataset.office !== String(fromOffice) ||
        !hint.dataset.state
      )
        describeDirectory();
      markSidebarSelection();
      showOnline();
      return;
    }
  }
  describeDirectory();
  recent.toggleAttribute("data-listed", listed);
  if (recipient && current) recipient.noteConflict = current.noteConflict;
  if (recipient && current && current.remark !== recipient.remark) {
    recipient.remark = current.remark;
    labelContact(required(recent.querySelector("strong")), recipient);
  }
  if (recipient && listed && current && current.name !== recipient.name) {
    recipient.name = current.name;
    labelContact(required(recent.querySelector("strong")), current);
    const icon = required(recent.querySelector<HTMLElement>(".avatar"));
    icon.textContent = Array.from(current.name.trim())[0]?.toUpperCase() || "?";
    drawAvatar(icon, recipient);
  }
  if (
    recipient &&
    current?.avatarRevision &&
    BigInt(current.avatarRevision) >= BigInt(recipient.avatarRevision ?? -1)
  ) {
    Object.assign(recipient, {
      avatar: current.avatar,
      avatarRevision: current.avatarRevision,
    });
    const icon = required($("recent").querySelector<HTMLElement>(".avatar"));
    icon.querySelector("img")?.remove();
    drawAvatar(icon, recipient);
  }
  previewTime(recent, recipient);
  visibility.disconnect();
  visibleAccounts.clear();
  const rows = document.createDocumentFragment();
  const label = (name: string) =>
    name.trim().normalize("NFC").toLocaleLowerCase(locale);
  const counts = new Map<string, Set<string>>();
  for (const peer of recipient ? [recipient, ...peers] : peers) {
    const key = label(displayName(peer));
    if (!counts.has(key)) counts.set(key, new Set());
    counts.get(key)!.add(peer.account);
  }
  const ambiguous = (peer: Contact) =>
    (counts.get(label(displayName(peer)))?.size ?? 0) > 1;
  $("recent-suffix").textContent =
    recipient && ambiguous(recipient) ? recipient.account.slice(-6) : "";
  $("recent-suffix").hidden = !$("recent-suffix").textContent;
  for (const peer of peers) {
    const row = document.createElement("button");
    const initial = document.createElement("span");
    initial.className = "avatar";
    initial.dataset.tone = avatarTone(peer);
    initial.setAttribute("aria-hidden", "true");
    initial.textContent = Array.from(peer.name.trim())[0]?.toUpperCase() || "?";
    drawAvatar(initial, peer);
    const name = document.createElement("strong");
    name.dir = "auto";
    labelContact(name, peer);
    const summary = document.createElement("div");
    summary.append(name);
    row.append(initial, summary);
    if (ambiguous(peer)) {
      const suffix = document.createElement("small");
      suffix.textContent = peer.account.slice(-6);
      row.append(suffix);
    }
    updatePreview(row, peer);
    contactPeers.set(row, peer);
    visibility.observe(row);
    // The signed roster already verified this device and its exchange key.
    // The local projection selects a view, never a recipient or an address.
    row.onclick = () => {
      if (besideChat() && recipient && chatKey(recipient) === chatKey(peer)) return;
      return cachedSelection || recents.has(chatKey(peer))
        ? withRecipientSelection(() => openChat(peer), true)
        : selectRecipient(peer.device, peer);
    };
    rows.append(row);
  }
  contactList.replaceChildren(rows);
  markSidebarSelection();
  clearCompatibilityNotice();
  showOnline();
  orderContacts();
}
async function loadContacts(background = false, initial?: Directory, manual = false) {
  const view = ++contactView;
  const hint = $("contact-hint");
  const wasConnected = listener.ready(undefined);
  // Loading an initial directory and refreshing a usable one are different
  // states. A refresh owns the button, never the user's selection or filter.
  let preserve = hint.dataset.state === "ready" ||
    (background && hint.dataset.state === "empty");
  reloadContacts.toggleAttribute("data-automatic", background);
  reloadContacts.setAttribute("aria-busy", "true");
  reloadContacts.disabled = true;
  if (!background || hint.dataset.state === "failed") $("recipient-status").textContent = "";
  if (!preserve) {
    contactList.setAttribute("aria-busy", "true");
    $("clear-search").hidden = $("no-results").hidden = true;
    hint.dataset.state = "loading";
    hint.classList.remove("directory-label");
    hint.hidden = false;
    hint.textContent = t("Loading contacts…", "正在加载联系人…");
  }
  try {
    let contacts: Contact[],
      fromOffice = false,
      cached = false;
    const binding = required(linked);
    const key = "directory/" + hex(binding.certificate.signature);
    const guard = () => {
      if (
        binding !== linked ||
        view !== contactView ||
        document.hidden ||
        (preserve && contactList.inert)
      )
        throw new DOMException("Inactive", "AbortError");
    };
    const local = initial ?? (await directoryForRefresh<Directory>(key));
    guard();
    const previous = local?.contacts ?? [];
    // Returning from a conversation has the same local-first guarantee as
    // launch. A rejected directory can only be restored by its desktop.
    if (!preserve && local && !local.denied && previous.length) {
      await loadRecents();
      guard();
      renderDirectory(previous, true, false, false);
      preserve = true;
      contactList.removeAttribute("aria-busy");
      tools.filter();
      restoreContactFocus();
    }
    if (!manual && !navigator.onLine && local) {
      directoryDue = true;
      if (local.denied) throw Error(t("Access denied", "访问已被拒绝"));
      await restoreDirectoryHints(guard);
      const projected = await phoneNotes(binding, local, false, guard);
      guard();
      renderDirectory(projected, true, false, preserve);
      return;
    }
    const nodes = directoryNodes();
    try {
      contacts = await syncDirectory(binding, local, guard, undefined, manual);
    } catch (error) {
      guard();
      const status = httpStatus(error);
      if (
        local?.denied ||
        status === 401 ||
        status === 403 ||
        (error instanceof Error && error.name === "AbortError")
      )
        throw error;
      const enrolled = await savedBinding();
      guard();
      if (!enrolled || key !== "directory/" + hex(enrolled.certificate.signature))
        throw error;
      // Only transport failures and temporary overload trigger another route.
      // A bad proof cannot replace the local view or authorize another read.
      if (!temporaryFailure(error)) {
        if (!local) throw error;
        renderDirectory(previous, true, false, preserve);
        if (directoryProofFailed(error)) $("directory-warning").hidden = false;
        if (!background) $("recipient-status").textContent = describe(error);
        return;
      }
      const recovered = await directoryExchange(
        nodes,
        recipient ?? accountEndpoint,
        local,
        guard,
      ).catch(() => undefined);
      guard();
      if (recovered) {
        fromOffice = true;
        $("directory-warning").hidden = true;
        await localPreference(key, { ...recovered, noteLinks: local?.noteLinks });
        guard();
        refreshInbox(previous, recovered.contacts);
        if (nodes.length > 1)
          void directoryExchange(
            nodes,
            recipient ?? accountEndpoint,
            recovered,
            guard,
          ).catch(() => {});
      }
      const restored = recovered ? { ...recovered, noteLinks:local?.noteLinks } : local;
      contacts = (restored ? await phoneNotes(binding,restored,false,guard,manual) : previous)
        .slice()
        .sort((a, b) => a.name.localeCompare(b.name));
      if (!contacts.length && !recovered && !local) throw error;
      await restoreDirectoryHints(guard);
      cached = true;
    }
    guard();
    await loadRecents();
    guard();
    renderDirectory(contacts, cached, fromOffice, preserve);
  } catch (error) {
    if (view !== contactView) return;
    if (error instanceof Error && error.name === "AbortError" && preserve) return;
    $("recent").removeAttribute("data-listed");
    displayedDirectory = undefined;
    sidebarReady = false;
    selectedRow = undefined;
    contactList.replaceChildren();
    $("directory-warning").hidden = true;
    hint.dataset.state = "failed";
    hint.hidden = false;
    hint.classList.remove("directory-label");
    const unreachable = error instanceof ConnectionProblem && !error.status;
    hint.toggleAttribute("data-unreachable", unreachable);
    hint.textContent = directoryFailureHint(unreachable);
    $("recipient-status").textContent = unreachable ? "" : describe(error);
    // If the first socket connected while the initial HTTPS read was still
    // pending, consume that ready edge once. Never loop on a failed retry.
    if (unreachable && !background && !wasConnected && listener.ready(undefined))
      directoryDue = true;
  } finally {
    if (view === contactView) {
      finishDirectoryRead();
      tools.filter();
      restoreContactFocus();
      if (hint.dataset.state === "failed" && hint.hasAttribute("data-unreachable") &&
          !directoryTimer && listener.ready(undefined)) flushDirectoryChange();
    }
  }
}
// Cached LAN roots remain available in Settings even when a desktop probe
// would be redundant. A live directory always supersedes these hints.
async function restoreDirectoryHints(guard: () => void) {
  if (gatewayRevision || gatewayCopy || baseHintsLoaded) return;
  const hints = await localPreference<Suggestion[]>(hintKey());
  guard();
  if (hints && !gatewayRevision && !gatewayCopy && !baseHintsLoaded) {
    setBaseHints(hints);
    baseHintsLoaded = true;
  }
}
function restoreContactFocus() {
  if (returnDevice && screen === "choose" && rootIndex !== 2) {
    if (
      document.activeElement === document.body ||
      document.activeElement === $("return")
    ) {
      $("choose").scrollTop = offsets[rootIndex];
      const previous = Array.from(
        contactList.querySelectorAll<HTMLElement>(":scope > *"),
      ).find(
        (row) =>
          contactPeers.get(row)?.device === returnDevice && !row.hidden,
      );
      const destination =
        previous ?? (!$("recent").hidden ? $("recent") : $("chat-search"));
      destination.focus({ preventScroll: true });
    }
    returnDevice = undefined;
  }
}
async function selectRecipient(id: string, expected?: Contact) {
  return withRecipientSelection(async () => {
    // A live row has already passed the signed roster and device checks.
    // A lost connection must not strand it. Never mask denial or bad proof.
    const owner = linked;
    const view = contactView;
    const peer = await findRecipient(id).catch((error) => {
      if (!expected || !owner || linked !== owner || contactView !== view ||
          !listVisible() || !temporaryDeliveryFailure(error))
        throw error;
      return expected;
    });
    if (
      expected &&
      (expected.account !== peer.account || expected.name !== peer.name ||
        hex(expected.public.x25519_pub) !== hex(peer.public.x25519_pub))
    )
      throw Error("Recipient identity mismatch");
    if (expected) {
      peer.remark = expected.remark;
      peer.noteConflict = expected.noteConflict;
    }
    if (expected?.avatarRevision)
      Object.assign(peer, {
        avatarRevision: expected.avatarRevision,
        avatar: expected.avatar,
      });
    await openChat(peer);
  });
}

// Live and cached contacts share one editor and one pending recipient.
async function withRecipientSelection(open: () => Promise<void>, local = false) {
  if (sending?.committing || contactList.inert) return;
  const info = $("recipient-status");
  info.textContent = local ? "" : t("Opening chat…", "正在打开对话…");
  contactList.inert = true;
  const switching = screen === "chat";
  if (switching) {
    savePosition();
    $("chat").inert = $("return").disabled = true;
  }
  reloadContacts.disabled =
    $("recent").disabled =
    $("settings").disabled =
      true;
  try {
    await open();
  } catch (error) {
    info.textContent = describe(error);
  } finally {
    contactList.inert = false;
    if (switching) $("chat").inert = $("return").disabled = false;
    reloadContacts.disabled = reloadContacts.hasAttribute("aria-busy");
    $("recent").disabled = $("settings").disabled = false;
    consumeNotification();
  }
}
// Only the current editor writes. Serialize changes with local queue commits.
let editor: Editor | undefined,
  draftTimer: number | undefined,
  writes = Promise.resolve();
const draftWarning = $("draft-warning");
function flushDraft() {
  clearTimeout(draftTimer);
  const owner = editor;
  if (!owner?.dirty) return writes;
  const { text, quote, generation } = owner;
  owner.dirty = false;
  writes = writes
    .then(async () => {
      // A lifecycle flush can queue behind the transaction that sends this edit.
      // Drop that snapshot only after the transaction has committed.
      if (generation !== owner.generation) return;
      if (owner.saved === text && owner.savedQuote === quote) {
        if (owner === editor) draftWarning.textContent = "";
        return;
      }
      owner.revision = await saveDraft(
        owner.name,
        owner.revision,
        text ?? "",
        quote,
      );
      owner.savedQuote = quote;
      announceDraft(owner);
      owner.saved = text;
      if (owner === editor && besideChat() && selectedRow) updatePreview(selectedRow, owner.peer);
      if (owner === editor) draftWarning.textContent = "";
    })
    .catch((error) => {
      owner.dirty = true;
      if (owner === editor) draftWarning.textContent = draftError(error);
    });
  const pending = writes;
  pending.then(() => {
    if (owner === editor && pending === writes && !owner.dirty)
      field.removeAttribute("data-saving");
  });
  return writes;
}
window.addEventListener("pagehide", flushDraft);
field.addEventListener("blur", flushDraft);
async function restoreEditor(peer: Contact) {
  await flushDraft();
  if (editor?.dirty)
    throw Error(
      t(
        "Return to your previous chat to save the draft.",
        "请返回原对话处理未保存的草稿。",
      ),
    );
  const name =
    "draft/" +
    hex(required(linked).certificate.account_ed25519_pub) +
    "/" +
    chatKey(peer);
  const saved = await localPreference<Draft>(name);
  editor = { name, peer, generation: 0 };
  applyDraft(editor, saved);
  watchDraft();
}

function draftError(error: unknown) {
  switch (error instanceof Error ? error.name : undefined) {
    case "VersionError":
      return t(
        "Another window changed this draft. Copy your text before reopening.",
        "另一窗口已更改草稿。请先复制当前内容再重新打开。",
      );
    case "ConstraintError":
      return t(
        "32 drafts saved. Clear another draft to save this one.",
        "已保存 32 份草稿，请清空其他草稿后再保存。",
      );
    case "QuotaExceededError":
      return t(
        "Storage full. Free space and edit to retry.",
        "存储空间不足。请释放空间后编辑重试。",
      );
    default:
      return t(
        "Draft not saved. Keep this window open and check storage.",
        "草稿未保存。请保持窗口打开并检查存储空间。",
      );
  }
}
function applyDraft(owner: Editor, saved: Draft | undefined) {
  clearEditError();
  const text = saved?.text ?? "",
    quote = saved?.quote ?? "";
  Object.assign(owner, {
    revision: saved?.revision,
    saved: text,
    text,
    savedQuote: quote,
    quote,
    dirty: false,
  });
  draftWarning.textContent = "";
  tools.restoreQuote(chatKey(owner.peer), quote);
  remember(drafts, owner.peer, text || quote);
  field.removeAttribute("data-saving");
  field.value = text;
  resize();
}
// Notifications carry only a revision. Re-read the encrypted record for the
// current editor, never accept draft content or commit authority from a peer.
let channel: BroadcastChannel | undefined;
function announceDraft(owner: Editor) {
  if (owner === editor) {
    try {
      channel?.postMessage(owner.revision ?? null);
    } catch {
      /* closing window */
    }
  }
}
function watchDraft() {
  channel?.close();
  channel = undefined;
  if (!editor || !window.BroadcastChannel) return;
  try {
    channel = new BroadcastChannel("mesh-talk/" + editor.name);
    channel.onmessage = (event) => {
      if (editor && (editor.revision ?? null) !== event.data)
        void refreshDraft();
    };
  } catch {
    /* Revision checks also protect browsers without channels. */
  }
}
async function refreshDraft() {
  const owner = editor;
  if (!owner || document.hidden) return;
  if (sending || owner.refreshing) {
    owner.pendingRefresh = true;
    return;
  }
  owner.pendingRefresh = false;
  owner.refreshing = true;
  try {
    const revision = owner.revision;
    const saved = await localPreference<Draft>(owner.name);
    if (
      owner !== editor ||
      sending ||
      revision !== owner.revision ||
      saved?.revision === revision
    )
      return;
    if (owner.dirty || field.hasAttribute("data-saving")) return;
    applyDraft(owner, saved);
    if (besideChat() && selectedRow) updatePreview(selectedRow, owner.peer);
    else if (screen === "choose" && recipient) {
      $("preview").textContent = previewFor(recipient);
      $("recent").classList.toggle("draft", drafts.has(chatKey(recipient)));
      if (rootIndex === 0) tools.filter();
    }
  } catch (error) {
    if (owner === editor) draftWarning.textContent = draftError(error);
  } finally {
    owner.refreshing = false;
    if (editor === owner && owner.pendingRefresh) void refreshDraft();
  }
}
window.addEventListener("pagehide", () => channel?.close());
window.addEventListener("pageshow", (event) => {
  if (event.persisted) {
    watchDraft();
    void refreshDraft();
  }
});

// The desktop is the writer. Never replace a signed profile name, queue an
// offline edit as delivered or overwrite a newer value from another device.
function displayName(peer: Contact) {
  return (
    peer.remark || peer.name.trim() || t("Unnamed contact", "未命名联系人")
  );
}
function labelContact(label: HTMLElement, peer: Contact) {
  label.textContent = displayName(peer);
  label.dataset.profile = peer.name;
}
const nickname = $("nickname");
nickname.oninput = () => {
  $("nickname-result").textContent = "";
  $("save-nickname").disabled =
    !recipient || (!recipient.noteConflict && nickname.value.trim() === (recipient.remark ?? ""));
};
$("nickname-form").onsubmit = async (event) => {
  event.preventDefault();
  const peer = recipient,
    owner = linked,
    session = detailsSession;
  if (!peer || !owner || nickname.readOnly || $("save-nickname").disabled)
    return;
  const value = nickname.value.trim();
  if (Array.from(value).length > 256) {
    $("nickname-result").textContent = t(
      "Use up to 256 characters.",
      "备注最多 256 个字符。",
    );
    return;
  }
  const current = () =>
    recipient === peer &&
    linked === owner &&
    dialog.open &&
    !$("chat-info").hidden &&
    !document.hidden &&
    !$("privacy-gate").open &&
    detailsSession === session;
  nickname.readOnly = $("save-nickname").disabled = true;
  try {
    const guard = () => {
      if (!current()) throw new DOMException("Inactive", "AbortError");
    };
    const local = await directoryForRefresh<Directory>("directory/" + hex(owner.certificate.signature));
    guard();
    const links = local && !local.denied && local.contacts.some(c => c.account === peer.account)
      ? local.noteLinks ?? [] : [];
    let pending = false;
    try {
      await saveRemark(peer, owner, value, guard);
    } catch (error) {
      guard();
      if (!temporaryFailure(error) || !links.length) throw error;
      pending = true;
    }
    guard();
    const stored = await recordNote(owner,links,peer,value,guard,!pending).catch(() => false);
    if (pending && !stored) throw Error("Not saved");
    if (!current()) return;
    peer.noteConflict = undefined;
    peer.remark = value || null;
    notices?.renamed(peer);
    $("title").textContent = displayName(peer);
    if (besideChat() && selectedRow) labelContact(required(selectedRow.querySelector("strong")), peer);
    directoryDue = true;
    if (pending) {
      $("nickname-result").textContent = t("Saved on this device. Sync pending.", "已保存在此设备，等待同步。");
      nickname.readOnly = false;
      return;
    }
    dialog.close();
  } catch (error) {
    if (!current()) return;
    directoryDue = true;
    $("nickname-result").textContent =
      httpStatus(error) === 409
        ? t(
            "Nickname changed on another device. Close and reopen to review it.",
            "其他设备已修改备注。请关闭并重新打开详情核对。",
          )
        : t(
            "Save not confirmed. Reconnect to your computer and try again.",
            "未能确认保存。请连接电脑后重试。",
          );
    $("save-nickname").disabled = false;
  } finally {
    nickname.readOnly = false;
  }
};
const drafts = new Map<string, string>();
let recents = new Map<string, Recent>(),
  recentName: string | undefined,
  readingState: Reading | undefined,
  readingTimer: number | undefined;
async function loadRecents() {
  const name =
    "recents/" + hex(required(linked).certificate.account_ed25519_pub);
  if (recentName === name) return;
  const list = await localPreference<Recents>(name).catch(() => []);
  if (recentName === name) return;
  recentName = name;
  recents = new Map(list);
}
// A disposable, sealed projection. Never query other chats or advance receipts.
function project(entry: Recent, peer = recipient) {
  if (!peer) return;
  const key = chatKey(peer),
    name = recentName;
  if (!name || JSON.stringify(recents.get(key)) === JSON.stringify(entry))
    return;
  remember(recents, peer, entry);
  if (besideChat() && selectedRow && recipient && chatKey(recipient) === key)
    updatePreview(selectedRow, peer);
  void navigator.locks
    .request("mesh-talk-pwa/" + name, async () => {
      const entries = new Map(await localPreference<Recents>(name));
      const old = entries.get(key);
      if (old && old.clock > entry.clock) return;
      entries.delete(key);
      entries.set(key, entry);
      await localPreference(name, [...entries].slice(-32));
    })
    .catch(() => {});
}
function savePosition() {
  clearTimeout(readingTimer);
  if (
    screen !== "chat" ||
    !recipient ||
    !readingState ||
    !$("lookup").hidden ||
    readingState.key !== chatKey(recipient)
  )
    return;
  const pinned = tools.nearEnd();
  if (pinned) readingState.unread = [];
  project({
    ...readingState.last,
    incoming: readingState.incoming,
    unread: readingState.unread,
    anchor: pinned ? undefined : tools.anchor(),
  });
  showUnread();
}
function showUnread() {
  const count = readingState?.unread.length ?? 0;
  $("latest").classList.toggle("unread", count > 0);
  required($("latest").querySelector("span")).textContent = count
    ? t(count + " new", count + " 条新消息")
    : t("Latest", "最新消息");
}
$("history").addEventListener("scroll", () => {
  if (!readingState || screen !== "chat" || !$("lookup").hidden) return;
  if (tools.nearEnd()) {
    readingState.unread = [];
    showUnread();
  }
  schedulePosition();
});
function schedulePosition() {
  clearTimeout(readingTimer);
  readingTimer = setTimeout(savePosition, 200);
}
window.addEventListener("pagehide", savePosition);
const chatKey = (peer: Contact) => peer.account + "/" + peer.device;
function remember<T>(map: Map<string, T>, peer: Contact, value: T) {
  map.delete(chatKey(peer));
  if (value) map.set(chatKey(peer), value);
  if (map.size > 32) map.delete(required(map.keys().next().value));
}
// Read the existing bounded projection only. No per-chat history reads or clock timer.
function previewTime(row: HTMLElement, peer?: Contact) {
  const last = peer && recents.get(chatKey(peer));
  const clock = last?.clock ?? 0;
  const count = last?.unread?.length ?? 0;
  let badge = row.querySelector(".unread-count");
  if (!count) badge?.remove();
  else {
    if (!badge) {
      badge = document.createElement("span");
      badge.className = "unread-count";
      row.append(badge);
    }
    badge.textContent = t(count + " new", count + " 条新消息");
  }
  const stamp = row.querySelector("time") ?? document.createElement("time");
  stamp.hidden = !(clock > 0 && clock <= 8640000000000000);
  if (stamp.hidden) return;
  const date = new Date(clock);
  stamp.dateTime = date.toISOString();
  stamp.textContent =
    date.toDateString() === new Date().toDateString()
      ? timeFormat.format(date)
      : dayFormat.format(date);
  if (!stamp.parentNode) row.append(stamp);
}
function updatePreview(row: HTMLElement, peer: Contact) {
  const key = chatKey(peer);
  if (row === $("recent")) $("preview").textContent = previewFor(peer);
  else if (drafts.has(key) || recents.has(key)) {
    const summary = required(row.querySelector("div"));
    const preview =
      summary.querySelector("small") ?? document.createElement("small");
    preview.dir = "auto";
    preview.textContent = previewFor(peer);
    if (!preview.parentNode) summary.append(preview);
    row.classList.add("has-preview");
  } else {
    row.querySelector("div small")?.remove();
    row.classList.remove("has-preview");
  }
  row.classList.toggle("draft", drafts.has(key));
  previewTime(row, peer);
}
function previewFor(peer: Contact) {
  const draft = drafts.get(chatKey(peer)),
    last = recents.get(chatKey(peer));
  return draft
    ? t("Draft: ", "[草稿] ") + draft.slice(0, 120)
    : last
      ? (last.own ? t("You: ", "我：") : "") + last.text
      : t("Resume chat", "继续上次对话");
}
// Reopening the same chat must not keep resetting its next network read.
// Keep only the latest successful route. Explicit refresh, network recovery,
// a changed route and queued sends bypass this short UI-only window.
let lastRead: { key: string; epoch: number; at: number } | undefined;
async function openChat(peer: Contact, restore = false, home = false) {
  if (sending && recipient && chatKey(recipient) === chatKey(peer)) {
    if (screen !== "chat") show("chat");
    return;
  }
  await loadRecents();
  const rows = home ? null : await openHistory(peer);
  let work: Awaited<ReturnType<typeof pendingWork>>;

  if (!recipient || chatKey(recipient) !== chatKey(peer)) {
    const choice = availableChoice(await localPreference<OfficeChoice>(
      "route/" + peer.account + "/" + peer.device,
    ));
    const hints = await localPreference<Suggestion[]>(hintKey());
    work = await pendingWork(peer, choice?.office);
    await restoreEditor(peer);
    // The outbox still owns delivery for the previous recipient, but its
    // eventual response must not change this editor or its selected route.
    if (sending) releaseSendControls();
    longPoll.reset();
    dirty.clear();
    noticeStandby = undefined;
    voice.reset();
    routeEpoch++;
    nextProbe = 0;
    officeRoute = choice?.office;
    backups = orderedOffices(
      [...(choice?.backups ?? []), officeRoute, ...accountOffices],
      choice?.backup,
    );
    backupOffice = backups[0];
    if (!gatewayRevision && !gatewayCopy && !baseHintsLoaded)
      setBaseHints(hints ?? []);
    hideGrant();
    $("office-guide").hidden = true;
    $("office-status").textContent = "";
  } else {
    work = await pendingWork(peer, officeRoute);
  }
  if (!restore) await localPreference("last-recipient", peer).catch(() => {});
  recipient = peer;
  $("connection-issue").textContent = "";
  showRetry(work);
  delay = 5000;
  unopenedRecent = home ? peer : undefined;
  if (home) {
    show("choose");
    previewTime($("recent"), peer);
    return;
  }
  if (restore) directoryDue = true;
  show("chat");
  if (!document.hidden) void navigator.clearAppBadge?.().catch(() => {});
  paint(required(rows), true, true);
  if (!history.state?.preferences) checkOnOpen();
  discoverAccountOffices();
}
async function restoreRetry(peer: Contact) {
  const via = officeRoute;
  const work = await pendingWork(peer, via);
  if (peer !== recipient || via !== officeRoute) return;
  showRetry(work);
}
function showRetry(work: Awaited<ReturnType<typeof pendingWork>>) {
  retry.hidden = !work;
  recoveryStep = work === "ready" ? 0 : null;
  chatStatus(
    work === "route"
      ? t(
          "Message saved. Check connection settings before retrying.",
          "消息已保存，请在聊天详情中检查连接后重试。",
        )
      : work === "manual"
        ? t(
            "Sending paused. Check access and tap Retry.",
            "发送已暂停。请检查权限后点重试。",
          )
        : work
          ? t("Saved messages are waiting to send.", "还有消息待发送。")
          : "",
  );
}
function checkOnOpen() {
  if (retry.hidden && recipient) {
    const remaining =
      lastRead?.key === chatKey(recipient) && lastRead.epoch === routeEpoch
        ? lastRead.at + readWindowMs - performance.now()
        : 0;
    if (remaining > 0 && active()) {
      schedule(remaining);
    } else if (active() && listener.ready(officeRoute) && retry.hidden &&
               !notified && !dirty.size && $("reply-list").childElementCount) {
      // Paint stored history immediately. A short visit needs no network
      // read. A real wake, manual read or send still wins this deadline.
      schedule(500);
    } else check();
  }
}
const archive = historyReader(t, () => recipient);
// A lost response can surface as a spent challenge even after the recipient
// has accepted the event. Only clear the submission warning after the durable
// queue agrees. A receipt for a different pending row cannot clear a denial.
async function reconcileSubmission(peer: Contact, receipt: string) {
  const via = officeRoute, epoch = routeEpoch, warning = status.textContent;
  if (await pendingWork(peer, via)) return;
  if (peer !== recipient || via !== officeRoute || epoch !== routeEpoch ||
      sending || retry.hidden || status.textContent !== warning ||
      deliveredCopy?.id !== receipt) return;
  showRetry(null);
}
function paint(rows: View, bottom = false, opening = false) {
  if (!recipient) return;
  archive.update(rows.archive, opening);
  const changed =
    deliveredCopy?.id !== rows.lastDelivery ||
    deliveredCopy?.peer !== recipient;
  deliveredCopy = { peer: recipient, id: rows.lastDelivery };
  if (changed && rows.lastDelivery && !opening && !sending && !retry.hidden)
    void reconcileSubmission(recipient, rows.lastDelivery).catch(() => {});
  if (changed && dialog.open && !$("connections").hidden) void checkSentCopy();
  const history = $("history"),
    list = $("reply-list");
  // A match near the end does not indicate that new replies have been read.
  const searching = !$("lookup").hidden;
  const follow = !searching && (bottom || tools.nearEnd());
  $("empty").hidden = !!rows.length;
  const last = rows.at(-1);
  const saved = opening ? recents.get(chatKey(recipient)) : undefined;
  const position = opening ? saved?.anchor : !follow ? tools.anchor() : undefined;
  // Count arrivals by verified identity. An older message can arrive late,
  // and a sent row can change projection during desktop reconciliation.
  const previous = opening ? saved : readingState;
  const incoming = rows.filter((row) => !row.own).map((row) => row.id);
  const prior = new Set(previous?.incoming ?? incoming);
  const pending = new Set(previous?.unread);
  readingState = last
    ? {
        key: chatKey(recipient),
        last: {
          id: last.id,
          text: last.text.slice(0, 120),
          own: !!last.own,
          clock: last.clock,
        },
        incoming,
        unread: incoming.filter((id) => pending.has(id) || !prior.has(id)),
      }
    : undefined;
  const items = [];
  let previousDay;
  for (const {
    id,
    text,
    own,
    state,
    clock,
    receivedAt,
    officeAt,
    confirmedAt,
    receiptAt,
  } of rows) {
    const row = document.createElement("li"),
      body = document.createElement("button");
    if (id) row.dataset.message = id;
    body.setAttribute("aria-haspopup", "dialog");
    body.textContent = text;
    body.dir = "auto";
    body.dataset.times = JSON.stringify({
      clock,
      receivedAt,
      officeAt,
      confirmedAt,
      receiptAt,
    });
    row.append(body);
    const time =
      clock > 0 && clock <= 8640000000000000 ? timeFormat.format(clock) : "";
    if (time) {
      const day = dayFormat.format(clock);
      if (day !== previousDay) {
        const marker = document.createElement("li");
        marker.className = "day";
        marker.textContent = day;
        items.push(marker);
        previousDay = day;
      }
    }
    if (own) {
      row.className = "own";
      row.dataset.delivery = state;
    }
    if (own && state === "delivered") row.classList.add("delivered");
    const delivery = !own
      ? ""
      : state === "delivered"
        ? t("Delivered", "已送达")
        : state === "accepted"
          ? t("Accepted by computer", "电脑已接收 · 待送达")
          : state === "held"
            ? t("Held by post office", "邮局已暂存 · 待送达")
            : sending
              ? t("Sending…", "发送中…")
              : t("Saved on this device", "待发送 · 已存本机");
    if (time || delivery) {
      const note = document.createElement("small");
      const late =
        receivedAt &&
        time &&
        receivedAt >= clock &&
        receivedAt <= 8640000000000000 &&
        (receivedAt - clock > 300000 ||
          dayFormat.format(clock) !== dayFormat.format(receivedAt));
      note.textContent = [
        time,
        delivery,
        late && receivedAt
          ? t("Received", "收到") +
            " " +
            (dayFormat.format(clock) !== dayFormat.format(receivedAt)
              ? dayFormat.format(receivedAt) + " "
              : "") +
            timeFormat.format(receivedAt)
          : "",
      ]
        .filter(Boolean)
        .join(" · ");
      row.append(note);
    }
    const prior = items.at(-1);
    if (
      time &&
      prior?.matches("li:not(.day)") &&
      (own
        ? state === "delivered" && prior.classList.contains("delivered")
        : !prior.classList.contains("own")) &&
      prior.querySelector("small")?.textContent ===
        row.querySelector("small")?.textContent
    )
      prior.classList.add("grouped");
    items.push(row);
  }
  if (searching) tools.match(items);
  if (
    items.length === list.children.length &&
    items.every((node, i) => tools.sameRow(list.children[i], node))
  )
    return;
  const focused = document.activeElement;
  const focusId = list.contains(focused)
    ? focused?.closest("li")?.dataset.message
    : null;
  // Keep unchanged rows in place when receipts or the tail change. Detached
  // buttons lose keyboard focus, touch tracking and active text selection.
  if (opening) list.replaceChildren(...items);
  else {
    const existing = Array.from(list.children);
    for (const [index, item] of items.entries()) {
      const current = existing[index];
      if (!current) list.append(item);
      else if (current instanceof HTMLLIElement && tools.sameRow(current, item))
        items[index] = current;
      else current.replaceWith(item);
    }
    for (const extra of existing.slice(items.length)) extra.remove();
  }
  if (focusId && !focused?.isConnected) {
    const replacement = items.find((node) => node.dataset.message === focusId);
    (replacement?.querySelector("button") ?? $("find")).focus({
      preventScroll: true,
    });
  }
  if (!tools.restoreAnchor(position) && follow) history.scrollTop = history.scrollHeight;
  if (!searching && readingState && tools.nearEnd()) readingState.unread = [];
  showUnread();
  savePosition();
  tools.update();
}
function hintKey() {
  return (
    "paired-offices/" +
    hex(required(linked).certificate.account_ed25519_pub) +
    "/" +
    hex(required(linked).source.ed25519_pub)
  );
}
const officeDownloads: Array<() => void> = [];
let shownHints: string | undefined;
// Only try pinned suggestions from the paired desktop. A successful
// signed read is required even when an office advertises account access.
let discovery:
  | {
      binding: Binding;
      snapshot: string;
      at: number;
    }
  | undefined;
function discoverAccountOffices() {
  const available = () =>
    screen !== "link" &&
    !$("privacy-gate").open &&
    !document.hidden &&
    navigator.onLine;
  if (!available() || !(recipient ?? accountEndpoint) || !shownHints || !linked)
    return;
  const peer = required(accountEndpoint ?? recipient),
    binding = linked,
    snapshot = shownHints;
  const previous = discovery;
  if (
    previous?.binding === binding &&
    previous.snapshot === snapshot &&
    performance.now() - previous.at < 60000
  )
    return;
  const run = (discovery = {
    binding,
    snapshot,
    at: performance.now(),
  });
  const current = () =>
    discovery === run &&
    available() &&
    binding === linked &&
    snapshot === shownHints;
  const suggestions: Suggestion[] = JSON.parse(snapshot);
  const candidates = suggestions.filter(
    (o) => allowedOffice(o) &&
      !accountOffices.some((b) => b.key === o.key && b.url === o.url),
  );
  if (!candidates.length) return;
  void (async () => {
    if (!(await localPreference(hintKey() + "/automatic"))) return;
    let commits = Promise.resolve();
    // One setup pass, at most two simultaneous requests. No idle polling.
    async function probe() {
      while (current() && candidates.length) {
        const { url, key } = required(candidates.shift());
        try {
          const request = await officeRequest(
            peer,
            { url, key, accountOnly: true },
            current,
          );
          if (!(await request("read"))) continue;
          commits = commits
            .then(async () => {
              if (!current()) return;
              const confirmed = { url, key, presence: true };

              backups = orderedOffices([...backups, confirmed], backupOffice);
              backupOffice = backups[0];
              setupPrompt();
              updateNodes();
              showRoute();
              scheduleLease();
              await saveRoute();
            })
            .catch(() => {});
          await commits;
        } catch {
          // Keep offices that fail automatic verification in manual setup.
        }
      }
    }
    await Promise.all([probe(), probe()]);
  })().catch(() => {});
}
function setupPrompt() {
  $("setup-offices").hidden =
    screen !== "chat" ||
    !!backups.length ||
    ((!shownHints || shownHints === "[]") &&
      !$("hosted-office").childElementCount);
}
$("setup-offices").onclick = () => {
  $("office-settings").open = true;
  const connect = $("hosted-office").querySelector("button");
  (connect ?? $("suggested-offices")).scrollIntoView({ block: "center" });
  connect?.focus({ preventScroll: true });
};
async function officeRequest(
  target: Contact,
  hint: Office & { accountOnly?: true },
  current: () => boolean,
  verifyOnly = false,
) {
  const device = await loadDevice();
  const { certificate } = required(await savedBinding());
  const box = await federatedMailbox(device, target);
  const binding = required(linked);
  return async (action: "read" | "apply") => {
    let admitted = false;
    const result = await mailRequest(
      {
        ...hint,
        confirmAccount: () => {
          admitted = true;
        },
        signal: AbortSignal.timeout(6000),
        beforeRequest() {
          if (!current()) throw new DOMException("Setup closed", "AbortError");
        },
      },
      { ...device, certificate },
      hex(certificate.account_ed25519_pub),
      hex(box.id),
      action,
      0,
    );
    if (verifyOnly) {
      if (!admitted) throw new ConnectionProblem(new URL(hint.url).origin, 403);
      return result;
    }
    if (admitted && current() && binding === linked) {
      const name = accountOfficeKey(binding);
      await officeWrite(async () => {
        const restrictions = await readRestrictions();
        if (restrictions.some(r => r.key === hint.key)) return;
        const previous = await localPreference<Office[]>(name);
        if (!current() || binding !== linked) return;
        const confirmed = { url: hint.url, key: hint.key, presence: true };
        const routes = rankOffices(previous ?? [], confirmed);
        await localPreference(name, routes);
        if (binding === linked) {
          if (!accountOffices.some(o => o.key === confirmed.key && o.url === confirmed.url))
            directoryDue = true;
          accountOffices = routes.filter(allowedOffice);
        }
      });
    }
    return result;
  };
}
$("verify-all").onclick = async () => {
  stopHintRefresh();
  const session = detailsSession,
    epoch = routeEpoch,
    target = recipient,
    snapshot = shownHints;
  const current = () =>
    dialog.open &&
    $("office-settings").open &&
    session === detailsSession &&
    !document.hidden &&
    epoch === routeEpoch &&
    target === recipient &&
    snapshot === shownHints;
  const output = $("setup-result"),
    verified = [],
    issues = [];
  if (!target || !snapshot) return;
  output.hidden = false;
  $("verify-all").disabled = true;
  try {
    await localPreference(hintKey() + "/automatic", true);
    const suggestions: Suggestion[] = JSON.parse(snapshot);
    for (const { root, ...hint } of suggestions) {
      if (!allowedOffice(hint)) continue;
      if (!current()) return;
      const host = new URL(hint.url).host;
      output.textContent = t("Checking ", "正在验证 ") + host;
      try {
        const request = await officeRequest(target, hint, current);
        try {
          await request("read");
        } catch (error) {
          if (
            !root ||
            httpStatus(error) !== 403 ||
            error instanceof ConnectionProblem
          )
            throw error;
          try {
            await request("apply");
          } catch (problem) {
            if (httpStatus(problem) !== 409) throw problem;
          }
          issues.push(
            host +
              t(
                " · Ask the operator to approve access, then verify again.",
                " · 请管理员批准接入，再点验证。",
              ),
          );
          continue;
        }
        if (!current()) return;
        await selectOffice(hint);
        verified.push({ ...hint, presence: true });
      } catch (error) {
        if (!current()) return;
        issues.push(
          host +
            " · " +
            (root && error instanceof ConnectionProblem && !error.status
              ? t(
                  "Tap the office below for certificate setup.",
                  "点下方邮局查看证书安装步骤。",
                )
              : describe(error, true) +
                t(
                  " Check the connection and verify again.",
                  " 检查连接后重新验证。",
                )),
        );
      }
    }
    if (!current()) return;
    if (verified.length) {
      backups = orderedOffices([...verified, ...backups]);
      if (!issues.length) return await enableOffice(backups[0]);
      backupOffice = backups[0];
      await saveRoute();
      scheduleLease();
      if (!current()) return;
      updateNodes();
      setupPrompt();
      showRoute();
    }
    output.textContent = [
      t("Verified ", "验证通过 ") + verified.length,
      ...issues,
    ].join(" · ");
  } catch (error) {
    if (current()) output.textContent = describe(error, true);
  } finally {
    $("verify-all").disabled = false;
  }
};

function renderHints(hints: Suggestion[] = []) {
  for (const release of officeDownloads.splice(0)) release();
  hints = hints.filter(allowedOffice);
  shownHints = JSON.stringify(hints);
  if (dialog.open) void showTrust();
  else if (!$("network-welcome").hidden) networkSummary(hints);
  const container = $("office-options");
  container.replaceChildren();
  // Keep the hosted shortcut outside desktop discovery and automatic probes.
  const shortcut = $("hosted-office");
  shortcut.replaceChildren();
  const hosted = hostedOffice(new URL("./", location.href).href);
  const options: Suggestion[] =
    hosted && !restrictions.some(r => r.url && r.key === hosted.key) &&
    !hints.some((hint) => hint.url === hosted.url && hint.key === hosted.key)
      ? [hosted, ...hints]
      : hints;
  for (const option of options) {
    const { root, ...hint } = option;
    const setup = document.createElement("div");
    setup.className = "connection-guide office-root";
    setup.hidden = true;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent =
      (option === hosted
        ? t("Connect to public post office · ", "接入公网邮局 · ")
        : t("Connect · ", "接入 · ")) + new URL(hint.url).host;
    const connect = async () => {
      stopHintRefresh();
      const target = recipient,
        epoch = routeEpoch;
      button.disabled = true;
      $("office-guide").hidden = true;
      officeStatus.textContent = t("Verifying office…", "正在验证邮局…");
      try {
        if (!target) throw Error("Choose a verified recipient first");
        const request = await officeRequest(
          target,
          hint,
          () =>
            target === recipient &&
            epoch === routeEpoch &&
            dialog.open &&
            button.isConnected,
        );
        try {
          await request("read");
        } catch (error) {
          if (
            !root ||
            httpStatus(error) !== 403 ||
            error instanceof ConnectionProblem
          )
            throw error;
          if (
            target !== recipient ||
            epoch !== routeEpoch ||
            !dialog.open ||
            !button.isConnected
          )
            return;
          const result = await request("apply");
          if (!result || !("pending" in result) || result.pending !== true)
            throw error;
          if (
            target === recipient &&
            epoch === routeEpoch &&
            dialog.open &&
            button.isConnected
          ) {
            officeStatus.textContent = t(
              "Access requested. After approval, tap Connect again.",
              "已提交申请。管理员批准后，再点「接入」。",
            );
            revealOfficeStatus();
          }
          return;
        }
        if (
          target !== recipient ||
          epoch !== routeEpoch ||
          !dialog.open ||
          !button.isConnected
        )
          return;
        const visit = detailsSession;
        await selectOffice(hint, option === hosted);
        if (
          target === recipient &&
          epoch === routeEpoch &&
          dialog.open &&
          // Re-adding a removed office can replace its own suggestion button.
          visit === detailsSession && (button.isConnected || option === hosted)
        )
          await enableOffice(hint);
      } catch (error) {
        if (
          target === recipient &&
          epoch === routeEpoch &&
          dialog.open &&
          button.isConnected
        ) {
          if (root && error instanceof ConnectionProblem && !error.status) {
            const details = setup.querySelector("details");
            if (details) {
              details.open = true;
              officeStatus.textContent = describe(error, true);
              setup.scrollIntoView({ block: "start" });
              return;
            }
          }
          officeStatus.textContent =
            root && httpStatus(error) === 409
              ? t(
                  "A request is pending. Ask the office operator to check it.",
                  "已有申请待处理，请联系邮局管理员。",
                )
              : describe(error, true);
          revealOfficeStatus();
        }
      } finally {
        button.disabled = false;
      }
    };
    button.onclick = connect;
    (option === hosted ? shortcut : container).append(button, setup);
    if (root)
      readRoot(root, hint.url)
        .then((ca) => {
          if (!button.isConnected || !ca) return;
          const release = rootSetup(
            setup,
            ca,
            t,
            async () => {
              if (!button.disabled) await connect();
              return "";
            },
            new URL(hint.url).hostname,
          );
          if (release) officeDownloads.push(release);
        })
        .catch(() => {
          setup.hidden = false;
          setup.textContent = t(
            "Invalid office certificate. Check with your computer.",
            "邮局证书无效，请在电脑上检查。",
          );
        });
  }
  $("suggested-offices").hidden = !hints.length;
  setupPrompt();
}
function showRoute() {
  $("route-status").textContent = officeRoute
    ? (backupOffice
        ? t("Automatic · ", "自动选路 · ")
        : t("Post office · ", "当前邮局 · ")) + new URL(officeRoute.url).host
    : backupOffice
      ? t("Automatic · My computer", "自动选路 · 我的电脑")
      : t("Using your computer", "正在使用你的电脑");
}
function parseHints(offices: unknown) {
  if (!Array.isArray(offices) || offices.length > suggestionLimit)
    throw Error("Invalid office list");
  const hints = offices.flatMap((row) => {
    try {
      const { url, key, root } = row;
      const parsed = new URL(url);
      if (
        parsed.protocol === "https:" &&
        parsed.origin === url &&
        /^[a-f0-9]{64}$/.test(key)
      )
        return [
          {
            url,
            key,
            ...(typeof root === "string" &&
            root.length <= 1090 &&
            parsed.hostname.endsWith(".local")
              ? { root }
              : {}),
          },
        ];
    } catch {}
    return [];
  });
  if (hints.length !== offices.length) throw Error("Invalid office suggestion");
  return hints;
}

let baseHints: Suggestion[] = [];
let baseHintsLoaded = false;
const nearby = new Map<string, Suggestion[]>();
const pendingNearby = new Map<string, Office>();
let nearbyReading = false;
let gatewayCopy: { revision: number; hints: Suggestion[] } | undefined;
async function replicateHints(
  binding: Binding,
  office: Office,
  guard: () => void,
) {
  const name = "gateway-copy/" + hex(binding.certificate.signature);
  const local =
    gatewayCopy ?? (await localPreference<typeof gatewayCopy>(name));
  guard();
  const result = await gatewayExchange(binding, office, local, guard);
  guard();
  const snapshot = result ?? local;
  if (
    !snapshot ||
    gatewayRevision ||
    (gatewayCopy && snapshot.revision <= gatewayCopy.revision)
  )
    return;
  const hints = parseHints(snapshot.hints);
  gatewayCopy = { revision: snapshot.revision, hints };
  setBaseHints(hints);
  if (result)
    await navigator.locks.request(name, async () => {
      const prior = await localPreference<typeof gatewayCopy>(name);
      guard();
      if (!gatewayRevision && (!prior || prior.revision < snapshot.revision))
        await localPreference(name, { revision: snapshot.revision, hints });
    });
}
async function storeHints(binding: Binding, guard: () => void) {
  const name = "gateway-copy/" + hex(binding.certificate.signature);
  const hints = baseHints;
  await navigator.locks.request(name, async () => {
    const prior = await localPreference<typeof gatewayCopy>(name);
    guard();
    if (prior && JSON.stringify(prior.hints) === JSON.stringify(hints)) {
      gatewayCopy = prior;
      return;
    }
    gatewayCopy = {
      revision: Math.max(Date.now(), (prior?.revision ?? 0) + 1),
      hints,
    };
    await localPreference(name, gatewayCopy);
    guard();
    for (const office of directoryNodes())
      if (
        listener.ready(office) &&
        accountOffices.some((o) => o.key === office.key && o.url === office.url)
      )
        pendingNearby.set(office.key, office);
    void drainNearby();
  });
}
function setBaseHints(hints: Suggestion[]) {
  baseHints = hints;
  const combined = hints.slice();
  for (const [source, rows] of nearby) {
    if (!accountOffices.some((o) => o.key === source)) continue;
    for (const row of rows) {
      if (combined.length >= suggestionLimit) break;
      if (
        ![...combined, ...accountOffices].some(
          (o) => o.key === row.key || o.url === row.url,
        )
      )
        combined.push(row);
    }
  }
  const enabled = combined.filter(allowedOffice);
  if (JSON.stringify(enabled) !== shownHints) {
    renderHints(enabled);
    discoverAccountOffices();
  }
}

async function updateHints(offices: unknown) {
  const hints = parseHints(offices).filter(o => !retiredOffice(o));
  if (JSON.stringify(hints) !== JSON.stringify(baseHints) || !baseHintsLoaded) {
    setBaseHints(hints);
    await localPreference(hintKey(), hints);
    if (baseHints === hints) baseHintsLoaded = true;
  }
  return hints.length;
}

// Coalesce all mailbox-ready frames from the same office. Never let discovery
// block the inbox or make an untrusted suggestion a configured route.
async function drainNearby() {
  if (nearbyReading) return;
  nearbyReading = true;
  try {
    while (pendingNearby.size) {
      const office = required(pendingNearby.values().next().value);
      pendingNearby.delete(office.key);
      const binding = linked,
        session = nearbySession;
      if (!binding) continue;
      const guard = () => {
        if (
          linked !== binding ||
          session !== nearbySession ||
          document.hidden ||
          !navigator.onLine ||
          $("privacy-gate").open ||
          !listener.ready(office) ||
          !accountOffices.some(
            (o) => o.key === office.key && o.url === office.url,
          )
        )
          throw new DOMException("Inactive", "AbortError");
      };
      try {
        guard();
        await replicateHints(binding, office, guard).catch(() => {});
        guard();
        if (addressScope(office.url) !== "lan") continue;
        const rows = parseHints(await nearbyListeners(binding, office, guard));
        guard();
        nearby.set(
          office.key,
          rows.filter(
            (row) => row.root && new URL(row.url).hostname.endsWith(".local"),
          ),
        );
        setBaseHints(baseHints);
      } catch {
        // Older offices and transient failures leave the verified list intact.
      }
    }
  } finally {
    nearbyReading = false;
  }
}
let nearbySession = 0,
  nearbyTimer: number | undefined;

// The paired desktop authenticates a topology snapshot independently of chat.
const hintStatus = $("hint-status");
const refreshOffices = $("refresh-offices");
let hintSession = 0;
let gatewayRevision: import("./recipient.js").DirectoryVersion | undefined;
let gatewayRead: Promise<number | undefined> | undefined;
let gatewayDue = false;
function refreshGateways(force = false): Promise<number | undefined> {
  if (!linked || !navigator.onLine || document.hidden || $("privacy-gate").open)
    return Promise.reject(new DOMException("Inactive", "AbortError"));
  if (gatewayRead) {
    if (!force) gatewayDue = true;
    return gatewayRead;
  }
  const owner = linked;
  const guard = () => {
    if (
      linked !== owner ||
      gatewayRead !== run ||
      document.hidden ||
      !navigator.onLine ||
      $("privacy-gate").open
    )
      throw new DOMException("Inactive", "AbortError");
  };
  const reportDesktop = panel.desktopRead();
  const run: Promise<number | undefined> = readGateways(
    force ? undefined : gatewayRevision,
  )
    .then(async (result) => {
      guard();
      if (!result) return;
      const selected = activeDesktop(owner);
      if (result.owner === selected.gateway + "/" + hex(selected.source.ed25519_pub))
        reportDesktop(selected.gateway);
      if (result.desktops && result.offices) {
        await applyDirectory(owner, result.desktops, result.offices, guard);
        guard();
        gatewayRevision = { owner: result.owner, revision: result.revision };
        await storeHints(owner, guard).catch(() => {});
      }
      return JSON.parse(shownHints ?? "[]").length;
    })
    .finally(() => {
      if (gatewayRead !== run) return;
      gatewayRead = undefined;
      if (gatewayDue) {
        gatewayDue = false;
        void refreshGateways().catch(() => {});
      }
    });
  gatewayRead = run;
  return run;
}
function stopHintRefresh() {
  hintSession++;
  refreshOffices.disabled = false;
  hintStatus.hidden = true;
}
async function refreshSuggestions() {
  if (
    !linked ||
    !dialog.open ||
    !$("office-settings").open ||
    refreshOffices.disabled
  )
    return;
  const session = hintSession,
    owner = linked,
    peer = recipient,
    epoch = routeEpoch;
  const current = () =>
    session === hintSession &&
    linked === owner &&
    !document.hidden &&
    !$("privacy-gate").open &&
    recipient === peer &&
    routeEpoch === epoch &&
    dialog.open &&
    $("office-settings").open;
  refreshOffices.disabled = true;
  hintStatus.hidden = false;
  hintStatus.textContent = t("Checking your computer…", "正在从电脑获取邮局…");
  try {
    let count = await refreshGateways(true);
    if (!current()) return;
    if (count === undefined) {
      const guard = () => {
        if (!current()) throw new DOMException("Inactive", "AbortError");
      };
      const offices = peer
        ? (
            await accountChat(
              peer,
              undefined,
              undefined,
              owner,
              undefined,
              undefined,
              guard,
            )
          ).offices
        : await legacyOfficeHints(owner, guard);
      if (!current()) return;
      count = await updateHints(offices);
    }
    if (current())
      hintStatus.textContent = count
        ? t("Office list updated.", "邮局列表已更新。")
        : t("Your computer has no suggested offices.", "电脑暂未推荐邮局。");
  } catch (error) {
    if (current())
      hintStatus.textContent =
        error instanceof ConnectionProblem
          ? t(
              "Couldn’t update the list. Open Mesh Talk on your paired computer, join its Wi-Fi and try again.",
              "更新失败。请在已配对电脑上打开 Mesh Talk，此设备连接同一 Wi-Fi 后重试。",
            )
          : describe(error);
  } finally {
    if (session === hintSession) refreshOffices.disabled = false;
  }
}
refreshOffices.onclick = refreshSuggestions;
// A lock wait, signing operation or earlier page can outlive its chat.
function inboxGuard(peer: Contact, via: Endpoint, epoch: number) {
  return () => {
    if (
      !active() ||
      sending ||
      recipient !== peer ||
      officeRoute !== via ||
      routeEpoch !== epoch
    )
      throw new DOMException("Conversation suspended", "AbortError");
  };
}
async function renderReplies(
  peer: Contact,
  remote: boolean,
  office?: Office,
  foreground = false,
  guard?: () => void,
) {
  const epoch = routeEpoch;
  const rows = remote
    ? await panel.watch(office, () =>
        replies(
          peer,
          true,
          office,
          false,
          foreground,
          (committed) => {
            if (
              recipient === peer &&
              epoch === routeEpoch &&
              officeRoute === office &&
              screen === "chat"
            )
              paint(committed);
          },
          guard,
        ),
      )
    : await replies(peer, false);
  if (
    recipient === peer &&
    screen === "chat" &&
    (!remote || officeRoute === office)
  ) {
    paint(rows);
    if (remote && rows.more && active() && epoch === routeEpoch)
      invalidate(office);
    if (!gatewayRevision && remote && !office && Array.isArray(rows.offices)) {
      // Invalid optional recommendations must never interrupt ordinary chat.
      await updateHints(rows.offices).catch(() => {});
      if (recipient !== peer || officeRoute !== office) return;
    }
    if (
      remote &&
      active() &&
      epoch === routeEpoch &&
      !sending &&
      !listener.ready(office)
    )
      rows.listen?.(longPoll);
    if (remote && active() && rows.presence)
      observe(
        peer.account,
        rows.presence === true ? Date.now() + 10000 : rows.presence,
      );
    if (remote) connection(active() ? rows.presence : undefined);
  }
}
let notified = false;
const dirty = new Map<string | undefined, Endpoint>();
let noticeStandby: Office | undefined;
// Only the authenticated socket opening emits "ready". Pongs and stale
// notifications from a previous conversation cannot promote a route.
let desktopReadyEpoch: number | undefined;
let gatewayTimer: number | undefined,
  gatewayNext = 0;
let directoryTimer: number | undefined;
const longPoll = longPollListener(() => invalidate(officeRoute));
function invalidate(office: Endpoint) {
  const pending = dirty.size;
  dirty.set(office?.key, office);
  notified = true;
  // Only a live send retry owns the timer. A paused submission must still
  // accept inbound wakeups, without granting permission to resend.
  const retryScheduled =
    !retry.hidden &&
    recoveryStep !== null &&
    recoveryStep < recoveryDelays.length;
  if (!pending && active() && !reading && !sending && !retryScheduled)
    schedule();
}
// Keep only recently opened, independently authorized mailbox scopes in RAM.
type MailEntry = { peer: Contact; offices: Set<string> };
const subscriptions = new Map<string, MailEntry>();
type PendingMail = { office: Office; mailbox: string; entry: MailEntry; tail?: number };
const otherMail = inboxQueue<PendingMail>(
  (item) => chatKey(item.entry.peer),
  readOther,
);
let activeMailbox: string | undefined,
  subscriptionOwner: string | undefined;
let inboxGeneration = 0;
let inboxLookup: ReturnType<typeof inboxIndex> | undefined;
const indexedMail = new Map<string, MailEntry>();
let knownInbox = new Map<string, Contact>();
function lookupInbox(binding: Binding) {
  if (!inboxLookup) {
    const current = () => linked === binding && inboxLookup === pending;
    const pending: ReturnType<typeof inboxIndex> = inboxIndex(
      binding,
      knownInbox,
      current,
    );
    inboxLookup = pending;
    void pending.then(
      (entries) => {
        if (current()) knownInbox = entries;
      },
      () => {
        if (current()) inboxLookup = undefined;
      },
    );
  }
  return inboxLookup;
}
function refreshInbox(previous: Contact[], contacts: Contact[]) {
  if (sameAddresses(previous, contacts)) {
    const profiles = new Map(contacts.map((p) => [p.device, p]));
    const refresh = (peer: Contact) => {
      const profile = profiles.get(peer.device);
      if (profile && profile.account === peer.account)
        Object.assign(peer, profile);
    };
    for (const entry of indexedMail.values()) refresh(entry.peer);
    void inboxLookup?.then(
      (entries) => entries.forEach(refresh),
      () => {},
    );
    return;
  }
  resetInboxIndex(true);
  scheduleLease();
}
function resetInboxIndex(retain = false) {
  if (!retain) knownInbox = new Map();
  inboxGeneration++;
  inboxLookup = undefined;
  indexedMail.clear();
}
async function accountHint(office: Office, mailbox: string, tail?: number, live = false) {
  const binding = linked;
  if (
    !binding ||
    document.hidden ||
    !navigator.onLine ||
    $("privacy-gate").open
  )
    return;
  const lookup = lookupInbox(binding);
  const peer = (await lookup).get(mailbox);
  if (
    !peer ||
    lookup !== inboxLookup ||
    linked !== binding ||
    !approvedDirectoryNodes().some(
      (o) => o.key === office.key && o.url === office.url,
    )
  )
    return;
  const entry = indexedMail.get(mailbox) ?? {
    peer,
    offices: new Set<string>(),
  };
  entry.offices.add(office.key);
  indexedMail.set(mailbox, entry);
  const key = office.key + mailbox;
  // A live wake has no cursor and must win over any catch-up hint.
  const queued = otherMail.get(key);
  if (!queued || !tail || (queued.tail && tail > queued.tail))
    otherMail.set(key, { office, mailbox, entry, tail }, live);
}
async function readOther(
  key: string,
  { office, mailbox, entry, tail }: PendingMail,
) {
  const peer = entry.peer;
  const guard = () => {
    if (
      document.hidden ||
      !navigator.onLine ||
      $("privacy-gate").open ||
      screen === "link" ||
      (subscriptions.get(mailbox) !== entry &&
        indexedMail.get(mailbox) !== entry) ||
      !entry.offices.has(office.key) ||
      (screen === "chat" &&
        recipient &&
        chatKey(recipient) === chatKey(peer))
    )
      throw new DOMException("Inactive", "AbortError");
  };
  // A long receipt upload must not delay the inbox preview. The final
  // projection also covers any later rows in this bounded page.
  function preview(rows: View) {
    guard();
    const last = rows.at(-1);
    if (!last) return;
    const prior = recents.get(chatKey(peer));
    const incoming = rows.filter((row) => !row.own).map((row) => row.id);
    const unread = incoming.filter(
      (id) => prior?.unread?.includes(id) || !prior?.incoming?.includes(id),
    );
    project(
      {
        ...prior,
        id: last.id,
        clock: last.clock,
        text: last.text.slice(0, 120),
        own: !!last.own,
        incoming,
        unread,
      },
      peer,
    );
    if (listVisible() && recents.get(chatKey(peer)) !== prior) {
      for (const row of contactList.querySelectorAll<HTMLElement>(
        ":scope > *",
      )) {
        const contact = contactPeers.get(row);
        if (contact && chatKey(contact) === chatKey(peer))
          updatePreview(row, peer);
      }
      if (recipient && chatKey(recipient) === chatKey(peer))
        updatePreview($("recent"), peer);
      orderContacts();
      tools.filter();
    }
  }
  try {
    guard();
    await loadRecents();
    guard();
    const rows = await replies(
      peer,
      true,
      { ...office, presence: false },
      false,
      false,
      preview,
      guard,
      true,
      tail,
    );
    guard();
    if (rows.more && !otherMail.get(key)) otherMail.set(key, { office, mailbox, entry });
    preview(rows);
  } catch (error) {
    if (!(error instanceof Error && error.name === "AbortError"))
      listener.retryRead(office, mailbox);
  }
}
const listener = officeListener(
  (office, event, mailbox, tail) => {
    if (
      office &&
      (event === "directory" || event === "ready") &&
      (event === "ready" || addressScope(office.url) === "lan") &&
      accountOffices.some((o) => o.key === office.key && o.url === office.url)
    ) {
      pendingNearby.set(office.key, office);
      if (!nearbyTimer)
        nearbyTimer = setTimeout(() => {
          nearbyTimer = undefined;
          void drainNearby();
        }, 1200);
      if (event === "directory") return;
    }
    if (
      event !== "directory" &&
      mailbox &&
      (mailbox !== activeMailbox || screen === "choose")
    ) {
      if (
        office &&
        (event === "push" || event === "inbox" ||
          !subscriptions.has(mailbox))
      ) {
        void accountHint(office, mailbox, tail, event === "push").catch(() =>
          listener.retryRead(office, mailbox),
        );
        return;
      }
      const entry = subscriptions.get(mailbox) ?? indexedMail.get(mailbox);
      if (
        office &&
        entry?.peer !== accountEndpoint &&
        entry?.offices.has(office.key)
      ) {
        otherMail.set(office.key + mailbox, { office, mailbox, entry });
      }
      return;
    }
    if (!office && (event === "ready" || event === "directory")) {
      if (!gatewayTimer)
        gatewayTimer = setTimeout(
          () => {
            gatewayTimer = undefined;
            gatewayNext = performance.now() + 10000;
            void refreshGateways().catch(() => {});
          },
          event === "ready"
            ? 1200
            : Math.max(1200, gatewayNext - performance.now()),
        );
    }
    if (!office && (event === "directory" ||
        (event === "ready" && $("contact-hint").dataset.state === "failed" &&
          $("contact-hint").hasAttribute("data-unreachable")))) directoryDue = true;
    if (
      ((!office && event === "ready" && directoryDue) ||
        event === "directory" ||
        (!office &&
          event === "ready" &&
          (desktops.length || $("contact-hint").dataset.cached === "true") &&
          screen === "choose") ||
        (!office && event === "changed" && screen === "choose")) &&
      !directoryTimer
    ) {
      directoryTimer = setTimeout(() => {
        directoryTimer = undefined;
        if (directoryDue && listener.ready(undefined)) {
          flushDirectoryChange();
        } else if (
          screen === "choose" &&
          !document.hidden &&
          !dialog.open &&
          !$("privacy-gate").open &&
          !reloadContacts.disabled
        ) {
          directoryDue = false;
          void loadContacts(true);
        }
      }, 1200);
    }
    if (!recipient || event === "directory") return;
    if (!office && event === "ready" && officeRoute && active())
      desktopReadyEpoch = routeEpoch;
    if (office?.key === officeRoute?.key) longPoll.reset();
    invalidate(office);
  },
  (office, ready, rtt, failure) => {
    if (!office && desktops.length) updateNodes(false);
    if (office && !ready && nearby.delete(office.key)) setBaseHints(baseHints);
    if (office && !document.hidden && navigator.onLine && linked && !$("privacy-gate").open &&
        allowedOffice(office) && (ready || failure === "disconnected" ||
          (failure instanceof ConnectionProblem && (!failure.status || [502,503,504].includes(failure.status)))))
      void endpoints.probe(office, !ready);
    const dropped = panel.live(office, ready, rtt);
    // A revoked device may never get another ready event. Revalidate the
    // visible projection once on disconnect, not on every reconnect attempt.
    if (dropped && !office) {
      desktopView = undefined;
      directoryDue = true;
      if (screen === "choose" && !directoryTimer) flushDirectoryChange();
    }
    if (ready && office && office.key === officeRoute?.key) showCall();
    if (
      dropped &&
      office?.key === officeRoute?.key &&
      active() &&
      !reading &&
      !sending &&
      retry.hidden
    )
      schedule(1000);
  },
  (projection, expires) => {
    if (document.hidden || !navigator.onLine || $("privacy-gate").open || !linked) return;
    if (desktopView?.projection !== projection) {
      // A reconnect may have raced the first verified directory page.
      if (!directoryRead && !directoryTimer && !reloadContacts.disabled) {
        directoryDue = true;
        flushDirectoryChange();
      }
      return;
    }
    for (const id of desktopView.online) observe(id, expires);
    scheduleOnline();
    if (active() && recipient && desktopView.online.has(recipient.account)) connection(expires);
  },
);
desktopSelector((binding) => {
  if (
    !linked ||
    linked.gateway !== binding.gateway ||
    hex(linked.source.ed25519_pub) !== hex(binding.source.ed25519_pub) ||
    hex(linked.certificate.signature) !== hex(binding.certificate.signature)
  )
    return binding;
  const id = listener.desktopId();
  return desktops.find((d) => hex(d.source.ed25519_pub) === id) ?? binding;
});
let showCall = () => {};
async function maintainLinks(
  peer: Contact,
  binding: Binding,
  current: () => boolean,
) {
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, peer);
  const sameAccount =
    peer.account ===
    (await fingerprint(
      "mesh-talk-account-v1",
      Uint8Array.from(binding.certificate.account_ed25519_pub),
    ));
  if (!current() || binding !== linked) return;
  const account = hex(binding.certificate.account_ed25519_pub),
    mailbox = hex(box.id);
  const owner = hex(binding.certificate.signature);
  if (subscriptionOwner !== owner) {
    resetInboxIndex();
    subscriptions.clear();
    subscriptionOwner = owner;
  }
  const nodes = approvedDirectoryNodes();
  activeMailbox = mailbox;
  showCall = () => {
    if (
      !sameAccount ||
      !current() ||
      screen !== "chat" ||
      !officeRoute ||
      binding !== linked
    )
      return;
    const socket = listener.callSession(officeRoute, mailbox);
    if (socket) voice.select({ office: officeRoute, peer, device, socket });
  };
  subscriptions.delete(mailbox);
  subscriptions.set(mailbox, {
    peer,
    offices: new Set(nodes.map((o) => o.key)),
  });
  if (subscriptions.size > 3)
    subscriptions.delete(required(subscriptions.keys().next().value));
  listener.sync(
    [
      ...desktopRoutes(binding),
      ...nodes.map((office) => {
        const boxes = [...subscriptions]
          .filter(([, entry]) => entry.offices.has(office.key))
          .map(([id]) => id)
          .sort();
        return {
          office,
          mailbox,
          url: office.url,
          scope: owner,
          recent: boxes.join(""),
          requireLiveScope: peer !== accountEndpoint && sameAccount && officeRoute?.key === office.key,
          watchRevision: inboxGeneration,
          bias: 60,
          async proof(signal: AbortSignal, live: (enabled: boolean) => void) {
            let multi = false;
            const sign = (id: string) =>
              mailProof(
                {
                  ...office,
                  signal,
                  live,
                  pushMail: true,
                  inbox: async () => {
                    const lookup = lookupInbox(binding);
                    const entries = await lookup;
                    if (
                      signal.aborted ||
                      lookup !== inboxLookup ||
                      binding !== linked
                    )
                      throw new DOMException("Inactive", "AbortError");
                    return entries.keys();
                  },
                  multiplex: (value) => (multi = value),
                },
                device,
                account,
                id,
                "events",
                '{"subscribe":true}',
              );
            const first = await sign(mailbox);
            if (
              first &&
              first.packet === '{"subscribe":true}' &&
              multi &&
              boxes.length > 1
            ) {
              const also = await Promise.all(
                boxes
                  .filter((id) => id !== mailbox)
                  .map((id) => sign(id).catch(() => undefined)),
              );
              first.also = also.filter((proof) => proof !== undefined);
            }
            return first;
          },
        };
      }),
    ],
    officeRoute,
  );
  showCall();
}
function suspendListener() {
  linkGeneration++;
  stopLease();
  desktopView = undefined;
  directoryDue = !!linked;
  desktopReadyEpoch = undefined;
  resumeTarget = undefined;
  clearTimeout(accountRetry);
  directoryRead = undefined;
  showCall = () => {};
  voice.reset();
  listener.reset();
  resetInboxIndex();
  subscriptions.clear();
  otherMail.clear();
  activeMailbox = undefined;
  longPoll.reset();
  dirty.clear();
  noticeStandby = undefined;
  nearbySession++;
  clearTimeout(nearbyTimer);
  nearbyTimer = undefined;
  pendingNearby.clear();
  nearby.clear();
  if (linked && shownHints !== JSON.stringify(baseHints))
    renderHints(baseHints);
  clearTimeout(gatewayTimer);
  gatewayTimer = undefined;
  gatewayDue = false;
  gatewayRead = undefined;
  clearTimeout(directoryTimer);
  directoryTimer = undefined;
  notified = false;
}
async function returnToComputer(rows: View) {
  officeRoute = undefined;
  nextProbe = Date.now() + 30000;
  updateNodes();
  longPoll.reset();
  voice.reset();
  routeEpoch++;
  paint(rows);
  connection(rows.presence);
  await saveRoute();
  scheduleLease();
  if (!directoryTimer) flushDirectoryChange();
}
async function readStandby(target: Contact, via: Endpoint, epoch: number) {
  const guard = inboxGuard(target, via, epoch);
  for (const [id, office] of dirty) {
    if (id === via?.key) continue;
    guard();
    dirty.delete(id);
    // A verified device-subscription hint also works during WSS recovery.
    // Spend one normal authenticated HTTP read without switching routes.
    const fromNotice = office && office.key === noticeStandby?.key &&
      office.url === noticeStandby.url;
    if (fromNotice) noticeStandby = undefined;
    const httpOnly = office && listener.httpOnly(office) && allowedOffice(office);
    if (!fromNotice && !httpOnly && !listener.ready(office)) continue;
    const observed = listener.desktopId();
    const restored = !office && desktopReadyEpoch === epoch;
    if (!office) desktopReadyEpoch = undefined;
    try {
      const rows = await panel.watch(office, () =>
        replies(target, true, office, false, false, undefined, guard, true),
      );
      guard();
      listener.result(office, true, observed);
      if (rows.more) invalidate(office);
      // Reuse the signed conversation read that a returning computer already
      // triggered. A socket handshake alone is never delivery or access proof.
      if (
        !office &&
        via &&
        backupOffice &&
        retry.hidden &&
        (restored ||
          (Date.now() >= nextProbe &&
            listener.cost(undefined) <= listener.cost(via) + 75))
      ) {
        nextProbe = Date.now() + 30000;
        const pinned = await hasOfficeWork(target, via);
        guard();
        if (
          !pinned &&
          listener.ready(undefined) &&
          listener.desktopId() === observed
        )
          return returnToComputer(rows);
      }
      paint(rows);
      if (
        office && !fromNotice && !httpOnly &&
        retry.hidden &&
        listener.ready(via) &&
        Date.now() >= nextProbe &&
        listener.better(office, via) &&
        !(await hasOfficeWork(target, officeRoute))
      ) {
        guard();
        await useBackup(office);
      }
    } catch (error) {
      if (error instanceof Error && error.name === "AbortError") return;
      if (routeUnavailable(error)) listener.result(office, false, observed);
      if (office && activeMailbox) listener.retryRead(office, activeMailbox);
      // An unavailable standby cannot fail the primary route.
    }
    break;
  }
}
window.addEventListener("pagehide", suspendListener);
function active() {
  return (
    screen === "chat" &&
    !dialog.open &&
    !$("privacy-gate").open &&
    !document.hidden &&
    navigator.onLine
  );
}
function schedule(readAfter = delay) {
  clearTimeout(timer);
  if (
    !recipient ||
    reading ||
    sending ||
    screen !== "chat" ||
    dialog.open ||
    document.hidden
  )
    return;
  // A paused or exhausted send cannot monopolize the foreground inbox.
  // Keep one deadline. Reads never grant permission to retry a paused row.
  if (
    !retry.hidden &&
    recoveryStep !== null &&
    recoveryStep < recoveryDelays.length
  ) {
    const target = recipient,
      epoch = routeEpoch;
    timer = setTimeout(() => {
      if (
        recipient !== target ||
        epoch !== routeEpoch ||
        retry.hidden ||
        recoveryStep === null ||
        document.hidden ||
        dialog.open ||
        screen !== "chat"
      )
        return;
      recoveryStep++;
      // Wi-Fi can recover without an online event in a suspended web app.
      if (navigator.onLine) send(undefined, true);
      else schedule();
    }, recoveryDelays[recoveryStep]);
  } else if (active())
    timer = setTimeout(
      () => check(),
      notified || dirty.size
        ? 150
        : listener.ready(officeRoute) && readAfter === delay
          ? 60000
          : officeRoute?.presence
            ? Math.min(6000, readAfter)
            : readAfter,
    );
}
async function restoreDesktop(
  target: Contact,
  via: Endpoint,
  epoch: number,
  now: boolean,
) {
  if (!via || !backupOffice || (!now && Date.now() < nextProbe)) return;
  if (
    !now &&
    listener.ready(via) &&
    listener.ready(undefined) &&
    listener.cost(undefined) > listener.cost(via) + 75
  )
    return;
  const current = () =>
    recipient === target &&
    officeRoute === via &&
    routeEpoch === epoch &&
    active() &&
    !sending;
  if (!current()) return;
  nextProbe = Date.now() + 30000;
  if ((await hasOfficeWork(target, officeRoute)) || !current()) return;
  // Only an authenticated, authorized conversation read can restore the desktop.
  // A TLS response or an identity challenge alone is insufficient.
  let rows;
  try {
    rows = await panel.watch(undefined, () =>
      replies(
        target,
        true,
        undefined,
        false,
        false,
        undefined,
        inboxGuard(target, via, epoch),
      ),
    );
  } catch {
    return;
  }
  if (!current() || (await hasOfficeWork(target, officeRoute)) || !current())
    return;
  await returnToComputer(rows);
}
async function check(now = false) {
  if (!recipient || !active() || reading || sending) return;
  clearTimeout(timer);
  const target = recipient;
  const via = officeRoute;
  const epoch = routeEpoch;
  const observed = listener.desktopId();
  const onlyStandby = !now && dirty.size && !dirty.has(via?.key);
  // Drain a returning desktop before waiting on a possibly stalled office.
  // Keep the office notification until its own inbox has been read.
  const returningPC =
    !now &&
    via &&
    desktopReadyEpoch === epoch &&
    dirty.has(undefined) &&
    listener.ready(undefined);
  if (!returningPC) dirty.delete(via?.key);
  if (via && noticeStandby?.key === via.key) noticeStandby = undefined;
  notified = false;
  refresh.toggleAttribute("data-automatic", !now);
  reading = refresh.disabled = true;
  const last = $("reply-list").lastElementChild;
  try {
    if (onlyStandby || returningPC) {
      await readStandby(target, via, epoch);
      return;
    }
    try {
      await renderReplies(
        target,
        true,
        via,
        now,
        inboxGuard(target, via, epoch),
      );
      listener.result(via, true, observed);
      await restoreDesktop(target, via, epoch, now);
    } catch (error) {
      if (
        epoch === routeEpoch &&
        via &&
        backupOffice &&
        // A saturated office cannot service reads. Probe only our paired
        // desktop, still respecting pending custody and signed history.
        (routeUnavailable(error) || httpStatus(error) === 429)
      ) {
        await restoreDesktop(target, via, epoch, now);
        if (!officeRoute && recipient === target) return;
      }
      if (
        epoch !== routeEpoch ||
        recipient !== target ||
        via !== officeRoute ||
        sending ||
        !active()
      )
        return;
      if (error instanceof Error && error.name === "AbortError") return;
      // A denial must not make a later standby read look like a faster route.
      if (!routeUnavailable(error)) throw error;
      listener.result(via, false, observed);
      if (!backupOffice) throw error;
      await readBackup(target, via, epoch, error);
    }
    if (recipient === target) {
      if (
        epoch === routeEpoch &&
        via === officeRoute &&
        retry.hidden &&
        listener.ready(via) &&
        Date.now() >= nextProbe
      ) {
        const best = listener.rank(backups)[0];
        if (
          best &&
          best.key !== via?.key &&
          listener.ready(best) &&
          listener.better(best, via)
        )
          invalidate(best);
      }
      if (epoch === routeEpoch && via === officeRoute)
        lastRead = { key: chatKey(target), epoch, at: performance.now() };
      delay =
        last === $("reply-list").lastElementChild
          ? Math.min(30000, delay * 2)
          : 5000;
      if (retry.hidden && !sending && status.textContent !== rejectedEdit)
        chatStatus("");
    }
  } catch (error) {
    if (error instanceof Error && error.name === "AbortError") return;
    if (recipient === target && retry.hidden && !sending && active()) {
      connection();
      if (
        error instanceof Error &&
        "retryRequired" in error &&
        error.retryRequired
      ) {
        retry.hidden = false;
        recoveryStep = null;
      }
      // An automatic repair can fail while a second path is coming up.
      // Only interrupt a reader for a manual check or an actionable failure.
      if (
        now ||
        !retry.hidden ||
        !(error instanceof ConnectionProblem && !error.status)
      )
        chatStatus(chatProblem(error));
    }
    delay = 30000;
  } finally {
    reading = false;
    refresh.disabled = !!sending;
    refresh.removeAttribute("data-automatic");
    if (active() && target === recipient && epoch === routeEpoch && !dirty.size) {
      const other = listener.nextHttpStandby(via);
      if (other && allowedOffice(other)) invalidate(other);
    }
    finishChatWork();
  }
}
// Only offices can submit the exact same sealed event. The outbox intersects
// these currently trusted routes with each envelope's original approvals.
async function submitOffices(
  via: Office,
  choices: Office[],
  peer: Parameters<typeof deliverPending>[1],
  current: () => boolean,
  eventIds?: string[],
  explicitRetry = false,
) {
  // Recovery can concern a different recipient from the open chat.
  const routes = submissionRoutes(via, listener.rank(choices, !eventIds),
    allowedOffice, officeRetryDelay, listener.ready);
  let last: unknown;
  for (const [index, office] of routes.entries()) {
    if (!current()) return 0;
    if (!allowedOffice(office)) continue;
    try {
      const started = performance.now();
      const count = await panel.watch(office, () =>
        deliverPending(office, peer, {
          current: () => current() && allowedOffice(office), eventIds, explicitRetry,
          // A route without a watch can still accept HTTPS. Bound its turn
          // only when the same envelope can use another approved office.
          remainingOffices: listener.ready(office) ? undefined : routes.slice(index + 1),
        }),
      );
      if (count) {
        listener.result(office, true, undefined, (performance.now() - started) / count);
        if (!eventIds && office.key !== via.key && current() && via === officeRoute)
          await useBackup(office);
        return count;
      }
    } catch (error) {
      if (!temporaryDeliveryFailure(error)) throw error;
      listener.result(office, false);
      last = error;
    }
  }
  if (last) throw last;
  return 0;
}
// Resume the account queue without navigating or marking any chat read.
let accountRetry: number | undefined;
let recovering = false,
  recoverAgain = false;
async function recoverAccount(step = 0) {
  clearTimeout(accountRetry);
  const binding = linked;
  const access = restrictions;
  const visible = () =>
    access === restrictions && binding === linked &&
    screen !== "link" &&
    !document.hidden &&
    navigator.onLine &&
    !$("privacy-gate").open;
  if (!binding || !visible()) return;
  if (recovering) {
    recoverAgain = true;
    return;
  }
  recovering = true;
  let retryLater = false;
  try {
    let blocked: string | undefined;
    let unavailableDesktop: string | undefined;
    for (const {
      peer,
      officeKey,
      fallbackKey,
      eventIds,
    } of await pendingDestinations(binding)) {
      const current = () =>
        visible() &&
        !(recipient?.device === peer.device && (sending || screen === "chat"));
      if (!current() || blocked === peer.device) continue;
      blocked = peer.device;
      try {
        const choice = await localPreference<OfficeChoice>(
          "route/" + peer.account + "/" + peer.device,
        );
        const offices = orderedOffices(
          [...(choice?.backups ?? []), choice?.office, ...accountOffices],
          choice?.backup,
        );
        // The outbox authorizes each envelope separately. A disabled key may
        // only fall through to an already approved alternative for that row.
        const via = offices.find((o) => o.key === officeKey) ??
          (officeKey && restrictions.some(r => r.key === officeKey) ? offices[0] : undefined);
        if (officeKey && !via) continue;
        const backup = offices.find((o) => o.key === fallbackKey);
        // Run the preflight under the outbox lock so a denied challenge
        // pauses the same durable intent as a denied submission.
        const desktop = activeDesktop(binding);
        let useBackup =
          !via && !!backup && desktop.gateway === unavailableDesktop;
        const probe =
          !via && backup
            ? async () => {
                try {
                  await gatewayChallenge(desktop, 3000);
                  return true;
                } catch (error) {
                  if (!(error instanceof ConnectionProblem) || error.status)
                    throw error;
                  unavailableDesktop = desktop.gateway;
                  useBackup = true;
                  return false;
                }
              }
            : undefined;
        if (!current()) continue;
        let count = useBackup
          ? 0
          : via
            ? await submitOffices(via, offices, peer, current, eventIds)
            : await deliverPending(undefined, peer, { current, eventIds, probe });
        if (useBackup && backup && current())
          count += await submitOffices(backup, offices, peer, current, eventIds);
        if (count === eventIds.length) blocked = undefined;
        else retryLater = true;
        if (
          count &&
          current() &&
          recipient?.device === peer.device &&
          screen === "choose"
        )
          await restoreRetry(recipient);
      } catch (error) {
        if (temporaryDeliveryFailure(error)) retryLater = true;
      }
    }
  } catch {
    // The durable queue remains available on the next foreground event.
  } finally {
    recovering = false;
    if (recoverAgain) {
      recoverAgain = false;
      void recoverAccount();
    } else if (visible() && retryLater && step < recoveryDelays.length)
      accountRetry = setTimeout(
        () => void recoverAccount(step + 1),
        recoveryDelays[step],
      );
  }
}
// Coalesce foreground/network changes during a read or send. Otherwise a
// successful fallback read can defer a newly available PC until the next poll.
let resumeTarget: Contact | undefined;
function finishChatWork() {
  if (reading || sending) return;
  const target = resumeTarget;
  resumeTarget = undefined;
  if (target && target === recipient && active()) resumeChat(true);
  else schedule();
}
function resumeChat(now = false) {
  void recoverAccount();
  if (screen === "choose") return;
  if (!active() || !recipient) return;
  if (sending || reading) {
    if (now) resumeTarget = recipient;
    return;
  }
  resumeTarget = undefined;
  if (retry.hidden || recoveryStep === null) check(now);
  else {
    recoveryStep = 0;
    send(undefined, true);
  }
}
refresh.onclick = () => {
  if (dialog.open) dialog.close();
  historyCheck = undefined;
  check(true);
};
document.addEventListener("visibilitychange", () => {
  historyCheck = undefined;
  if (document.hidden) {
    officeSetup.reset();
    endpoints.reset();
    resetEdge();
    tools.cancelInteraction();
    discovery = undefined;
    suspendListener();
    savePosition();
    void flushDraft();
  }
  connection();
  if (!document.hidden) {
    notices?.resume();
    if (
      linked &&
      screen === "choose" &&
      !reloadContacts.disabled &&
      !dialog.open &&
      !$("privacy-gate").open &&
      $("contact-hint").dataset.state === "failed"
    )
      void loadContacts();
    resumeLink();
    void refreshDraft();
    void resumeSentHistory(linked).catch(() => {});
  }
  clearTimeout(timer);
  resumeChat(true);
  discoverAccountOffices();
});
window.addEventListener("offline", () => {
  officeSetup.reset();
  notices?.resume();
  discovery = undefined;
  suspendListener();
  historyCheck = undefined;
  lastRead = undefined;
  panel.reset();
  connection();
  clearTimeout(timer);
});
window.addEventListener("online", () => {
  officeSetup.reset();
  notices?.resume();
  void resumeSentHistory(linked).catch(() => {});
  panel.reset();
  endpoints.reset();
  listener.networkChanged();
  listener.report();
  if (!directoryTimer) flushDirectoryChange();
  connection();
  resumeChat(true);
  discoverAccountOffices();
});
function resize() {
  const pinned = $("lookup").hidden && tools.nearEnd();
  field.style.height = "auto";
  field.style.height = field.scrollHeight + 2 + "px";
  $("send").disabled = !field.value.trim() || !!sending;
  if (pinned) $("history").scrollTop = $("history").scrollHeight;
  tools.update();
}
$("greet").onclick = () => {
  if (!field.value) {
    field.value = $("greet").textContent;
    editMessage();
  }
  field.focus();
};
let rejectedEdit: string | undefined;
function clearEditError() {
  if (rejectedEdit && status.textContent === rejectedEdit) chatStatus("");
  rejectedEdit = undefined;
}
field.oninput = editMessage;
function editMessage() {
  clearEditError();
  if (recipient && editor) {
    editor.quote = $("quote").hidden ? "" : $("excerpt").textContent;
    remember(drafts, recipient, field.value || editor.quote);
    field.setAttribute("data-saving", "");
    editor.text = field.value;
    editor.dirty = true;
    clearTimeout(draftTimer);
    draftTimer = setTimeout(flushDraft, 200);
  }
  resize();
}
field.onkeydown = (event) => {
  if (
    event.key === "Enter" &&
    !event.shiftKey &&
    !event.isComposing &&
    matchMedia("(pointer:fine)").matches
  ) {
    event.preventDefault();
    if (!$("send").disabled) $("compose").requestSubmit();
  }
};
function releaseSendControls() {
  sending = undefined;
  $("send").removeAttribute("aria-busy");
  $("return").disabled = $("chat").inert;
  $("relink").disabled = $("office-delivery").disabled = false;
  refresh.disabled = reading;
  field.readOnly = $("discard").disabled = $("quote-message").disabled = false;
  resize();
}
async function send(text?: string, automatic = false) {
  if (sending || !recipient || contactList.inert) return;
  resetEdge();
  if (!automatic) recoveryStep = 0;
  let waitingForNetwork = false;
  const target = recipient;
  clearTimeout(timer);
  // A reconnect may retry for several network deadlines. Protect only
  // conflicting operations. Both panes still need local settings and help.
  const turn = (sending = { committing: !!text });
  $("return").disabled = turn.committing;
  $("send").disabled =
    refresh.disabled =
    $("relink").disabled =
    $("office-delivery").disabled =
      true;
  retry.hidden = true;
  chatStatus("");
  $("send").setAttribute("aria-busy", "true");
  let queued = !text;
  try {
    if (text) {
      // Keep the text and quote a single edit until the local transaction
      // settles. Unlock before any network await so a new draft can start.
      field.readOnly =
        $("discard").disabled =
        $("quote-message").disabled =
          true;
      const submission = tools.submission(text);
      await flushDraft();
      const owner = editor;
      const submit = writes.then(async () => {
        // A known outage must not pin a new message to the failed office.
        // Keep the local commit independent of any network preflight.
        const via = officeRoute;
        const candidate = via && listener.rank(backups).find(o =>
          o.key !== via.key && listener.better(o, via));
        if (via && candidate && (officeRetryDelay(via) || Date.now() >= nextProbe) &&
            !(await hasOfficeWork(target, via)) &&
            target === recipient && via === officeRoute && active()) {
          if (listener.better(candidate, via)) await useBackup(candidate);
        }
        // A failed flush can leave an older revision of this same edit.
        // queueText compares that revision inside its enqueue transaction.
        const clear = owner?.text === text;
        await queueText(
          target,
          submission.text,
          officeRoute,
          clear ? owner : undefined,
          backupOffice && listener.rank(backups).map((o) => o.key),
        );
        if (clear) {
          owner.generation++;
          if (owner.dirty) owner.pendingRefresh = true;
          owner.revision = undefined;
          owner.saved = owner.savedQuote = "";
          announceDraft(owner);
          owner.dirty = field.value !== text;
        }
      });
      writes = submit.catch(() => {});
      await submit;
      submission.committed();
      if (editor && $("quote").hidden) editor.quote = "";
      queued = true;
      if (field.value === text) {
        field.value = "";
        drafts.delete(chatKey(target));
        if (editor) {
          editor.text = editor.quote = "";
          editor.dirty = false;
        }
        field.removeAttribute("data-saving");
        draftWarning.textContent = "";
      }
      field.readOnly =
        $("discard").disabled =
        $("quote-message").disabled =
          false;
      resize();
      paint(await replies(target, false), true);
      turn.committing = $("return").disabled = false;
    }
    if (
      !officeRoute &&
      backupOffice &&
      backups.length === 1 &&
      !navigator.onLine
    )
      await useBackup();
    if (sending !== turn) return;
    if (!navigator.onLine) {
      waitingForNetwork = true;
      throw Error(
        t(
          "Offline. We'll retry when you're back online.",
          "当前离线，联网后会重试。",
        ),
      );
    }
    const via = officeRoute;
    const explicitRetry = !automatic && !text;
    const probe =
      !via && backupOffice
        ? async () => {
            try {
              await gatewayChallenge(activeDesktop(required(linked)), 3000);
              return true;
            } catch (error) {
              if (sending !== turn || !(await failover(error))) throw error;
              return false;
            }
          }
        : undefined;
    const current = () => sending === turn && target === recipient && active();
    if (via) await submitOffices(via, backups, target, current, undefined, explicitRetry);
    else await panel.watch(undefined, () =>
      deliverPending(undefined, target, { explicitRetry, probe }),
    );
    if (sending !== turn) return;
    if (probe && officeRoute)
      await submitOffices(officeRoute, backups, target, current, undefined, explicitRetry);
    if (sending !== turn) return;
    if (await pendingWork(target, officeRoute))
      throw Error(
        t(
          "Message saved. Check connection settings before retrying.",
          "消息已保存，请在聊天详情中检查连接后重试。",
        ),
      );
    if (sending === turn) delay = 5000;
  } catch (error) {
    if (sending !== turn) return;
    if (queued && httpStatus(error) === 403 && officeRoute) {
      const pending = await pendingWork(target, officeRoute).catch(() => true);
      if (sending !== turn || target !== recipient || !pending) return;
    }
    chatStatus(chatProblem(error, queued));
    if (!queued) rejectedEdit = status.textContent;
    retry.hidden = !queued;
    const transient = waitingForNetwork || temporaryDeliveryFailure(error);
    if (!queued || !transient) recoveryStep = null;
    else if (
      error instanceof ConnectionProblem &&
      navigator.onLine &&
      (recoveryStep ?? 0) < recoveryDelays.length
    )
      chatStatus(
        t("Reconnecting… Your message is saved.", "正在重连，消息已保存。"),
      );
  } finally {
    if (sending === turn) {
      releaseSendControls();
      if (editor?.pendingRefresh) void refreshDraft();
      try {
        await renderReplies(target, false);
      } catch (error) {
        if (recipient === target && !sending)
          chatStatus(describe(error, !!officeRoute));
      }
      finishChatWork();
      consumeNotification();
    }
  }
}
$("send").onpointerdown = (event) => {
  if (document.activeElement === field) event.preventDefault();
};
retry.onclick = () => send();
$("compose").onsubmit = (event) => {
  event.preventDefault();
  if (field.value.trim()) send(field.value);
};
connection();
const officeStatus = $("office-status");
function revealOfficeStatus() {
  if (dialog.open && $("office-settings").open)
    officeStatus.scrollIntoView({ block: "nearest" });
}
const urlField = $("office-url"),
  keyField = $("office-key");
const officeSetup = connectionSetup(t, {
  scan: $("camera"),
  review(office) {
    if (urlField.readOnly) return;
    urlField.value = office.url;
    keyField.value = office.key;
    $("office-guide").hidden = true;
  },
  async test(office, active) {
    const target = accountEndpoint ?? recipient;
    const binding = linked;
    const current = () => active() && binding === linked &&
      target === (accountEndpoint ?? recipient) && allowedOffice(office);
    if (!binding || !target || !current()) throw Error(t("Open a chat to check access.", "请打开聊天后检测权限。"));
    const request = await officeRequest(target, { ...office, probe: true, accountOnly: true }, current, true);
    if (!current() || !await request("read")) throw new ConnectionProblem(office.url, 403);
  },
  failure: error => httpStatus(error) === 403
    ? t("Ask the operator for account access, then check again.", "请向管理员申请账号权限后重试。")
    : describe(error, true),
});
function refreshSetup() {
  const shared = hostedOffice(new URL("./", location.href).href);
  officeSetup.show(savedOffices.filter(allowedOffice), accountOffices.filter(allowedOffice),
    shared && allowedOffice(shared) ? shared : undefined);
}
const officePicker = $("offices");
const manager = $("office-manager") as HTMLDialogElement;
const officeChanges = window.BroadcastChannel
  ? new BroadcastChannel("mesh-talk-pwa/office-settings") : undefined;
let officeRevision = 0;
async function restoreOfficePicker() {
  const selected = await localPreference<Office>("post-office");
  const list = ((await localPreference<Office[]>("office-list")) ?? (selected ? [selected] : []))
    .filter(allowedOffice);
  const current = list.find(o => o.key === selected?.key) ?? list[0];
  if (current) return showOffices(list, current);
  savedOffices = [];
  configureEndpoints();
  selectedOffice = undefined;
  officePicker.replaceChildren();
  $("office-picker").hidden = $("office-actions").hidden = true;
  $("transfer-host").textContent = "";
  updateNodes();
}

async function refreshOfficeSettings(binding: Binding): Promise<void> {
  const revision = ++officeRevision;
  const peer = recipient;
  const [access, account, stored] = await Promise.all([
    readRestrictions(),
    localPreference<Office[]>(accountOfficeKey(binding)),
    peer && localPreference<OfficeChoice>("route/" + peer.account + "/" + peer.device),
  ]);
  if (binding !== linked || revision !== officeRevision) return;
  if (peer !== recipient) return refreshOfficeSettings(binding);
  const previous = officeRoute;
  applyRestrictions(access);
  discovery = undefined;
  stopHintRefresh();
  routeEpoch++;
  longPoll.reset();
  if (noticeStandby && !allowedOffice(noticeStandby)) noticeStandby = undefined;
  accountOffices = (account ?? []).filter(allowedOffice);
  const choice = availableChoice(stored);
  officeRoute = previous && allowedOffice(previous) ? previous : choice.office;
  if (previous && previous !== officeRoute) voice.reset();
  backups = orderedOffices([...choice.backups, officeRoute, ...accountOffices], choice.backup);
  backupOffice = backups[0];
  $("transit").open = false;
  $("transit").hidden = !transitOffice();
  $("setup-result").hidden = true;
  clearTrust();
  setBaseHints(baseHints);
  if (shownHints) renderHints(JSON.parse(shownHints));
  await restoreOfficePicker();
  if (binding !== linked || revision !== officeRevision) return;
  showRoute();
  connection();
  scheduleLease();
  if (peer && recipient === peer) await restoreRetry(peer);
  schedule();
  void recoverAccount();
}
if (officeChanges) officeChanges.onmessage = () => {
  if (linked) void refreshOfficeSettings(linked).catch(() => {
    $("office-result").textContent = t("Reload to check changes from another window.", "请重新打开应用，核对其他窗口的更改。");
    $("office-result").hidden = false;
  });
};

// Custom domains can use split DNS. Only an explicit verified pairing
// with a LAN address makes one an alternate path for that office.
function remoteAddress(url: string) {
  return ["unknown", "public"].includes(addressScope(url));
}
function alternateScope(url: string) {
  const scope = addressScope(url);
  return scope === "lan" ? "public" : remoteAddress(url) ? "lan" : undefined;
}

function manageOffice(office: Office, anchor: HTMLButtonElement) {
  const binding = linked;
  if (!binding || manager.open) return;
  const enabled = allowedOffice(office);
  const host = new URL(office.url).host;
  const toggle = $("managed-toggle") as HTMLButtonElement;
  const remove = $("managed-delete") as HTMLButtonElement;
  const cancel = $("managed-cancel") as HTMLButtonElement;
  const scope = $("managed-scope");
  const result = $("office-result");
  const error = $("managed-error");
  const heading = $("managed-title");
  error.hidden = result.hidden = true;
  heading.textContent = t("Manage post office", "管理邮局");
  const saved = savedOffices.find(o => o.key === office.key);
  const naming = $("managed-label") as HTMLDetailsElement;
  const nameForm = $("label-form") as HTMLFormElement;
  const label = $("office-label") as HTMLInputElement;
  naming.hidden = !enabled || !saved;
  naming.open = false;
  label.value = saved?.label ?? "";
  nameForm.onsubmit = async function rename(event) {
    event.preventDefault();
    if (naming.hidden || cancel.disabled || !manager.open) return;
    const value = label.value.trim();
    if (value.length > 40 || /[\u0000-\u001f\u202a-\u202e\u2066-\u2069]/u.test(value)) {
      error.textContent = t("Choose a shorter name without control characters.", "请使用不含控制字符的简短名称。");
      error.hidden = false;
      return;
    }
    cancel.disabled = toggle.disabled = join.disabled = remove.disabled = true;
    try {
      await officeWrite(async () => {
        const list = (await localPreference<SavedOffice[]>("office-list")) ?? [];
        const entry = list.find(o => o.key === office.key);
        if (!entry || entry.label !== saved?.label || nameForm.onsubmit !== rename ||
            !manager.open || linked !== binding || document.hidden || $("privacy-gate").open)
          throw Error();
        if (value) entry.label = value;
        else delete entry.label;
        await localPreference("office-list", list);
        if (binding !== linked) return;
        savedOffices = savedOffices.map(o => o.key === office.key ? { ...o, label: entry.label } : o);
        updateNodes(false);
        officeChanges?.postMessage("changed");
      });
      if (nameForm.onsubmit === rename) manager.close();
    } catch {
      error.textContent = t("Reopen Manage and try again.", "请重新打开管理后重试。");
      error.hidden = false;
    } finally {
      cancel.disabled = toggle.disabled = join.disabled = remove.disabled = false;
    }
  };
  const other = saved?.alternate && (saved.url === office.url ? saved.alternate : saved.url);
  $("managed-host").textContent = other
    ? host + " · " + t("Alternate address", "备用地址") + " " + new URL(other).host
    : host;
  const kind = $("managed-kind");
  kind.hidden = !sharedOffice(office);
  kind.textContent = t("The standard and preview apps share this public office.", "正式版和开发版共用此公网邮局。");
  scope.textContent = enabled
    ? t("Turning it off stops routing here and keeps your settings. Other devices and notification subscriptions are unchanged.", "停用后本机不再通过它收发消息，保留配置。其他设备和通知订阅不变。")
    : t("Turn it on to use this office again on this device. Pending deliveries can resume.", "启用后本机可以再次使用此邮局，待发消息可能继续投递。");
  const target = accountEndpoint ?? recipient;
  const join = $("managed-join") as HTMLButtonElement;
  const alternate = $("managed-alternate") as HTMLDetailsElement;
  const input = $("alternate-url");
  const form = $("alternate-form") as HTMLFormElement;
  const save = required(form.querySelector("button"));
  const expected = alternateScope(office.url);
  alternate.open = false;
  alternate.hidden = !enabled || !!other || !expected;
  input.value = "";
  $("alternate-label").textContent = expected === "public"
    ? t("Public HTTPS address", "公网 HTTPS 地址")
    : t("LAN HTTPS address", "内网 HTTPS 地址");
  input.placeholder = expected === "public" ? "https://office.workers.dev" : "https://office.local:8878";
  save.disabled = input.readOnly = cancel.disabled = toggle.disabled = remove.disabled = false;
  form.onsubmit = async function submit(event) {
    event.preventDefault();
    if (alternate.hidden || !alternate.open || cancel.disabled || officePicker.disabled) return;
    const current = () => manager.open && form.onsubmit === submit && binding === linked &&
      allowedOffice(office) && !document.hidden && !$("privacy-gate").open;
    const address = new URL(input.value.trim());
    error.hidden = true;
    if (address.protocol !== "https:" || address.href !== address.origin + "/" ||
        (expected === "public" ? !remoteAddress(address.origin) : addressScope(address.origin) !== expected) || retiredOffice({key: office.key, url: address.origin})) {
      error.textContent = expected === "public"
        ? t("Enter a public HTTPS origin without a path.", "请输入不带路径的公网 HTTPS 地址。")
        : t("Enter a LAN HTTPS origin without a path.", "请输入不带路径的内网 HTTPS 地址。");
      error.hidden = false;
      return;
    }
    const url = address.origin;
    save.disabled = input.readOnly = join.disabled = toggle.disabled = remove.disabled = cancel.disabled = true;
    let committed = false;
    try {
      await checkOffice({ key: office.key, url, signal: AbortSignal.timeout(6000) });
      if (!current()) return;
      // A saved address changes neither the selected chat nor the account grant.
      await officeWrite(async () => {
        const limits = await readRestrictions();
        const list = (await localPreference<SavedOffice[]>("office-list")) ?? [];
        const previous = list.find(o => o.key === office.key);
        if (!current() || limits.some(r => r.key === office.key) ||
            previous?.alternate || (previous && previous.url !== office.url))
          throw Error("Office settings changed");
        const entry = { ...previous, key: office.key, url: office.url, alternate: url };
        const next = previous ? list.map(o => o === previous ? entry : o) : [...list, entry];
        await localPreference("office-list", next);
        committed = true;
        officeChanges?.postMessage("changed");
      });
      await refreshOfficeSettings(binding);
      if (!current()) return;
      manager.close();
      result.textContent = t("Alternate address verified and saved", "备用地址已验证并保存") + " · " + address.host;
      result.hidden = false;
      result.scrollIntoView({ block: "nearest" });
    } catch (problem) {
      if (!current()) return;
      error.textContent = committed
        ? t("Saved. Reopen the app to refresh connections.", "已保存。请重新打开应用刷新连接。")
        : problem instanceof Error && problem.message === "Office settings changed"
          ? t("Office settings changed. Reopen Manage and try again.", "邮局设置已更改，请重新打开管理后再试。")
          : describe(problem, true);
      error.hidden = false;
    } finally {
      if (form.onsubmit === submit)
        save.disabled = input.readOnly = join.disabled = toggle.disabled = remove.disabled = cancel.disabled = false;
    }
  };
  const verifyOnly = !!office.presence;
  join.hidden = !enabled || !target;
  join.disabled = false;
  join.textContent = verifyOnly
    ? t("Check connection", "检测连接")
    : t("Verify access and connect", "验证权限并接入");
  if (!join.hidden && !verifyOnly)
    scope.textContent = t(
      "Connecting checks this account’s access and adds the office to automatic routing. It can see your presence while the app is open.",
      "接入时会验证账号权限并加入自动选路。应用在前台时，这个邮局可以看到你的在线状态。",
    );
  join.onclick = async () => {
    if (!target || join.disabled || sending || binding !== linked) return;
    const current = () => manager.open && linked === binding && allowedOffice(office) &&
      !document.hidden && !$("privacy-gate").open && target === (accountEndpoint ?? recipient);
    join.disabled = toggle.disabled = remove.disabled = cancel.disabled = true;
    error.hidden = true;
    try {
      await panel.watch(office, async () => {
        await checkOffice({ ...office, signal: AbortSignal.timeout(6000) });
        if (!current()) throw new DOMException("Setup closed", "AbortError");
        const request = await officeRequest(target, { ...office, accountOnly: true }, current, verifyOnly);
        const page = await request("read");
        if (!current()) throw new DOMException("Setup closed", "AbortError");
        if (!page || (!verifyOnly && !accountOffices.some(o => o.key === office.key && o.url === office.url)))
          throw new ConnectionProblem(office.url, 403);
      });
      if (!current()) return;
      if (verifyOnly) {
        if (!listener.ready(office)) {
          listener.networkChanged();
          scheduleLease();
        }
        manager.close();
        result.textContent = t("Identity and account access verified", "邮局身份及账号权限验证通过") + " · " + host;
        result.hidden = false;
        return;
      }
      officeChanges?.postMessage("changed");
      await refreshOfficeSettings(binding);
      if (!current()) return;
      manager.close();
      result.textContent = t("Added to automatic routing", "已加入自动选路") + " · " + host;
      result.hidden = false;
    } catch (problem) {
      if (!current()) return;
      error.textContent = httpStatus(problem) === 403
        ? t("This account needs approval from the office.", "请先向邮局管理员申请账号授权。")
        : describe(problem, true);
      error.hidden = false;
    } finally {
      join.disabled = toggle.disabled = remove.disabled = cancel.disabled = false;
    }
  };
  toggle.hidden = false;
  toggle.textContent = enabled ? t("Turn off on this device", "在本机停用") : t("Turn on on this device", "在本机启用");
  remove.textContent = t("Delete from this device…", "从本机删除…");
  delete remove.dataset.confirm;
  const commit = async (action: OfficeAction) => {
    if (toggle.disabled || binding !== linked) return;
    if (sending || officePicker.disabled) {
      error.textContent = t("Finish the current operation and try again.", "请等当前操作完成后再试。");
      error.hidden = false;
      return;
    }
    error.hidden = true;
    toggle.disabled = remove.disabled = cancel.disabled = true;
    let saved = false;
    try {
      const rows = await changeAccess(office, action);
      saved = true;
      applyRestrictions(rows);
      officeChanges?.postMessage("changed");
      await refreshOfficeSettings(binding);
      if (linked !== binding) return;
      manager.close();
      result.textContent = (action === "delete" ? t("Deleted", "已从本机删除")
        : enabled ? t("Turned off", "已停用") : t("Turned on", "已启用")) + " · " + host;
      result.hidden = false;
      if (action === "delete") result.scrollIntoView({ block: "nearest" });
    } catch {
      error.textContent = saved
        ? t("Saved. Reopen the app to refresh connections.", "已保存。请重新打开应用刷新连接。")
        : t("Could not save this change. Try again.", "未能保存更改，请重试。");
      error.hidden = false;
    } finally {
      toggle.disabled = remove.disabled = cancel.disabled = false;
    }
  };
  toggle.onclick = () => void commit(enabled ? "disable" : "enable");
  remove.onclick = () => {
    if (remove.hasAttribute("data-confirm")) return void commit("delete");
    heading.textContent = t("Delete this post office?", "删除这个邮局？");
    naming.hidden = kind.hidden = toggle.hidden = join.hidden = alternate.hidden = true;
    error.hidden = true;
    scope.textContent = t(
      "This removes the connection from all chats on this device. Chats and queued messages stay. Messages without another approved route will wait. Account access and push subscriptions are separate.",
      "移除本机所有会话中的这条线路，保留聊天记录和待发消息。没有其他已授权线路的消息会等待。账号授权和通知订阅需另行管理。",
    );
    remove.textContent = t("Delete from this device", "确认从本机删除");
    remove.dataset.confirm = "";
    cancel.focus();
  };
  cancel.onclick = () => manager.close();
  manager.oncancel = event => { if (cancel.disabled) event.preventDefault(); };
  manager.onclose = () => {
    nameForm.onsubmit = form.onsubmit = null;
    label.value = input.value = "";
    if (anchor.isConnected) anchor.focus({ preventScroll: true });
    else $("close").focus({ preventScroll: true });
  };
  manager.showModal();
  rememberSheet(manager);
}

async function selectOffice(office: Office, verified = false) {
  await officeWrite(async () => {
    const limits = await readRestrictions();
    const prior = limits.find(r => r.key === office.key);
    if (prior && (!verified || prior.url)) throw Error(t("Office is off on this device.", "本机已停用该邮局。"));
    const list = (await localPreference<SavedOffice[]>("office-list")) ?? [];
    const previous = list.find(o => o.key === office.key);
    const candidates = [previous?.url, previous?.alternate,
      ...accountOffices.filter(o => o.key === office.key && o.presence).map(o => o.url)];
    const alternate = candidates.find(url => url && (alternateScope(office.url) === "public"
      ? remoteAddress(url) : addressScope(url) === alternateScope(office.url)));
    const entry = alternate && (verified || previous?.url === office.url || previous?.alternate === office.url)
      ? { ...office, alternate } : office;
    const next = [previous?.label ? { ...entry, label: previous.label } : entry, ...list.filter((o) => o.key !== office.key)];
    await localPreference("office-list", next);
    await localPreference("post-office", office);
    if (prior) {
      applyRestrictions(await allowVerifiedOffice(office));
      setBaseHints(baseHints);
      officeChanges?.postMessage("changed");
    }
    showOffices(next.filter(allowedOffice), entry);
    if (verified && !prior) officeChanges?.postMessage("changed");
    if (alternate && entry !== office) scheduleLease();
  });
}
let selectedOffice: Endpoint;
async function saveRoute() {
  const peer = recipient,
    binding = linked,
    nodes = directoryNodes();
  if (!peer) return;
  const selection = { office: officeRoute, backup: backupOffice, backups };
  await officeWrite(async () => {
    const name = "route/" + peer.account + "/" + peer.device;
    const limits = await readRestrictions();
    const prior = limits.length ? await localPreference<OfficeChoice>(name) : undefined;
    const retained = rankOffices([prior?.office, prior?.backup, ...(prior?.backups ?? [])])
      .filter(o => limits.some(r => r.url && r.key === o.key));
    const keep = (o: Office) => !limits.some(r => r.key === o.key);
    const routes = filterChoice(selection, keep);
    const saved = (o?: Office) => o && { key: o.key, url: o.url, presence: o.presence };
    await localPreference(name, {
      office: saved(routes.office),
      backup: saved(routes.backup),
      backups: [...routes.backups, ...retained].map(saved),
    });
  });
  if (nodes.length && binding)
    void localPreference<Directory>(
      "directory/" + hex(binding.certificate.signature),
    )
      .then((snapshot) => {
        if (snapshot)
          return directoryExchange(nodes, peer, snapshot, () => {
            if (
              document.hidden ||
              peer !== recipient ||
              binding !== linked ||
              $("privacy-gate").open
            )
              throw new DOMException("Inactive", "AbortError");
          });
      })
      .catch(() => {});
}
async function useBackup(next = backupOffice) {
  if (!next || next === officeRoute || !allowedOffice(next)) return;
  longPoll.reset();
  voice.reset();
  routeEpoch++;
  nextProbe = Date.now() + 30000;
  next = officeRoute = activeOffice(next);
  updateNodes();
  connection();
  await saveRoute();
  scheduleLease();
  return next;
}
// A gateway outage can change a read path or an unsubmitted intent.
// A denial, mailbox capacity rejection, invalid proof or ambiguous submission cannot.
function routeUnavailable(error: unknown) {
  return temporaryDeliveryFailure(error) ||
    [408, 502, 503, 504].includes(Number(httpStatus(error)));
}
async function readBackup(target: Contact, via: Endpoint, epoch: number, failure: unknown) {
  const guard = inboxGuard(target, via, epoch);
  // Bound foreground work even when every approved endpoint is down.
  const candidates = listener.rank(backups).filter(o => o.key !== via?.key && !officeRetryDelay(o));
  for (const candidate of candidates.slice(0, 2)) {
    guard();
    let rows: View;
    try {
      const route = { ...candidate, signal: AbortSignal.timeout(5000) };
      rows = await panel.watch(candidate, () =>
        replies(target, true, route, false, false, undefined, guard, true),
      );
    } catch (error) {
      guard();
      if (!routeUnavailable(error)) throw error;
      listener.result(candidate, false);
      continue;
    }
    guard();
    listener.result(candidate, true);
    paint(rows);
    if (rows.more) invalidate(candidate);
    // A receipt can arrive via a different approved office. Keep submission
    // ownership unchanged until the durable queue and pending receipts clear.
    const pinned = via && await hasOfficeWork(target, via);
    guard();
    if (!pinned) await useBackup(candidate);
    return;
  }
  throw failure;
}
async function failover(error: unknown) {
  if (!recipient || !backupOffice || !routeUnavailable(error)) return;
  const epoch = routeEpoch,
    target = recipient,
    submitting = sending;
  const current = () =>
    epoch === routeEpoch &&
    target === recipient &&
    submitting === sending &&
    active();
  if (!current() || (officeRoute && (await hasOfficeWork(target, officeRoute))))
    return;
  const candidates = listener.rank(backups).filter(o => o.key !== officeRoute?.key && !officeRetryDelay(o));
  for (const candidate of candidates.slice(0, 2)) {
    if (!current()) return;
    if (backups.length > 1) {
      try {
        // Identity alone can succeed even when storage is unavailable. A
        // signed page checks this grant without moving any office's cursor.
        const binding = required(linked);
        const device = { ...(await loadDevice()), certificate: binding.certificate };
        const box = await federatedMailbox(device, target);
        await mailRequest({
          ...candidate,
          probe: true,
          signal: AbortSignal.timeout(3000),
          beforeRequest() {
            if (!current() || binding !== linked) throw new DOMException("Inactive", "AbortError");
          },
        }, device, hex(binding.certificate.account_ed25519_pub), hex(box.id), "read", 0);
      } catch (problem) {
        if (routeUnavailable(problem)) continue;
        throw problem;
      }
    }
    if (current()) return useBackup(candidate);
  }
}
async function enableOffice(office: Office, current?: () => boolean) {
  const peer = recipient,
    epoch = routeEpoch;
  if (!peer) return;
  const pinned = officeRoute && (await hasOfficeWork(peer, officeRoute));
  if (peer !== recipient || epoch !== routeEpoch || sending) return;
  if (!allowedOffice(office) || (current && !current())) return;
  longPoll.reset();
  voice.reset();
  routeEpoch++;
  nextProbe = Date.now() + 30000;
  const selected = activeOffice({ ...office, presence: true });
  if (!pinned && officeRoute) officeRoute = selected;
  backups = orderedOffices(backups, selected);
  backupOffice = backups[0];
  setupPrompt();
  updateNodes();
  delay = 5000;
  connection();
  dialog.close();
  try {
    await saveRoute();
    scheduleLease();
    if (peer !== recipient) return;
    await restoreRetry(peer);
  } catch (error) {
    chatStatus(describe(error));
    return;
  }
  if (retry.hidden) check();
  else schedule();
}
$("use-backup").onclick = async () => {
  const office = selectedOffice, target = recipient, binding = linked;
  const visit = detailsSession, epoch = routeEpoch;
  const button = $("use-backup");
  if (!office || !target || !binding || sending || button.disabled) return;
  const current = () => dialog.open && visit === detailsSession && epoch === routeEpoch &&
    binding === linked && target === recipient && selectedOffice === office &&
    !document.hidden && !$("privacy-gate").open && allowedOffice(office);
  if (!current()) return;
  button.disabled = true;
  officeStatus.textContent = t("Checking access…", "正在验证权限…");
  try {
    // Saving verified the signing key. Require a fresh, authenticated mailbox
    // read before this chat can use the address, even with a live subscription.
    const request = await officeRequest(target, { ...office, probe: true }, current);
    await request("read");
    if (current()) await enableOffice(office, current);
  } catch (error) {
    if (current()) {
      officeStatus.textContent = describe(error, true);
      revealOfficeStatus();
    }
  } finally {
    button.disabled = false;
  }
};

// A settings visit reads the office's current revision once. Never mirror
// consent into browser storage or assume a timed-out change succeeded.
function transitChoices() {
  const hosted = hostedOffice(new URL("./", location.href).href);
  const choices = [...accountOffices, ...backups, ...savedOffices]
    .filter(o => allowedOffice(o) && addressScope(o.url) === "public");
  const shared = choices.find(o => hosted && o.key === hosted.key && new URL(o.url).origin === hosted.url);
  return rankOffices(choices, shared);
}
const transitPicker = $("transit-office") as HTMLSelectElement;
function transitOffice() {
  const choices = transitChoices();
  return choices.find(o => o.key === transitPicker.value) ?? choices[0];
}
let transitVisit = 0;
transitPicker.onchange = showTransit;
$("transit").ontoggle = showTransit;
function showTransit() {
  const visit = ++transitVisit;
  const binding = linked, office = transitOffice(), section = $("transit");
  const deviceButton = $("transit-change"), accountButton = $("transit-account");
  const followButton = $("transit-follow"), status = $("transit-status");
  const hideActions = () => {
    $("transit-shared").hidden = true;
    for (const button of [deviceButton, accountButton, followButton]) {
      button.hidden = true;
      button.onclick = null;
    }
  };
  hideActions();
  if (!section.open || !office || !binding) return;
  const choices = transitChoices();
  transitPicker.replaceChildren(...choices.map(o => new Option(new URL(o.url).host, o.key)));
  transitPicker.value = office.key;
  $("transit-picker").hidden = choices.length < 2;
  $("transit-host").hidden = choices.length > 1;
  $("transit-host").textContent = new URL(office.url).hostname;
  const current = () => visit === transitVisit && linked === binding && section.open &&
    dialog.open && !$("privacy-gate").open && !$("connections").hidden &&
    transitOffice()?.key === office.key && transitOffice()?.url === office.url;
  type Change = {
    network: string; revision: number; enabled: boolean;
    scope: "device" | "account" | "follow"; accountRevision?: number;
  };
  async function refresh(change?: Change) {
    if (!current() || !office) return;
    hideActions();
    status.textContent = change ? t("Saving…", "正在保存…") : t("Checking…", "正在确认…");
    try {
      const device = await loadDevice();
      const {certificate} = required(await savedBinding());
      const request = (edit?: Change) => mailRequest({
        ...office, transitOnly:true, signal: AbortSignal.timeout(12000),
        beforeRequest() {
          if (!current()) throw new DOMException("Inactive","AbortError");
        },
      }, {...device,certificate},hex(certificate.account_ed25519_pub),
        "4d544633" + "ff".repeat(28),"directory",
        JSON.stringify({transit:edit?.accountRevision === undefined ? 1 : 2,...edit}));
      if (change) await request(change);
      const result = await request();
      if (!current()) return;
      const {network,revision,enabled,accountEnabled,accountRevision,followsAccount} = result;
      const shared = typeof accountEnabled === "boolean" && typeof accountRevision === "number" &&
        Number.isSafeInteger(accountRevision) && accountRevision >= 0 && typeof followsAccount === "boolean";
      if (!network || !/^4d544e31[a-f0-9]{56}$/.test(network) ||
          !Number.isSafeInteger(revision) || revision < 0 || typeof enabled !== "boolean" ||
          (followsAccount && enabled !== accountEnabled) ||
          (change && (network !== change.network ||
            change.enabled !== (change.scope === "account" ? accountEnabled : enabled) ||
            (change.accountRevision !== undefined && (!shared ||
              (change.scope !== "account" && followsAccount !== (change.scope === "follow")))))))
        throw Error("Invalid transit policy");
      if (!enabled || typeof result.connected === "boolean")
        listener.routeHint(office, "", enabled && result.connected, undefined, enabled ? undefined : 0);
      const deviceState = enabled ? t("On for this device", "本机已开启") : t("Off for this device", "本机已关闭");
      const accountState = followsAccount ? t("Follows account", "跟随账号")
        : accountEnabled ? t("Account on", "账号已开启") : t("Account off", "账号已关闭");
      status.textContent = [
        deviceState,
        shared ? accountState : "",
        result.connected === true ? t("Forwarding network connected", "转运网络已连接")
          : enabled ? t("Office connection unconfirmed", "尚未确认转运邮局已连接") : "",
      ].filter(Boolean).join(" · ");
      const edit = (scope: Change["scope"], value: boolean) =>
        void refresh({network,revision,enabled:value,scope,accountRevision: shared ? accountRevision : undefined});
      if (shared) {
        $("transit-shared").hidden = false;
        accountButton.textContent = accountEnabled ? t("Turn off for the account", "关闭账号转运") : t("Turn on for the account", "开启账号转运");
        accountButton.onclick = () => edit("account", !accountEnabled);
        accountButton.hidden = false;
        // Pinning the current state must never require enabling forwarding first.
        followButton.textContent = followsAccount
          ? enabled ? t("Always keep this device on", "本机保持开启，不再跟随账号") : t("Always keep this device off", "本机保持关闭，不再跟随账号")
          : accountEnabled ? t("Follow account and turn on", "跟随账号，开启本机转运") : t("Follow account and turn off", "跟随账号，关闭本机转运");
        followButton.onclick = () => edit(followsAccount ? "device" : "follow", accountEnabled);
        followButton.hidden = false;
      }
      deviceButton.textContent = enabled ? t("Turn off on this device", "仅关闭本机") : t("Turn on on this device", "仅开启本机");
      deviceButton.onclick = () => edit("device", !enabled);
    } catch (error) {
      if (!current()) return;
      status.textContent = error instanceof Error && error.message === "Transit unavailable"
        ? t("This office does not offer automatic forwarding for this account.", "这家邮局当前未向此账号提供自动转运。")
        : t("Could not confirm the current setting.", "暂时无法确认当前设置");
      deviceButton.textContent = t("Check again", "重新确认");
      deviceButton.onclick = () => void refresh();
    }
    deviceButton.hidden = false;
  }
  void refresh();
}
function showOffices(list: Office[], office: Office) {
  savedOffices = list;
  configureEndpoints();
  updateNodes();
  $("office-guide").hidden = true;
  officeStatus.textContent = "";
  selectedOffice = office;
  $("office-actions").hidden = false;
  $("transfer-host").textContent = new URL(office.url).host;
  $("use-backup").hidden = false;
  showRoute();
  officePicker.replaceChildren(
    ...list.map((row) => new Option(row.url, row.key)),
  );
  officePicker.value = office.key;
  $("office-picker").hidden = list.length < 2;
}
officePicker.addEventListener("change", async () => {
  const list = await localPreference<Office[]>("office-list");
  const office = list?.find((row) => row.key === officePicker.value);
  if (office && allowedOffice(office)) await selectOffice(office);
});
$("office-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const office = { url: urlField.value.trim(), key: keyField.value.trim().toLowerCase() };
  const guide = $("office-guide");
  const status = $("office-save-status");
  const binding = linked;
  const visit = detailsSession;
  if (!binding || officePicker.disabled) return;
  const current = () => binding === linked && visit === detailsSession && dialog.open &&
    $("manual-office").open && !$("privacy-gate").open;
  guide.hidden = true;
  const submit = required($("office-form").querySelector("button"));
  officeSetup.cancelImport();
  status.textContent = t("Verifying office…", "正在验证邮局…");
  officePicker.disabled =
    submit.disabled =
    urlField.readOnly =
    keyField.readOnly =
      true;
  try {
    if (retiredOffice(office)) throw Error(t("This test office has closed.", "该测试邮局已下线。"));
    await checkOffice(office);
    if (!current()) return;
    office.url = new URL(office.url).origin;
    await selectOffice(office, true);
    if (!current()) return;
    urlField.value = keyField.value = "";
    status.textContent =
      t("Verified post office at ", "已验证邮局 ") + office.url;
    const manage = $("manage-saved") as HTMLButtonElement;
    manage.hidden = false;
    manage.onclick = () => {
      const saved = savedOffices.find(o => o.key === office.key && o.url === office.url);
      if (!saved || !current()) return;
      manageOffice(accountOffices.find(o => o.key === saved.key && o.url === saved.url) ?? saved, manage);
    };
  } catch (error) {
    if (!current()) return;
    if (error instanceof ConnectionProblem) {
      status.textContent = t(
        "Post office verification failed.",
        "邮局验证未完成。",
      );
      connectionGuide(guide, error, t);
    } else status.textContent = describe(error, true);
  } finally {
    if (current()) status.scrollIntoView({ block: "nearest" });
    officePicker.disabled =
      submit.disabled =
      urlField.readOnly =
      keyField.readOnly =
        false;
  }
});
let grantRequest = 0;
function hideGrant() {
  grantRequest++;
  $("grant-panel").hidden = true;
  $("sync-access").setAttribute("aria-expanded", "false");
  $("grant-result").textContent = "";
  $("history-grant").textContent = t(
    "Show computer sync grant",
    "查看电脑同步邮箱授权信息",
  );
  $("grant-data").value = "";
  $("grant-help").hidden = $("grant-data").hidden = true;
  $("grant-info").textContent = t(
    "Show mailbox grant details",
    "查看邮箱授权信息",
  );
}
for (const id of [
  "manual-office",
  "office-settings",
  "device-settings",
] as const) {
  $(id).ontoggle = () => {
    if (id === "manual-office" && !$(id).open) officeSetup.cancelImport();
    if (id === "office-settings") {
      if (!$(id).open) stopHintRefresh();
      else if (officeRoute) void refreshSuggestions();
    }
    if ($(id).open && dialog.open) $(id).scrollIntoView({ block: "start" });
    else if (id !== "device-settings") hideGrant();
  };
}
$("copy-grant").onclick = async () => {
  const field = $("grant-data");
  const request = grantRequest;
  if (!dialog.open || !field.value || $("grant-panel").hidden) return;
  try {
    await navigator.clipboard.writeText(field.value);
    if (request === grantRequest)
      $("grant-result").textContent = t("Copied", "已复制");
  } catch {
    if (request !== grantRequest || !dialog.open) return;
    field.focus();
    field.select();
    $("grant-result").textContent = t(
      "Choose Copy from the selection menu.",
      "请在选中菜单中点「复制」。",
    );
  }
};
for (const action of [
  "sync-access",
  "grant-info",
  "history-grant",
  "deposit",
  "pull-mail",
]) {
  const button = $(action);
  if (!(button instanceof HTMLButtonElement))
    throw Error("Missing action button");
  button.addEventListener("click", async () => {
    const shortcut = action === "sync-access";
    const grant =
      shortcut || action === "grant-info" || action === "history-grant";
    button.disabled = true;
    try {
      if (grant) {
        if (!recipient) throw Error("Choose a verified recipient first");
        const same =
          !$("grant-data").hidden && $("grant-data").dataset.action === action;
        hideGrant();
        if (same) return;
        const request = grantRequest;
        const history = shortcut || action === "history-grant";
        const target = recipient;
        const binding = required(await savedBinding());
        const box = await federatedMailbox(
          await loadDevice(),
          history ? { public: binding.source } : target,
        );
        if (
          request !== grantRequest ||
          target !== recipient ||
          !dialog.open ||
          (!shortcut && !$("office-settings").open)
        )
          return;
        button.after($("grant-panel"));
        $("grant-panel").hidden = false;
        $("grant-data").dataset.action = action;
        $("grant-help").textContent = history
          ? t(
              "Separate mailbox for encrypted sent copies to your paired computer. Share only with your trusted office administrator.",
              "用于将已发送消息的加密副本同步到配对电脑。仅分享给你信任的邮局管理员。",
            )
          : t(
              "This identifies your device and chat. Share only with a trusted office administrator.",
              "此授权信息标识你的设备和本次聊天。仅分享给你信任的邮局管理员。",
            );
        const field = $("grant-data");
        field.value = JSON.stringify({
          role: "device",
          account: hex(binding.certificate.account_ed25519_pub),
          device: hex(binding.certificate.device_ed25519_pub),
          certificate: hex(binding.certificate.signature),
          mailbox: hex(box.id),
        });
        field.hidden = false;
        $("grant-help").hidden = false;
        if (shortcut) {
          button.setAttribute("aria-expanded", "true");
          dialog.scrollTop = 0;
          return;
        }
        button.textContent = history
          ? t("Hide computer sync grant", "隐藏电脑同步邮箱授权信息")
          : t("Hide mailbox grant details", "隐藏邮箱授权信息");
        field.focus();
        field.select();
      } else {
        $("office-guide").hidden = true;
        const office = selectedOffice;
        if (!office) throw Error("Verify the post office first");
        if (action === "deposit") {
          const destination = required(recipient);
          const count = await panel.watch(office, () =>
            deliverPending(office, destination, {
              explicitRetry: true,
              transfer: true,
            }),
          );
          if (count) {
            retry.hidden = true;
            chatStatus("");
          }
          if (recipient) await renderReplies(recipient, false);
          officeStatus.textContent =
            !count && (await pendingWork(destination, office)) === "route"
              ? t(
                  "Retry pending messages using their original route.",
                  "请切回原来的发送路径重试待发消息。",
                )
              : t(
                  "Post office confirmed custody of " + count + " message(s).",
                  "邮局已确认暂存 " + count + " 条消息。",
                );
        } else {
          if (!recipient) throw Error("Choose a verified recipient first");

          await renderReplies(
            recipient,
            true,
            officeRoute?.key === office.key ? officeRoute : office,
          );
          officeStatus.textContent = t(
            "Post-office check complete.",
            "已检查邮局回复。",
          );
        }
      }
    } catch (error) {
      if (shortcut) {
        if (dialog.open) {
          $("history-sync").hidden = false;
          $("history-sync").textContent = describe(error, true);
        }
      } else officeStatus.textContent = describe(error, true);
    } finally {
      if (!grant) revealOfficeStatus();
      button.disabled = false;
    }
  });
}

// A different tab can complete enrollment while this page is in the background.
let restoring = false;
function resumeLink() {
  if (
    deviceReady &&
    !linked &&
    screen === "link" &&
    !scanned &&
    !linkButton.disabled &&
    !$("camera").open &&
    !restoring
  )
    restore();
}
window.addEventListener("pageshow", (event) => {
  if (event.persisted) {
    resumeLink();
    resumeChat();
  }
});
async function restore() {
  restoring = true;
  try {
    const binding = await savedBinding();
    if (linked || scanned || linkButton.disabled || $("camera").open) return;
    const pending = scan;
    scan = "";
    if (!binding) {
      show("link");
      if (pending) {
        scanned = await scannedInvitation(pending);
        displayScan();
      }
    } else if (binding) {
      await bind(binding);
      void resumeSentHistory(binding).catch(() => {});
      await restoreOfficePicker();
      // A contact selected after initial pairing needs a fresh, single-use
      // invitation from the same desktop. Never redirect an existing chat
      // or replace its gateway merely because a URL was opened.
      const next = pending ? await scannedInvitation(pending) : null;
      if (next?.target) {
        show("link");
        scanned = next;
        displayScan();
      } else {
        const stored = await directoryForRefresh<Directory>(
          "directory/" + hex(binding.certificate.signature),
        ).catch(() => undefined);
        const directory = stored?.denied ? undefined : stored;
        const launch = notification;
        notification = undefined;
        if (launch && history.state?.preferences) history.replaceState(null, "");
        const peer = launch
          ? !stored?.denied && await notificationTarget(binding, launch, directory?.contacts ?? [])
          : await localPreference<Contact>("last-recipient");
        const home = !peer || (!launch && !reloadChat);
        if (directory) {
          displayedDirectory = { contacts: directory.contacts, cached: true, fromOffice: false };
          setPermissions(directory.contacts);
          notices?.directory(directory.contacts);
        }
        if (peer) {
          const current = directory?.contacts.find(
            (p) => p.account === peer.account,
          );
          if (current) peer.remark = current.remark;
          if (current?.avatarRevision)
            Object.assign(peer, {
              avatar: current.avatar,
              avatarRevision: current.avatarRevision,
            });
          await openChat(peer, true, home);
          if (launch) requestNoticeRead(launch);
        } else await loadRecents();
        if (home && screen === "choose" && linked === binding) {
          // Commit the recent row and its verified neighbors together before
          // revealing the list. Never wait for the network under the cover.
          if (directory?.contacts.length) {
            renderDirectory(directory.contacts, true, false, false);
            tools.filter();
          }
          void loadContacts(!!directory?.contacts.length, directory);
        }
      }
    }
  } catch (error) {
    if (!linked) $("link").hidden = false;
    $(linked ? "recipient-status" : "pair-status").textContent =
      describe(error);
  } finally {
    restoring = false;
    // The system already animates the app switch. Commit one opaque frame,
    // never blend the wordmark into a readable conversation list.
    $("launch").hidden = true;
  }
}
if (deviceReady) {
  await restore();
  void recoverAccount();
  performance.mark("chat-ready");
}
if (linked && history.state?.preferences) {
  history.replaceState(null, "");
  show("choose");
  selectRoot(2);
  void loadContacts();
}
// Resolve only after unlock and only through the current local subscription
// and directory. Arrival is independent of click/navigation and never reads
// a message into a different editor or changes its read status.
flushNoticeReads = () => {
  const binding = linked;
  if (!binding || !notices || restoring || relocking || document.hidden ||
      !navigator.onLine || $("privacy-gate").open || screen === "link") return;
  for (const [token, received] of noticeReads) {
    if (Date.now() - received > 180000) {
      noticeReads.delete(token);
      continue;
    }
    const target = notices.inbox(token);
    if (!target) continue;
    noticeReads.delete(token);
    const { peer, office } = target;
    if (!approvedDirectoryNodes().some(o => o.key === office.key && o.url === office.url))
      continue;
    if (screen === "chat" && recipient && chatKey(peer) === chatKey(recipient)) {
      if (office.key !== officeRoute?.key) noticeStandby = office;
      invalidate(office);
      continue;
    }
    const lookup = lookupInbox(binding);
    void lookup.then(entries => {
      const current = notices?.inbox(token);
      if (binding !== linked || lookup !== inboxLookup || !current ||
          current.office.key !== office.key || current.office.url !== office.url ||
          chatKey(current.peer) !== chatKey(peer)) return;
      for (const [mailbox, entry] of entries) {
        if (chatKey(entry) === chatKey(peer)) return accountHint(office, mailbox, undefined, true);
      }
    }).catch(() => {});
  }
};
window.addEventListener("online", flushNoticeReads);
document.addEventListener("visibilitychange", flushNoticeReads);
flushNoticeReads();
// The existing document may be resumed before it is visible. Never replace an
// editor during submission, a passkey prompt or another pending selection.
const canInferChat = () =>
  screen === "choose" && rootIndex === 0 && !$("chat-search").value &&
  !field.value && !editor?.dirty && !contactList.inert && !sending &&
  !document.querySelector("dialog[open]");
consumeNotification = () => {
  if (relocking || restoring || document.hidden) return;
  const hint = inferred;
  inferred = undefined;
  if (!notification && (!hint || !canInferChat() || Date.now() - hint.issuedAt > 180000)) return;
  if (sending ||
      contactList.inert || document.querySelector("dialog[open]")) return;
  const binding = linked;
  const token = notification ?? hint?.token;
  notification = undefined;
  if (!token || !binding || screen === "link") return;
  void withRecipientSelection(async () => {
    const directory = await directoryForRefresh<Directory>(
      "directory/" + hex(binding.certificate.signature),
    );
    if (directory?.denied) return;
    const peer = await notificationTarget(binding, token, directory?.contacts ?? []);
    if (!peer || notification || binding !== linked) return;
    if (hint && (screen !== "choose" || rootIndex || $("chat-search").value ||
        document.hidden || document.querySelector("dialog[open]"))) return;
    if (document.hidden || document.querySelector("dialog[open]")) {
      notification = token;
      return;
    }
    if (screen !== "chat" || !recipient || chatKey(peer) !== chatKey(recipient))
      await openChat(peer);
    if (!hint && linked === binding) requestNoticeRead(token);
  }, true);
};
document.addEventListener("visibilitychange", consumeNotification);
document.addEventListener("close", consumeNotification, true);
consumeNotification();
let originalLanguage = language.value;
function changeLanguage() {
  locale = language.value === "system" ? systemLocale() : language.value;
  zh = /^zh/i.test(locale);
  const scroll = $("preferences").scrollTop;
  applyLanguage();
  localizePairing();
  if (dialog.open) {
    const summary = $("public-link").querySelector("summary")!;
    if (!$("public-link").hidden && summary.hidden)
      $("details-title").textContent = summary.textContent;
    else if (!$("desktop-download").hidden)
      $("details-title").textContent = $("desktop-download").querySelector("h2")!.textContent;
    else if (!$("public-link").hidden)
      $("details-title").textContent = t("Settings", "设置");
  }
  dateFormats();
  tools.localize();
  panel.localize(locale);
  updateNodes();
  if (linked)
    $("linked").textContent =
      t("Paired computer · ", "已配对电脑 · ") + linked.gateway;
  if (!dialog.open) {
    if (shownHints) renderHints(JSON.parse(shownHints));
    showRoute();
    hideGrant();
    $("share-feedback").textContent = "";
    $("install-feedback").textContent = "";
  }
  if (listVisible()) {
    $(besideChat() ? "list-title" : "title").textContent = destinations[rootIndex].textContent.trim();
    if (recipient) $("preview").textContent = previewFor(recipient);
    for (const row of contactList.querySelectorAll<HTMLElement>(":scope > *")) {
      previewTime(row, contactPeers.get(row));
      const preview = row.querySelector("div small");
      if (preview)
        preview.textContent = previewFor(required(contactPeers.get(row)));
    }
    if (rootIndex === 0) tools.filter();
    const hint = $("contact-hint");
    if (hint.dataset.state === "ready" && hint.textContent)
      hint.textContent = t("Start a chat", "发起聊天");
    if (hint.dataset.state === "empty")
      hint.textContent = t(
        "No contacts available. Keep your computer and a contact online, then refresh.",
        "暂无可用联系人。请保持电脑和对方在线，然后点刷新。",
      );
    if (hint.dataset.state === "failed")
      hint.textContent = directoryFailureHint(hint.hasAttribute("data-unreachable"));
  }
  $("preferences").scrollTop = scroll;
  $("language-status").textContent = "";
  $("details").dispatchEvent(new Event("language-changed"));
}
language.onchange = () => {
  try {
    localStorage.setItem("mesh-talk.language", language.value);
  } catch {
    language.value = originalLanguage;
    $("language-status").textContent = t(
      "Could not save language.",
      "无法保存语言设置。",
    );
    return;
  }
  originalLanguage = language.value;
  changeLanguage();
};
window.addEventListener("languagechange", () => {
  if (language.value === "system") changeLanguage();
});
