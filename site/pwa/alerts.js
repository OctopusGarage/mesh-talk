import { loadDevice, savedBinding } from "./device.js";
import { federatedMailbox } from "./mailbox.js";
import { mailRequest } from "./office.js";
import { localPreference } from "./outbox.js";
import { hex } from "./wire.js";
const random = (n) => crypto.getRandomValues(new Uint8Array(n));
const decode = (s) =>
  Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
    c.charCodeAt(0),
  );
export async function credential(op, info) {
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
            allowCredentials: [{ type: "public-key", id: decode(info.id) }],
            userVerification: "required",
          },
        });
  return c.toJSON();
}
export function alerts(t, current) {
  const section = document.getElementById("alerts");
  const status = document.getElementById("alert-status");
  const buttons = section.querySelectorAll("button");
  section.onclick = async (event) => {
    const op = event.target.closest("button")?.dataset.op;
    if (!op) return;
    const { peer, office } = current();
    if (!office || !peer) {
      status.textContent = t(
        "Select a public post office for this chat first.",
        "请先为本次聊天选择公网邮局。",
      );
      return;
    }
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
        const registration = await navigator.serviceWorker.getRegistration();
        const old = await registration?.pushManager?.getSubscription();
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
        if ((await Notification.requestPermission()) !== "granted")
          throw Error("permission");
      }
      status.textContent = t("Checking…", "正在检查…");
      const device = await loadDevice();
      const { certificate } = await savedBinding();
      const box = await federatedMailbox(device, peer);
      const request = async (data) => {
        const selected = current();
        if (selected.office !== office || selected.peer !== peer)
          throw Error("changed");
        return mailRequest(
          office,
          { ...device, certificate },
          hex(certificate.account_ed25519_pub),
          hex(box.id),
          "mobile",
          JSON.stringify(data),
        );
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
      const data = { op };
      if (op === "subscribe") {
        if (!info.pushKey) throw Error("config");
        const registration = await navigator.serviceWorker.getRegistration();
        const manager = registration.pushManager;
        const prior = await manager.getSubscription();
        const key = decode(info.pushKey);
        if (
          prior &&
          hex(new Uint8Array(prior.options.applicationServerKey)) !== hex(key)
        )
          throw Error("primary");
        const sub =
          prior ??
          (await manager.subscribe({
            userVisibleOnly: true,
            applicationServerKey: key,
          }));
        data.subscription = sub.toJSON();
        const name = "push-token/" + office.key + "/" + hex(box.id);
        data.token = (await localPreference(name)) || hex(random(16));
        await localPreference(name, data.token);
        await localPreference("push-target/" + data.token, peer);
      }
      let answer = await request(data);
      if (answer.challenge)
        answer = await request({
          ...data,
          response: await credential(op, answer),
        });
      // Older offices acknowledge mute with an empty object. Verify its effect.
      if (op === "unsubscribe") {
        const after = await request({ op: "status" });
        if (after.enabled !== false) throw Error("changed");
      } else if (answer?.ok !== true) throw Error("changed");
      status.textContent =
        op === "test"
          ? t("Test queued.", "测试通知已排队。")
          : t("Updated.", "已更新。");
    } catch (error) {
      status.textContent =
        {
          install: t(
            "Open from your Home Screen on a supported device.",
            "请在支持通知的设备上从主屏幕打开。",
          ),
          permission: t(
            "Allow notifications in system settings.",
            "请在系统设置允许通知。",
          ),
          config: t(
            "Push is unavailable on this office.",
            "此邮局尚未配置推送。",
          ),
          primary: t(
            "Another office manages notifications.",
            "另一邮局正在管理通知。",
          ),
        }[error.message] ||
        t(
          "Could not update. Check office support and authorization.",
          "更新失败，请检查邮局支持情况与授权。",
        );
    } finally {
      for (const button of buttons) button.disabled = false;
    }
  };
}
