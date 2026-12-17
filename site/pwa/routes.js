import { ConnectionProblem, element } from "./connection.js";
import { gatewayChallenge } from "./recipient.js";
import { checkOffice } from "./office.js";

// Classify the configured address only. DNS names may use split DNS or a VPN.
export function addressScope(url) {
  const host = new URL(url).hostname.toLowerCase().replace(/\.$/, "");
  if (host === "localhost" || host.endsWith(".localhost") || host === "[::1]")
    return "local";
  if (host.endsWith(".local") || /^\[(f[cd]|fe[89ab])/.test(host)) return "lan";
  if (/^\[[23][\da-f]{3}:/.test(host) && !host.startsWith("[2001:db8:"))
    return "public";
  if (host.endsWith(".workers.dev")) return "public";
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

export function routePanel(t, locale = navigator.language) {
  const bar = document.getElementById("forwarding");
  const list = document.getElementById("nodes");
  let format, scope, labels;
  function localize(locale) {
    format = new Intl.DateTimeFormat(locale, {
      hour: "numeric",
      minute: "2-digit",
      second: "2-digit",
    });
    scope = {
      local: t("Loopback", "本机"),
      lan: t("LAN", "内网"),
      public: t("Public", "外网"),
      unknown: t("Scope unknown", "范围未知"),
    };
    labels = {
      unknown: t("Not checked", "未检测"),
      checking: t("Checking…", "检测中…"),
      reachable: t("Reachable", "可达"),
      failed: t("Unreachable", "不可达"),
      invalid: t("Unverified", "验证失败"),
      denied: t("Access denied", "无权限"),
      offline: t("Phone offline", "手机离线"),
      stale: t("Recheck", "待复查"),
      error: t("Service error", "服务异常"),
    };
  }
  localize(locale);
  const id = (office) => (office ? office.url + "|" + office.key : "desktop");
  let owner,
    chat,
    entries = new Map(),
    pending;
  function paint(row) {
    const state = !navigator.onLine
      ? "offline"
      : pending === row
        ? "checking"
        : row.time && Date.now() - row.time > 60000
          ? "stale"
          : row.state;
    const label = labels[state];
    row.status.textContent =
      label +
      (row.time && state !== "offline" && state !== "checking"
        ? " · " + format.format(row.time)
        : "");
    row.status.dataset.state = state;
    row.button.disabled = !!pending || !navigator.onLine;
    if (chat && row.active) {
      bar.dataset.state = state;
      bar.querySelector("strong").textContent =
        (row.office ? t("Post office", "邮局") : t("My PC", "我的电脑")) +
        " · " +
        row.scope;
      bar.querySelector("span").textContent = label;
    }
  }
  function refresh() {
    for (const row of entries.values()) paint(row);
  }
  function configure(binding, peer, current, backup, saved) {
    bar.hidden = !peer;
    list.hidden = !binding;
    const old = binding === owner && chat === peer ? entries : new Map();
    owner = binding;
    chat = peer;
    entries = new Map();
    if (!binding) return;
    function add(office, role, active = false) {
      const key = id(office);
      if (entries.has(key)) return;
      const url = office?.url ?? binding.gateway;
      const name = office
        ? t("Post office", "邮局")
        : t("Same-account PC", "同账号电脑");
      const row = old.get(key) ?? {
        office,
        state: "unknown",
        scope: scope[addressScope(url)],
        node: element("li", ""),
        status: element("small", ""),
        button: element("button", t("Check", "检测")),
      };
      row.scope = scope[addressScope(url)];
      row.button.textContent = t("Check", "检测");
      entries.set(key, row);
      row.active = active;
      const heading = element("strong", name + " · " + row.scope);
      const host = element("bdi", new URL(url).host);
      const info = element("div", "");
      info.append(heading, host, row.status);
      row.button.type = "button";
      row.button.setAttribute(
        "aria-label",
        t("Check ", "检测 ") + name + " " + host.textContent,
      );
      row.button.onclick = async () => {
        if (pending || !navigator.onLine) return;
        pending = row;
        refresh();
        try {
          await watch(office, () =>
            office ? checkOffice(office) : gatewayChallenge(binding),
          );
        } catch {
          /* The result is shown on this node. */
        } finally {
          pending = undefined;
          refresh();
        }
      };
      row.node.replaceChildren(element("span", role), info, row.button);
      row.node.classList.toggle("current", active);
      paint(row);
    }
    if (peer) add(current, t("Current", "当前"), true);
    add(
      undefined,
      backup && current ? t("Preferred", "首选") : t("Paired", "已配对"),
    );
    if (peer && backup) add(backup, t("Backup", "备用"));
    for (const office of saved) add(office, t("Saved", "已保存"));
    list
      .querySelector("ul")
      .replaceChildren(...Array.from(entries.values(), (r) => r.node));
  }
  async function watch(office, work) {
    const row = entries.get(id(office));
    if (!row) return work();
    const token = (row.token = {});
    function record(state) {
      if (entries.get(id(office)) !== row || row.token !== token) return;
      row.state = state;
      row.time = Date.now();
      paint(row);
    }
    try {
      const result = await work();
      if (result !== 0) record("reachable");
      return result;
    } catch (error) {
      if (error.status === 403 || error.status === 401) record("denied");
      else if (error.status >= 400) record("error");
      else if (error instanceof ConnectionProblem && !error.status)
        record("failed");
      else if (pending === row || error.message?.includes("identity changed"))
        record("invalid");
      throw error;
    }
  }
  function reset() {
    for (const row of entries.values()) {
      row.token = row.time = undefined;
      row.state = "unknown";
    }
    refresh();
  }
  return { configure, watch, refresh, reset, localize };
}

// Only callers that already have consent for this conversation may add rows.
export function orderedOffices(choices, preferred) {
  const unique = new Map();
  for (const office of [preferred, ...choices]) {
    if (office && !unique.has(office.key)) unique.set(office.key, office);
    if (unique.size === 8) break;
  }
  const rank = (o) =>
    o.key === preferred?.key
      ? -1
      : ({ local: 0, lan: 1, unknown: 2, public: 3 }[addressScope(o.url)] ?? 2);
  return [...unique.values()].sort((a, b) => rank(a) - rank(b));
}
