import { sharedOffice } from "./install.js";
import { ConnectionProblem, element } from "./connection.js";

import type { Office } from "./office-request.js";
type Endpoint = Office | undefined;
type Peer = { account: string; device: string };
type Binding = { gateway: string };
type Health =
  | "unknown"
  | "reachable"
  | "failed"
  | "limited"
  | "disconnected"
  | "degraded"
  | "invalid"
  | "denied"
  | "offline"
  | "stale"
  | "error";
interface Row {
  url: string;
  office: Endpoint;
  state: Health;
  node: HTMLLIElement;
  status: HTMLElement;
  scope: string;
  connected?: boolean;
  requestFailed?: boolean;
  active?: boolean;
  paused?: boolean;
  manual?: boolean;
  rtt?: number;
  time?: number;
  token?: object;
}

// Classify the configured address only. DNS names may use split DNS or a VPN.
export function addressScope(url: string) {
  const host = new URL(url).hostname.toLowerCase().replace(/\.$/, "");
  if (host === "localhost" || host.endsWith(".localhost") || host === "[::1]")
    return "local";
  if (host.endsWith(".local") || /^\[(f[cd]|fe[89ab])/.test(host)) return "lan";
  if (/^\[[23][\da-f]{3}:/.test(host) && !host.startsWith("[2001:db8:"))
    return "public";
  if (host.endsWith(".workers.dev") || host.endsWith(".hostless.app")) return "public";
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(host)) return "unknown";
  const [a, b, c] = host.split(".").map(Number);
  if (a === 127) return "local";
  if (
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 169 && b === 254)
  )
    return "lan";
  if (
    !a ||
    a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) ||
    (a === 192 && b === 0) ||
    (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) ||
    (a === 203 && b === 0 && c === 113)
  )
    return "unknown";
  return "public";
}

