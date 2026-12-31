import { retiredOffice } from "./install.js";
import { credential, decode } from "./alerts.js";
import { loadDevice, type Binding } from "./device.js";
import { federatedMailboxId } from "./mailbox.js";
import { localPreference } from "./message-storage.js";
import { mailRequest } from "./office.js";
import type { Office } from "./office-request.js";
import type { Contact } from "./recipient.js";
import { hex } from "./wire.js";
import {
  contactId as id, presentation, publishNotice, subscriptionId, type Notices, type Preference,
} from "./notification-preview.js";

const key = (binding: Binding) =>
  "device-notices/" +
  hex(binding.certificate.device_ed25519_pub) +
  "/" +
  hex(binding.certificate.account_ed25519_pub);
const provider = (office: Office) => office.key + "/" + office.url;
function retiredProvider(notices?: Notices) {
  if (!notices) return false;
  const split = notices.provider.indexOf("/");
  return split > 0 && retiredOffice({
    key: notices.provider.slice(0, split), url: notices.provider.slice(split + 1),
  });
}
const random = () => hex(crypto.getRandomValues(new Uint8Array(16)));

// WebKit 268797: an installed app can resume without a click event. Snapshot
// before waiting for the app lock, while the OS may still list the alert.
// The worker's bounded hint also covers an alert removed during activation.
type NoticeHint = { token: string; issuedAt: number };
export function watchNoticeWake(
  accept: (hint: NoticeHint) => void,
  retired: () => boolean,
  refresh: (token: string) => void,
) {
  if (!(navigator as Navigator & { standalone?: boolean }).standalone ||
      !navigator.serviceWorker) return;
  let away = 0, turn = 0;
  async function resume() {
    const run = ++turn;
    if (document.hidden) {
      away = Date.now();
      return;
    }
    if (globalThis.Notification?.permission !== "granted") return;
    const now = Date.now();
    const registration = await navigator.serviceWorker.getRegistration();
    if (!registration || registration.scope !== new URL("./", location.href).href) return;
    const name = registration.scope + ".notice-wake";
    const shown = await registration.getNotifications().catch(() => []);
    const current = () => turn === run && !document.hidden && !retired();
    await navigator.locks.request(name, async () => {
      if (!current()) return;
      const cache = await caches.open(name);
      const stored = await (await cache.match(name))?.json();
      const since = Math.max(away - 1, now - 180000, stored?.seen ?? 0);
      const candidates: NoticeHint[] = [...(stored?.hints ?? [])];
      for (const { data, tag } of shown) {
        if (data?.token === tag) candidates.push(data);
      }
      if (!candidates.length || !current()) return;
      const fresh = candidates.filter(h =>
        Number.isSafeInteger(h.issuedAt) && h.issuedAt > since && h.issuedAt <= now,
      );
      if (!fresh.length && !stored?.hints?.length) return;
      // Make a claim once across reloads. A newer push belongs to the next
      // wake, never to an already visible session.
      await cache.put(name, Response.json({
        seen: now, hints: candidates.filter(h => h.issuedAt > now).slice(0, 2),
      }));
      if (!current()) return;
      const tokens = new Set(fresh.map(h => h.token));
      // Reconcile up to the same two scopes as the worker cache even when
      // there is no unambiguous navigation target or a draft is being edited.
      for (const token of [...tokens].slice(0, 2))
        if (/^[a-f0-9]{32}$/.test(token)) refresh(token);
      if (tokens.size === 1 && /^[a-f0-9]{32}$/.test(fresh[0].token))
        accept(fresh[0]);
    });
  }
  const observe = () => void resume().catch(() => {});
  document.addEventListener("visibilitychange", observe);
  observe();
}

export async function notificationTarget(
  binding: Binding,
  token: string,
  peers: Contact[],
) {
  const preference = await localPreference<Preference>(key(binding));
  for (const state of [preference?.pending, preference?.active]) {
    if (state?.revision === token) return;
    if (state) {
      const target = peers.find((peer) => state.tokens[id(peer)] === token);
      if (target) return target;
    }
  }
  // Legacy mailbox preferences predate the device map. Treat them only as
  // a lookup key, never as authority to restore a removed device.
  const legacy = await localPreference<Contact>("push-target/" + token);
  return legacy && peers.find((peer) => id(peer) === id(legacy));
}

