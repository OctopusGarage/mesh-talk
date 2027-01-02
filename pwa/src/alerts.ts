import { loadDevice, savedBinding } from "./device.js";
import { federatedMailbox } from "./mailbox.js";
import { mailRequest } from "./office.js";
import { localPreference } from "./message-storage.js";
import { hex } from "./wire.js";
import type { PublicDevice } from "./device.js";
import type { MobileReply, Office } from "./office-request.js";

type Selection = {
  peer?: { public: PublicDevice };
  office?: Office;
};

const random = (n: number) => crypto.getRandomValues(new Uint8Array(n));
export const decode = (s: string) =>
  Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
    c.charCodeAt(0),
  );
export async function credential(op: string, info: MobileReply) {
  if (!info.challenge || (op !== "register" && !info.id))
    throw Error("changed");
  const common = { challenge: decode(info.challenge), timeout: 60000 };
  const c =
    op === "register"
      ? await navigator.credentials.create({
          publicKey: {
            ...common,
            rp: { name: "Mesh Talk Post Office" },
            user: {
              id: random(32),
              name: "Mesh Talk office",
              displayName: "Mesh Talk",
            },
            authenticatorSelection: { userVerification: "required" },
            pubKeyCredParams: [{ type: "public-key", alg: -7 }],
          },
        })
      : await navigator.credentials.get({
          publicKey: {
            ...common,
            allowCredentials: [{ type: "public-key", id: decode(info.id!) }],
            userVerification: "required",
          },
        });
  if (!(c instanceof PublicKeyCredential)) throw Error("changed");
  return c.toJSON();
}
export function alerts(t: Translate, current: () => Selection) {
  const section = document.getElementById("alerts")!;
  const status = document.getElementById("alert-status")!;
  const buttons = section.querySelectorAll("button");
  section.onclick = async (event) => {
    if (!(event.target instanceof Element)) return;
    const op = event.target.closest("button")?.dataset.op;
    if (!op) return;
    delete status.dataset.access;
    const { peer, office } = current();
    if (!office || !peer) {
      status.textContent = t(
        "Connect a public post office to enable notifications.",
        "请先接入公网邮局以启用通知。",
      );
      return;
    }
    const requireCurrent = () => {
      const selected = current();
      if (selected.office !== office || selected.peer !== peer)
        throw Error("changed");
    };
    for (const button of buttons) button.disabled = true;
    try {
      if (op === "switch") {
        if (
          !window.confirm(
            t(
              "Stop all notifications from the previous office on this install? Enable each chat again at the new office.",
              "停止此安装实例上原邮局的所有通知？切换后请逐个聊天重新开启。",
            ),
          )
        )
          return;
        const registration = await navigator.serviceWorker?.getRegistration();
        if (!registration?.pushManager) throw Error("install");
        const old = await registration.pushManager.getSubscription();
        requireCurrent();
        if (old && !(await old.unsubscribe())) throw Error("changed");
        status.textContent = t(
          "Previous subscription stopped. Enable alerts here.",
          "已停用原订阅，请在此开启提醒。",
        );
        return;
      }
      if (op === "subscribe") {
        if (!globalThis.Notification || !globalThis.PushManager)
          throw Error("install");
        const permission =
          Notification.permission === "default"
            ? await Notification.requestPermission()
            : Notification.permission;
        requireCurrent();
        if (permission !== "granted")
          throw Error(permission === "denied" ? "permission" : "dismissed");
      }
      status.textContent = t("Checking…", "正在检查…");
      const device = await loadDevice();
      const binding = await savedBinding();
      if (!binding) throw Error("changed");
      const { certificate } = binding;
      const box = await federatedMailbox(device, peer);
      const request = async (data: object) => {
        requireCurrent();
        const reply = await mailRequest(
          office,
          { ...device, certificate },
          hex(certificate.account_ed25519_pub),
          hex(box.id),
          "mobile",
          JSON.stringify(data),
        );
        requireCurrent();
        return reply;
      };
      const info = await request({ op: "status" });
      if (info.version !== 1) throw Error("unsupported");
      if (op === "status") {
        status.textContent = [
          info.id
            ? t("Passkey enabled", "已启用通行密钥")
            : t("No passkey", "未启用通行密钥"),
          info.enabled
            ? t("Alerts on", "已开启提醒")
            : t("Alerts off", "已关闭提醒"),
        ].join(" · ");
        return;
      }
      const data: {
        op: string;
        subscription?: PushSubscriptionJSON;
        token?: string;
      } = { op };
      if (op === "subscribe") {
        if (!info.pushKey) throw Error("config");
        const registration = await navigator.serviceWorker.getRegistration();
        if (!registration) throw Error("install");
        const manager = registration.pushManager;
        const prior = await manager.getSubscription();
        requireCurrent();
        const key = decode(info.pushKey);
        if (
          prior &&
          (!prior.options.applicationServerKey ||
            hex(new Uint8Array(prior.options.applicationServerKey)) !==
              hex(key))
        )
          throw Error("primary");
        const sub =
          prior ??
          (await manager.subscribe({
            userVisibleOnly: true,
            applicationServerKey: key,
          }));
        requireCurrent();
        data.subscription = sub.toJSON();
        const name = "push-token/" + office.key + "/" + hex(box.id);
        const existing = await localPreference(name);
        data.token =
          typeof existing === "string" && /^[a-f0-9]{32}$/.test(existing)
            ? existing
            : hex(random(16));
        await localPreference(name, data.token);
        await localPreference("push-target/" + data.token, peer);
      }
      let answer = await request(data);
      if (answer.challenge)
        answer = await request({
          ...data,
          response: await credential(op, answer),
        });
      if (answer?.ok !== true) throw Error("changed");
      status.textContent =
        op === "test"
          ? t("Test queued.", "测试通知已排队。")
          : t("Updated.", "已更新。");
    } catch (error) {
      if (error instanceof Error && error.message === "permission") status.dataset.access = "blocked";
      const messages: Record<string, string> = {
        install: t(
          "Open from your Home Screen on a supported device.",
          "请在支持通知的设备上从主屏幕打开。",
        ),
        dismissed: t(
          "Notifications remain off. You can enable them later.",
          "通知尚未开启，稍后可再次申请。",
        ),
        permission: t(
          "Allow notifications in site or system settings, then return and enable alerts.",
          "请在网站或系统设置中允许通知，返回后再次开启提醒。",
        ),
        config: t(
          "Push is unavailable on this office.",
          "此邮局尚未配置推送。",
        ),
        primary: t(
          "Another office manages notifications.",
          "另一邮局正在管理通知。",
        ),
      };
      status.textContent =
        (error instanceof Error &&
          Object.hasOwn(messages, error.message) &&
          messages[error.message]) ||
        t(
          "Could not update. Check office support and authorization.",
          "更新失败，请检查邮局支持情况与授权。",
        );
    } finally {
      for (const button of buttons) button.disabled = false;
    }
  };
}