export function routePanel(t: Translate, locale = navigator.language) {
  const bar = document.getElementById("forwarding")!;
  const list = document.getElementById("nodes")!;
  let format: Intl.DateTimeFormat,
    scope: Record<ReturnType<typeof addressScope>, string>,
    labels: Record<Health, string>;
  function localize(locale: string) {
    format = new Intl.DateTimeFormat(locale, {
      hour: "numeric",
      minute: "2-digit",
      second: "2-digit",
    });
    scope = {
      local: t("Loopback", "本机"),
      lan: t("LAN", "内网"),
      public: t("Public", "外网"),
      unknown: t("Custom address", "自定义地址"),
    };
    labels = {
      unknown: t("Not checked", "未检测"),

      reachable: t("Reachable", "可达"),
      failed: t("Last request failed", "上次请求失败"),
      limited: t("Rate limited", "请求过于频繁"),
      disconnected: t("No live connection", "实时连接已断开"),
      degraded: t("Connected · Last request failed", "已连接 · 上次请求失败"),
      invalid: t("Unverified", "验证失败"),
      denied: t("Access denied", "无权限"),
      offline: t("Phone offline", "手机离线"),
      stale: t("Recheck", "待复查"),
      error: t("Service error", "服务异常"),
    };
  }
  localize(locale);
  const id = (office: Endpoint) =>
    office ? office.url + "|" + office.key : "desktop";
  let owner: Binding | undefined,
    chat: Peer | undefined,
    entries = new Map<string, Row>();
  function live(office: Endpoint, ready: boolean, rtt?: number) {
    const row = entries.get(id(office));
    if (!row || row.paused) return;
    const dropped = row.connected && !ready;
    row.connected = ready;
    row.rtt = ready && rtt !== undefined ? Math.round(rtt) : undefined;
    // A socket heartbeat proves liveness, not recovery of the HTTPS service.
    if (ready && !row.requestFailed) {
      row.state = "reachable";
      row.time = Date.now();
    } else if (!ready && !row.requestFailed && (dropped || row.state === "unknown")) {
      // Idle standbys, replaced subscriptions and HTTPS-only routes may all
      // lack a socket. None of these transitions is a failed request.
      row.state = "disconnected";
      row.time = undefined;
    }
    paint(row);
    return dropped;
  }
  function paint(row: Row) {
    if (row.paused) {
      row.status.textContent = t("Off on this device", "已在本机停用");
      row.status.dataset.state = "disabled";
      return;
    }
    const state = !navigator.onLine
      ? "offline"
      : row.connected && row.state === "failed"
        ? "degraded"
        : row.time && Date.now() - row.time > 60000 && !row.connected
          ? "stale"
          : row.state;
    const label = state === "unknown" && row.manual
      ? t("Saved only · Connect in Manage", "仅保存 · 点管理接入")
      : labels[state];
    const detail =
      row.connected && state === "reachable"
        ? t("Connected", "已连接") +
          (row.rtt === undefined ? "" : " · " + row.rtt + " ms")
        : label +
          (row.time && state !== "offline"
            ? " · " + format.format(row.time)
            : "");
    if (row.status.textContent !== detail) row.status.textContent = detail;
    if (row.status.dataset.state !== state) row.status.dataset.state = state;

    if (chat && row.active) {
      if (bar.dataset.state !== state) bar.dataset.state = state;
      const title = bar.querySelector("strong")!;
      const text =
        (row.office ? t("Post office", "邮局") : t("My PC", "我的电脑")) +
        " · " +
        row.scope;
      if (title.textContent !== text) title.textContent = text;
      const summary = bar.querySelector("span")!;
      if (summary.textContent !== label) summary.textContent = label;
    }
  }
  function refresh() {
    for (const row of entries.values()) paint(row);
  }
  // Directory reads are account work. A chat change or a newer request must
  // not let an old computer's result clear the current row's failure.
  function desktopRead() {
    const row = entries.get("desktop");
    const token = row?.token;
    return (url: string) => {
      if (!row || row !== entries.get("desktop") || row.url !== url || token !== row.token) return;
      row.requestFailed = false;
      row.state = "reachable";
      row.time = Date.now();
      paint(row);
    };
  }
  function desktopStale() {
    return entries.get("desktop")?.status.dataset.state === "stale";
  }
  function configure(
    binding: Binding | undefined,
    peer: Peer | undefined,
    current: Endpoint,
    backup: Endpoint,
    saved: readonly Office[],
    computers: readonly {
      url: string;
      ready: boolean;
      selected: boolean;
      rtt?: number;
    }[] = [],
    paused: readonly Office[] = [],
    manage?: (office: Office, anchor: HTMLButtonElement) => void,
    names?: ReadonlyMap<string, string>,
  ) {
    bar.hidden = !peer;
    list.hidden = !binding;
    const old =
      binding === owner && chat === peer ? entries : new Map<string, Row>();
    owner = binding;
    chat = peer;
    entries = new Map();
    if (!binding) return;
    const gateway = computers.find((c) => c.selected)?.url ?? binding.gateway;
    function add(
      office: Endpoint,
      role: string,
      active = false,
      standby?: string,
      disabled = false,
    ) {
      const key = standby ?? id(office);
      if (entries.has(key)) return;
      const url = office?.url ?? standby ?? gateway;
      const kind = office && sharedOffice(office);
      const name = office
        ? kind ? t("Shared office", "共用邮局")
          : t("Post office", "邮局")
        : t("Same-account PC", "同账号电脑");
      const previous = old.get(key);
      const row: Row = (previous?.url === url ? previous : undefined) ?? {
        url,
        office,
        state: "unknown",
        scope: scope[addressScope(url)],
        node: element("li", ""),
        status: element("small", ""),
      };
      row.scope = scope[addressScope(url)];

      entries.set(key, row);
      row.active = active;
      row.paused = disabled;
      row.manual = !!office && !office.presence && !active;
      if (disabled) {
        row.requestFailed = false;
        row.token = {};
        row.connected = false;
        row.time = undefined;
        row.state = "unknown";
      }
      const label = office && names?.get(office.key);
      const heading = element("strong", (label ? label + " · " : "") + name + " · " + row.scope);
      const host = element("bdi", new URL(url).host);
      const info = element("div", "");
      info.append(heading, host, row.status);
      row.node.replaceChildren(element("span", role), info);
      if (office && manage) {
        const action = element("button", t("Manage", "管理"));
        action.type = "button";
        action.dataset.manageOffice = "";
        action.setAttribute("aria-label", action.textContent + " · " + new URL(office.url).host);
        action.onclick = () => manage(office, action);
        row.node.append(action);
      }
      row.node.classList.toggle("current", active);
      paint(row);
    }
    if (peer) add(current, t("Current", "当前"), true);
    add(
      undefined,
      backup && current ? t("Preferred", "首选") : t("Paired", "已配对"),
    );
    for (const computer of computers) {
      const standby = computer.url !== gateway;
      if (standby) add(undefined, t("Standby", "待命"), false, computer.url);
      const row = entries.get(standby ? computer.url : id(undefined));
      if (!row || !standby) continue;
      row.connected = computer.ready;
      row.rtt =
        computer.rtt === undefined ? undefined : Math.round(computer.rtt);
      row.state = computer.ready ? "reachable" : "unknown";
      row.time = Date.now();
      paint(row);
    }
    if (peer && backup) add(backup, t("Backup", "备用"));
    for (const office of saved) add(office, t("Saved", "已保存"));
    for (const office of paused) add(office, t("Saved", "已保存"), false, undefined, true);
    list
      .querySelector("ul")!
      .replaceChildren(...Array.from(entries.values(), (r) => r.node));
  }
  async function watch<T>(office: Endpoint, work: () => Promise<T>) {
    const row = entries.get(id(office));
    if (!row) return work();
    const token = (row.token = {});
    function record(state: Health) {
      if (!row || entries.get(id(office)) !== row || row.token !== token)
        return;
      row.requestFailed = state !== "reachable";
      row.state = state;
      row.time = Date.now();
      paint(row);
    }
    try {
      const result = await work();
      if (result !== 0) record("reachable");
      return result;
    } catch (error) {
      const status =
        error &&
        typeof error === "object" &&
        "status" in error &&
        typeof error.status === "number"
          ? error.status
          : 0;
      if (status === 403 || status === 401) record("denied");
      else if (status === 429) record("limited");
      else if (status >= 400) record("error");
      else if (error instanceof ConnectionProblem && !error.status)
        record("failed");
      else if (
        error instanceof Error &&
        error.message.includes("identity changed")
      )
        record("invalid");
      throw error;
    }
  }
  function reset() {
    for (const row of entries.values()) {
      row.token = {};
      row.time = row.connected = row.rtt = undefined;
      row.requestFailed = false;
      row.state = "unknown";
    }
    refresh();
  }
  return { live, configure, watch, refresh, reset, localize, desktopRead, desktopStale };
}