type Selection = {
  binding?: Binding;
  source?: Contact;
  peer?: Contact;
  offices: Office[];
};
type Action = "status" | "enable" | "disable" | "test" | "mute" | "sync";
export function notificationSettings(
  t: Translate,
  current: () => Selection,
  open: (page: string) => void,
) {
  const button = (name: string) =>
    document.getElementById(name) as HTMLButtonElement;
  const summary = document.getElementById("notify-summary")!;
  const status = document.getElementById("notify-status")!;
  const chatStatus = document.getElementById("mute-status")!;
  const toggle = button("notify-switch"),
    preview = button("notify-preview"),
    mute = button("mute-chat"),
    test = button("notify-test"),
    repair = button("notify-repair"),
    settings = button("chat-notifications");
  const messages = () => ({
    install: t(
      "Open Mesh Talk from your Home Screen on a device that supports notifications.",
      "请从主屏幕打开 Mesh Talk，并确认设备支持通知。",
    ),
    denied: t(
      "Allow Mesh Talk notifications in system settings, then return here.",
      "请在系统设置中允许 Mesh Talk 发送通知，再回到这里。",
    ),
    dismissed: t(
      "You can allow notifications later.",
      "这次没有开启，随时可以再试。",
    ),
    connect: t(
      "Connect a public post office to receive alerts away from your computer.",
      "先接入公网邮局，离开电脑后也能收到提醒。",
    ),
    unsupported: t(
      "This connection only supports individual chat settings. Check connection settings in a chat.",
      "当前连接不支持统一设置。可在聊天的连接设置中查看逐聊提醒。",
    ),
    offline: t(
      "Can’t confirm this change. Reconnect and check again.",
      "暂时无法确认。请联网后重新检查。",
    ),
    provider: t(
      "Reconnect the original notification provider to manage these alerts.",
      "请连回原来的通知邮局，再管理本机提醒。",
    ),
    changed: t(
      "Settings changed. Check again before updating.",
      "设置有变化，请重新检查后再操作。",
    ),
    confirm: t(
      "Confirm to update notifications for your contacts.",
      "联系人有变化，请确认更新通知。",
    ),
    capacity: t(
      "Too many conversations to enable together. Current settings were kept.",
      "聊天数量超出统一设置上限，已保留原设置。",
    ),
    missing: t(
      "The subscription needs to be renewed.",
      "本机订阅已失效，请重新开启。",
    ),
    failed: t(
      "Could not update. Check the connection and try again.",
      "更新未完成，请检查连接后重试。",
    ),
  });
  type Issue = keyof ReturnType<typeof messages>;
  let saved: Preference = {},
    issue: Issue | undefined,
    checked = false,
    legacy = false,
    busy = false,
    loading = true,
    generation = 0;
  let peers: Contact[] | undefined, roster: string | undefined;
  let directory: Map<string, Contact> | undefined;
  let published: string | undefined, publication = 0;
  let privacyError = false, revoked = false, missing = false;
  let availability: Awaited<ReturnType<typeof publishNotice>>;
  // Granting OS notification permission never opts in to displaying names.
  const showsName = () => saved.showSender === true;
  const view = (state: Preference) =>
    revoked || missing ? undefined : presentation(state, directory, t("en", "zh") === "zh");
  async function persist(binding: Binding, state: Preference) {
    const owner = generation;
    const valid = () => generation === owner && current().binding === binding;
    ++publication;
    let updated = "";
    const done = await publishNotice(key(binding), state, (stored) => {
      const data = view(stored);
      updated = JSON.stringify(data) ?? "";
      return data;
    }, valid);
    if (!done || !valid()) throw Error("changed");
    availability = done;
    published = updated;
  }
  function refreshPreview() {
    const { binding } = current();
    if (!binding || !saved.active || busy || loading || saved.pending) return;
    const data = JSON.stringify(view(saved)) ?? "";
    if (data === published) return;
    const turn = ++publication;
    const valid = () => turn === publication && current().binding === binding;
    published = data;
    void publishNotice(key(binding), undefined, (state) => {
      if (state.active?.revision !== saved.active?.revision ||
          !!state.showSender !== !!saved.showSender) throw Error("changed");
      return view(state);
    }, valid).then(result => {
      if (!valid() || !result) return;
      availability = result;
      renderPrivacy();
    }).catch(() => {
      if (!valid()) return;
      published = undefined;
      availability = "unavailable";
      renderPrivacy();
    });
  }
  document.getElementById("details")!.addEventListener("language-changed", () => {
    render();
    refreshPreview();
  });
  const capable = () =>
    !!(
      globalThis.Notification &&
      globalThis.PushManager &&
      navigator.serviceWorker
    );
  const officeFor = (state: Preference) => {
    const pinned = state.pending?.provider ?? state.active?.provider;
    return current().offices.find(
      (office) => !pinned || provider(office) === pinned,
    );
  };
  const problem = () =>
    !capable()
      ? "install"
      : Notification.permission === "denied"
        ? "denied"
        : !officeFor(saved) || !current().source
          ? saved.active || saved.pending
            ? "provider"
            : "connect"
          : !navigator.onLine
            ? "offline"
            : issue;
  function renderPrivacy() {
    const names = showsName();
    preview.setAttribute("aria-checked", String(names));
    preview.disabled = loading || busy || !current().binding;
    document.getElementById("preview-name")!.textContent = names ? t("Alex", "小林") : "Mesh Talk";
    document.getElementById("preview-body")!.textContent = names
      ? t("New message", "有一条新消息") : t("New chat activity", "聊天有新动态");
    const warning = document.getElementById("preview-error")!;
    warning.hidden = !privacyError && !(names && (availability === "unavailable" || availability === "limited"));
    warning.textContent = privacyError
      ? t("Couldn’t save the preview setting. Try again.", "未能保存预览设置，请重试。")
      : availability === "limited"
        ? t("Some lock screen alerts may hide names. Reopen Notifications to retry.",
          "锁屏时可能不显示姓名，重新打开新消息通知设置即可重试。")
        : t("Sender names are unavailable on this device.", "此设备暂时无法显示发送方。");
  }
  function render() {
    const active = saved.active;
    const peer = current().peer;
    const error = problem();
    const ready = checked && active && !error;
    summary.textContent = loading
      ? t("Checking…", "正在检查…")
      : error === "denied"
        ? t("System notifications blocked", "系统通知已关闭")
        : active || saved.pending
          ? ready
            ? t("On for this device", "本机已开启")
            : t("Check notification settings", "需检查设置")
          : legacy
            ? t("Individual chats", "已按聊天设置")
            : t("Alerts on this device", "在此设备上接收提醒");
    toggle.setAttribute("aria-checked", String(!!active));
    renderPrivacy();
    toggle.disabled =
      busy ||
      loading ||
      !officeFor(saved) ||
      !navigator.onLine ||
      (!active &&
        (!capable() || error === "denied" || error === "unsupported"));
    const eligible = !!peer && peers?.some((p) => p.account === peer.account);
    mute.hidden = !active || !eligible;
    settings.hidden = !mute.hidden;
    mute.disabled = busy || loading;
    mute.setAttribute(
      "aria-checked",
      String(!!peer && !!active?.muted.includes(peer.account)),
    );
    test.hidden = !ready;
    test.disabled = busy;
    repair.hidden =
      busy || loading || !error || error === "install" || error === "denied";
    repair.textContent =
      error === "connect" || error === "provider" || error === "unsupported"
        ? t("Connection settings", "连接设置")
        : error === "confirm" || error === "missing"
          ? t("Update notifications", "更新通知")
          : t("Check again", "重新检查");
    status.textContent = busy
      ? t("Checking…", "正在确认…")
      : error
        ? messages()[error]
        : ready
          ? !Object.keys(active.tokens).length
            ? t("No chats will notify you yet.", "暂无会触发提醒的聊天。")
            : active.muted.length
              ? t("Muted chats · ", "已免打扰 · ") + active.muted.length
              : t(
                  "On for all contacts on this device.",
                  "已为此设备上的所有联系人开启。",
                )
          : legacy
            ? t(
                "Individual chat alerts are still active.",
                "原有逐聊提醒仍然有效。",
              )
            : active
              ? t(
                  "Check your connection to confirm alerts.",
                  "请联网确认通知状态。",
                )
              : t(
                  "Enable once for all contacts on this device.",
                  "一次开启，适用于本机所有联系人。",
                );
    for (const control of document.querySelectorAll<HTMLElement>(
      "#alerts [data-op=subscribe], #alerts [data-op=unsubscribe], #alerts [data-op=switch], #alerts [data-op=test], #legacy-explanation",
    ))
      control.hidden = !!active || !!saved.pending;
    document.querySelector("#alerts > summary")!.textContent =
      active || saved.pending
        ? t("Post office passkey", "邮局通行密钥")
        : t("Public office alerts and passkeys", "公网邮局提醒与通行密钥");
  }

  async function run(action: Action) {
    if (busy || loading) return;
    const { binding, source, peer } = current();
    const selected = officeFor(saved);
    if (!binding || !source || !selected || !navigator.onLine) {
      if (action === "mute")
        chatStatus.textContent = messages()[problem() ?? "failed"];
      return render();
    }
    const office = { key: selected.key, url: selected.url };
    const owner = generation;
    const targets = peers,
      version = roster;
    const guard = () => {
      if (
        generation !== owner ||
        binding !== current().binding ||
        source !== current().source ||
        !current().offices.some((o) => provider(o) === provider(office)) ||
        (action === "mute" && current().peer?.account !== peer?.account)
      )
        throw Error("changed");
    };
    busy = true;
    issue = undefined;
    chatStatus.textContent = "";
    render();
    let queued = false;
    try {
      // iOS requires a user gesture. No storage, lock or network await first.
      if (action === "enable") {
        if (!capable()) throw Error("install");
        const permission =
          Notification.permission === "default"
            ? await Notification.requestPermission()
            : Notification.permission;
        if (permission !== "granted")
          throw Error(permission === "denied" ? "denied" : "dismissed");
      }
      if (!navigator.onLine) throw Error("offline");
      await navigator.locks.request(
        key(binding),
        { ifAvailable: true },
        async (lock) => {
          if (!lock) throw Error("changed");
          guard();
          const stored =
            (await localPreference<Preference>(key(binding))) ?? {};
          guard();
          if (
            provider(office) !==
            (stored.pending?.provider ??
              stored.active?.provider ??
              provider(office))
          )
            throw Error("provider");
          const device = await loadDevice();
          const box = hex(await federatedMailboxId(device, source));
          const request = async (data: object) => {
            guard();
            const answer = await mailRequest(
              office,
              { ...device, certificate: binding.certificate },
              hex(binding.certificate.account_ed25519_pub),
              box,
              "mobile",
              JSON.stringify({ inbox: 1, ...data }),
            );
            guard();
            return answer;
          };
          const info = await request({ op: "status" });
          if (info.inbox?.version !== 1) throw Error("unsupported");
          const { revision, count } = info.inbox;
          if (
            (revision !== null &&
              (typeof revision !== "string" ||
                !/^[a-f0-9]{32}$/.test(revision))) ||
            !Number.isSafeInteger(count) ||
            count < 0 ||
            count > 96
          )
            throw Error("failed");
          legacy = info.inbox.legacy;
          if (
            stored.pending &&
            (stored.pending.revision === revision ||
              (stored.active?.revision ?? null) === revision)
          ) {
            if (stored.pending.revision === revision)
              stored.active = stored.pending;
            delete stored.pending;
            await persist(binding, stored);
            guard();
          }
          const active = stored.active;
          const changed = active?.revision !== saved.active?.revision;
          saved = stored;
          const matches =
            revision === (active?.revision ?? null) &&
            !stored.pending &&
            count === Object.keys(active?.tokens ?? {}).length;
          if (changed && action !== "status") throw Error("changed");
          if (action === "disable") {
            if (!active || (revision && active.revision !== revision))
              throw Error("changed");
            if (
              (count || revision) &&
              !(await request({ op: "unsubscribe", previous: revision })).ok
            )
              throw Error("failed");
            const stopped = { muted: active.muted, showSender: stored.showSender === true };
            await persist(binding, stopped);
            guard();
            saved = stopped;
            checked = false;
            return;
          }
          if (action !== "enable" && !matches) throw Error("missing");
          if (!info.pushKey) throw Error("unsupported");
          if (action === "status" && !active) return;
          if (!active && action !== "enable") throw Error("changed");
          if (!capable() || Notification.permission !== "granted")
            throw Error("missing");
          const manager = (await navigator.serviceWorker.getRegistration())
            ?.pushManager;
          if (!manager) throw Error("install");
          const prior = await manager.getSubscription();
          guard();
          const pushKey = decode(info.pushKey);
          if (
            prior &&
            (!prior.options.applicationServerKey ||
              hex(new Uint8Array(prior.options.applicationServerKey)) !==
                hex(pushKey))
          )
            throw Error("provider");
          if (
            action !== "enable" &&
            (!prior ||
              !info.enabled ||
              (await subscriptionId(prior)) !== active?.subscription)
          )
            throw Error("missing");
          guard();
          missing = false;
          if (action === "status") {
            if (version !== undefined && version !== active?.roster)
              throw Error("confirm");
            checked = true;
            return;
          }
          const submit = async (data: {
            op: string;
            previous: string | null;
          }) => {
            let reply = await request(data);
            if (reply.challenge) {
              if (action === "sync") throw Error("confirm");
              reply = await request({
                ...data,
                response: await credential(data.op, reply),
              });
            }
            if (!reply.ok) throw Error("failed");
          };
          if (action === "test") {
            await submit({ op: "test", previous: revision } as const);
            queued = true;
            return;
          }
          if (action === "sync" && info.id) throw Error("confirm");
          if (!targets || version === undefined) throw Error("failed");
          if (
            action === "enable" &&
            legacy &&
            !window.confirm(
              t(
                "Replace individual alerts with notifications for all contacts on this device?",
                "用本机所有联系人的通知设置替换原有逐聊提醒？",
              ),
            )
          )
            return;
          const muted = new Set(
            (active?.muted ?? stored.muted ?? []).filter((account) =>
              targets.some((p) => p.account === account),
            ),
          );
          if (action === "mute" && peer) {
            if (muted.has(peer.account)) muted.delete(peer.account);
            else muted.add(peer.account);
          }
          const next: Notices = {
            provider: provider(office),
            revision: random(),
            roster: version,
            subscription: "",
            muted: [...muted],
            tokens: {},
          };
          const list = [];
          for (const contact of targets) {
            if (muted.has(contact.account)) continue;
            const target = hex(await federatedMailboxId(device, contact));
            if (target === box) continue;
            const token = active?.tokens[id(contact)] ?? random();
            next.tokens[id(contact)] = token;
            list.push([target, token]);
          }
          if (list.length > 96) throw Error("capacity");
          guard();
          const subscription =
            prior ??
            (await manager.subscribe({
              userVisibleOnly: true,
              applicationServerKey: pushKey,
            }));
          next.subscription = await subscriptionId(subscription);
          guard();
          if (version !== roster) throw Error("changed");
          // Persist the bounded map before publishing tokens. A lost reply can be
          // reconciled by status without subscribing twice or losing the deep link.
          const showSender = stored.showSender === true;
          const pending = { ...stored, showSender, pending: next };
          await persist(binding, pending);
          guard();
          saved = pending;
          const data = {
            op: "subscribe",
            previous: revision,
            targets: list,
            token: next.revision,
            subscription: subscription.toJSON(),
          };
          await submit(data);
          const confirmed = { active: next, showSender };
          await persist(binding, confirmed);
          guard();
          saved = confirmed;
          checked = true;
          legacy = false;
        },
      );
    } catch (e) {
      if (owner !== generation) return;
      issue =
        e instanceof Error && Object.hasOwn(messages(), e.message)
          ? (e.message as Issue)
          : "failed";
      if (issue === "missing" || issue === "denied") missing = true;
      if (action === "mute" && current().peer?.account === peer?.account)
        chatStatus.textContent = messages()[issue];
    } finally {
      if (owner === generation) {
        busy = false;
        render();
        refreshPreview();
        if (queued)
          status.textContent = t(
            "Test queued. Check Notification Center.",
            "测试已排队，请查看通知中心。",
          );
        if (!issue && version !== roster) sync();
      }
    }
  }
  function sync() {
    const active = saved.active;
    if (
      active &&
      roster !== undefined &&
      active.roster !== roster &&
      !saved.pending &&
      !document.hidden &&
      !problem()
    )
      void run("sync");
  }
  toggle.onclick = () => void run(saved.active ? "disable" : "enable");
  preview.onclick = async () => {
    const { binding } = current();
    if (!binding || busy || loading) return;
    const owner = generation;
    const version = roster;
    const showSender = !showsName();
    busy = true;
    privacyError = false;
    // A local change does not recheck the provider or move its controls.
    renderPrivacy();
    try {
      await navigator.locks.request(key(binding), { ifAvailable: true }, async lock => {
        if (!lock) throw Error("changed");
        const stored = await localPreference<Preference>(key(binding));
        if (owner !== generation || current().binding !== binding) return;
        const next = { ...stored, showSender };
        await persist(binding, next);
        saved = next;
      });
    } catch {
      if (owner === generation) privacyError = true;
    } finally {
      if (owner === generation) {
        busy = false;
        render();
        refreshPreview();
        if (version !== roster) sync();
      }
    }
  };
  mute.onclick = () => void run("mute");
  settings.onclick = () => open("notifications");
  test.onclick = () => void run("test");
  repair.onclick = () => {
    const error = problem();
    if (error === "connect" || error === "provider" || error === "unsupported")
      open("nodes");
    else
      void run(
        error === "confirm" || error === "missing" ? "enable" : "status",
      );
  };
  return {
    // A push may expedite the existing inbox owner. It may not introduce
    // an office, a recipient, or an unconfirmed subscription.
    inbox(token: string) {
      const active = saved.active;
      if (!active || saved.pending || revoked || missing || !directory ||
          active.revision === token) return;
      const office = officeFor(saved);
      if (!office) return;
      const target = Object.keys(active.tokens).find(k => active.tokens[k] === token);
      const peer = target && directory.get(target);
      if (peer && !active.muted.includes(peer.account)) return { office, peer };
    },
    async bind(binding: Binding) {
      const owner = ++generation;
      ++publication;
      directory = published = undefined;
      missing = revoked = privacyError = false;
      availability = undefined;
      saved = {};
      checked = legacy = busy = false;
      loading = true;
      peers = roster = issue = undefined;
      try {
        const stored = await localPreference<Preference>(key(binding));
        if (owner !== generation) return;
        saved = stored ?? {};
        // A retired provider cannot service unsubscribe. Drop only its local
        // registration, never subscribe to a different provider on its behalf.
        if (retiredProvider(saved.active) || retiredProvider(saved.pending)) {
          await navigator.locks.request(key(binding), async () => {
            const prior = await localPreference<Preference>(key(binding));
            if (!prior || owner !== generation) return;
            const next = { ...prior };
            for (const slot of ["active", "pending"] as const) {
              if (retiredProvider(next[slot])) {
                next.muted ??= next[slot]?.muted;
                delete next[slot];
              }
            }
            await persist(binding, next);
            saved = next;
          });
        }
      } catch {
        if (owner === generation) issue = "failed";
      } finally {
        if (owner === generation) {
          loading = false;
          render();
          if (directory) refreshPreview();
          sync();
        }
      }
    },
    directory(contacts: Contact[]) {
      const unique = new Map(contacts.map((p) => [id(p), p]));
      const next = [...unique.keys()].sort().join(",");
      const changed = next !== roster;
      directory = unique;
      revoked = false;
      peers = [...unique.values()];
      roster = next;
      refreshPreview();
      if (changed) sync();
    },
    renamed(peer: Contact) {
      if (!directory) return;
      for (const [key, device] of directory) {
        if (device.account === peer.account)
          directory.set(key, { ...device, remark: peer.remark });
      }
      refreshPreview();
    },
    denied() {
      revoked = true;
      directory = peers = roster = undefined;
      refreshPreview();
    },
    resume() {
      if (document.hidden || busy || loading) return;
      if (document.getElementById("notifications")?.getClientRects().length) {
        render();
        if (navigator.onLine && officeFor(saved) && capable())
          void run("status");
      } else sync();
    },
    show(page: string) {
      chatStatus.textContent = "";
      // Retry a failed local publication only on an explicit settings visit.
      // A successful view remains coalesced during ordinary roster updates.
      if (page === "notifications" && availability && availability !== "saved") {
        published = undefined;
        refreshPreview();
      }
      render();
      if (
        page === "notifications" &&
        navigator.onLine &&
        officeFor(saved) &&
        capable()
      )
        void run("status");
    },
  };
}
