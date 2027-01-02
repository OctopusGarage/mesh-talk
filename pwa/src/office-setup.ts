import { readCodeImage, scanCode } from "./scanner.js";
import { addressScope } from "./routes.js";
import type { Office } from "./office-request.js";

export type SavedOffice = Office & { alternate?: string; label?: string };

// This is public address data, never a pairing token, grant or navigation target.
export function officeInvitation(text: string) {
  const fields = text.split("\n");
  const [version, url, key] = fields;
  if (fields.length !== 3 || version !== "mesh-talk-office-v1" ||
      !/^[a-f0-9]{64}$/.test(key) || !url || url.length > 2048) return;
  try {
    const origin = new URL(url);
    if (origin.protocol === "https:" && url === origin.origin) return { url, key };
  } catch { /* Untrusted input. */ }
}

export function connectionSetup(t: Translate, options: {
  scan: HTMLDialogElement;
  review: (office: Office) => void;
  test: (office: Office, current: () => boolean) => Promise<void>;
  failure: (error: unknown) => string;
}) {
  const byId = (id: string) => document.getElementById(id)!;
  const select = byId("away-address") as HTMLSelectElement;
  const test = byId("away-check") as HTMLButtonElement;
  const result = byId("away-result");
  const status = byId("office-save-status");
  const picker = byId("office-image") as HTMLInputElement;
  let probe: AbortController | undefined, decode: AbortController | undefined;
  let routes: Office[] = [];
  function cancelImport() {
    decode?.abort();
    decode = undefined;
    byId("manage-saved").hidden = true;
  }
  byId("office-form").oninput = () => {
    cancelImport();
    status.textContent = "";
  };
  function reset() {
    probe?.abort();
    probe = undefined;
    cancelImport();
    test.disabled = false;
    result.textContent = "";
  }
  select.onchange = reset;
  test.onclick = async () => {
    const office = routes[select.selectedIndex];
    if (!office || test.disabled) return;
    const visit = probe = new AbortController();
    const current = () => !visit.signal.aborted && !document.hidden &&
      !byId("connections").hidden && !byId("privacy-gate").hasAttribute("open") &&
      byId("details").hasAttribute("open");
    test.disabled = true;
    result.textContent = t("Checking this address…", "正在检测这个地址…");
    try {
      await options.test({ ...office, lifetimeSignal: visit.signal }, current);
      if (current()) result.textContent = t(
        "Identity and account read verified on this network. Send a message and check for Delivered to confirm receipt.",
        "当前网络下，该地址的身份和账号读取权限已验证。发送消息并查看「已送达」可确认对方收到。");
    } catch (error) {
      if (current()) result.textContent = options.failure(error);
    } finally {
      if (probe === visit) {
        test.disabled = false;
        probe = undefined;
      }
    }
  };
  async function read(file?: File) {
    cancelImport();
    const run = decode = new AbortController();
    const current = () => !run.signal.aborted && !document.hidden &&
      byId("manual-office").hasAttribute("open") && !byId("connections").hidden &&
      !byId("privacy-gate").hasAttribute("open");
    status.textContent = "";
    try {
      const text = file ? await readCodeImage(file, run.signal) : await scanCode(options.scan, t);
      if (!current() || (!file && !text)) return;
      const entry = officeInvitation(text ?? "");
      if (!entry) throw Error();
      options.review(entry);
      status.textContent = t("Compare the address and key with the operator before saving. No request sent.",
        "请先与管理员核对地址和公钥，再验证保存。尚未发送请求。");
    } catch {
      if (current()) status.textContent = t("Use an office QR from your operator, or enter the details below.",
        "请使用管理员提供的邮局二维码，或手动填写下方信息。");
    }
  }
  byId("scan-office").onclick = () => void read();
  byId("choose-office-image").onclick = () => picker.click();
  picker.onchange = () => {
    const file = picker.files?.[0];
    picker.value = "";
    if (file) void read(file);
  };
  function show(list: SavedOffice[], authorized: SavedOffice[], shared?: Office) {
    const shortcut = byId("prefill-shared");
    shortcut.hidden = !shared || [...list, ...authorized].some(o => o.key === shared.key);
    shortcut.onclick = () => {
      if (!shared || shortcut.hidden) return;
      cancelImport();
      options.review(shared);
      status.textContent = t("Verify the office before requesting account access.", "先验证邮局身份，再确认账号权限。");
    };
    const previous = routes[select.selectedIndex];
    const candidates = new Map<string, Office>();
    for (const office of [...list, ...authorized]) {
      for (const url of [office.url, office.alternate]) {
        if (!url || ["local", "lan"].includes(addressScope(url))) continue;
        candidates.set(office.key + url, {key:office.key, url});
      }
    }
    const id = (o: Office) => o.key + o.url;
    const next = [...candidates.values()];
    if (next.length !== routes.length || next.some((o, i) => id(o) !== id(routes[i]))) {
      routes = next;
      select.replaceChildren(...routes.map(o => new Option(new URL(o.url).host, id(o))));
      if (previous && candidates.has(id(previous))) select.value = id(previous);
      else reset();
    }
    byId("away-test").hidden = !routes.length;
    byId("away-summary").textContent = !routes.length
      ? t("On Wi-Fi, use your paired computer or a LAN office. To chat away from home, add an authorized public office.",
          "同一局域网内可用已配对电脑或内网邮局。离开 Wi-Fi 后，需接入已授权的公网邮局。")
      : routes.some(o => authorized.some(a => a.key === o.key && a.presence))
        ? t("An office has account access. Turn off Wi-Fi and check its address on mobile data.",
            "已有邮局获得账号授权。关闭 Wi-Fi，用移动数据检测所选地址。")
        : t("Address saved. Choose Manage to verify account access and enable automatic routing.",
            "已保存地址。请点「管理」验证账号权限并加入自动选路。");
  }
  return { show, reset, cancelImport };
}