// Only callers that already have consent for this conversation may add rows.
export function orderedOffices<T extends Office>(
  choices: readonly (T | undefined)[],
  preferred?: T,
) {
  const unique = new Map<string, T>();
  for (const office of [preferred, ...choices]) {
    if (office && !unique.has(office.key)) unique.set(office.key, office);
  }
  const rank = (o: T) =>
    o.key === preferred?.key
      ? -1
      : ({ local: 0, lan: 1, unknown: 2, public: 3 }[addressScope(o.url)] ?? 2);
  return [...unique.values()].sort((a, b) => rank(a) - rank(b));
}


// Rank only consented alternatives. A ready socket must never reintroduce
// a disabled route, including while the primary is cooling down.
export function submissionRoutes(
  via: Office,
  ranked: Office[],
  allowed: (office: Office) => boolean,
  delay: (office: Office) => number,
  ready: (office: Office) => boolean,
) {
  const alternatives = ranked.filter(o =>
    o.key !== via.key && allowed(o) && !delay(o)).slice(0, 2);
  const routes = allowed(via) ? [via, ...alternatives] : alternatives;
  if (delay(via)) {
    const index = routes.findIndex(o => o.key !== via.key && ready(o));
    if (index > 0) routes.unshift(...routes.splice(index, 1));
  }
  return routes;
}
