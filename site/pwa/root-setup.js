import { hex } from "./wire.js";
import { platformSelect, element } from "./connection.js";

// The fragment and its checksum are untrusted. Require the user to compare
// against the independent desktop display before creating a local download.
export async function readRoot(value, gateway) {
  if (!value) return;
  const host = new URL(gateway).hostname;
  const invalid = () => {
    throw Error("Invalid desktop invitation");
  };
  if (!/^[a-z0-9-]{1,63}\.local$/.test(host)) invalid();
  const [hash, encoded] = value.split(".");
  let der;
  try {
    der = Uint8Array.from(
      atob(encoded.replaceAll("-", "+").replaceAll("_", "/")),
      (c) => c.charCodeAt(0),
    );
  } catch {
    invalid();
  }
  // Bound the file to one DER sequence of the native issuer's profile.
  if (
    der.length < 300 ||
    der.length > 768 ||
    der[0] !== 0x30 ||
    der[1] !== 0x82 ||
    4 + 256 * der[2] + der[3] !== der.length ||
    !new TextDecoder()
      .decode(der)
      .includes("Mesh Talk Phone CA (" + host + ")") ||
    hex(new Uint8Array(await crypto.subtle.digest("SHA-256", der))) !== hash
  )
    invalid();
  return { der, hash };
}

export function rootSetup(container, root, t, check) {
  container.hidden = !root;
  container.replaceChildren();
  if (!root) return;
  const details = document.createElement("details");
  const input = document.createElement("input");
  input.maxLength = 8;
  input.autocomplete = "off";
  input.autocapitalize = "characters";
  input.spellcheck = false;
  input.placeholder = "XXXXXXXX";
  const label = element(
    "label",
    t(
      "Enter the first 8 characters of the root fingerprint on your computer",
      "输入电脑上根证书指纹的前 8 位",
    ),
  );
  label.append(input);
  const result = element("p", "");
  result.setAttribute("role", "status");
  const next = document.createElement("div");
  next.hidden = true;
  const link = element("a", t("Download root certificate", "下载根证书"));
  link.download = "Mesh-Talk-Phone-CA.cer";
  const select = platformSelect(t);
  const steps = element("p", "");
  select.onchange = () => {
    steps.textContent = {
      ios: t(
        "Open the file in Downloads if needed. In Settings, tap Profile Downloaded → Install. Then go to General → About → Certificate Trust Settings and enable trust for this Mesh Talk CA.",
        "如未提示安装，在「文件 → 下载项」打开证书。到「设置 → 已下载描述文件」安装，再到「通用 → 关于本机 → 证书信任设置」为这张 Mesh Talk 根证书启用完全信任。",
      ),
      android: t(
        "In Settings, search for Install a certificate → CA certificate. Choose the downloaded file and confirm. Menus vary by device.",
        "在设置中搜索「安装证书」，选择「CA 证书」，打开下载的文件并确认。不同机型菜单可能不同。",
      ),
      other: t(
        "Use your system’s certificate settings to install the verified CA for HTTPS.",
        "请在系统证书设置中安装已核对的 CA，用于 HTTPS。",
      ),
    }[select.value];
  };
  select.onchange();
  next.append(
    element("code", root.hash.toUpperCase().match(/.{8}/g).join(" ")),
    element(
      "p",
      t(
        "Compare the entire fingerprint before installing. Stop if any character differs.",
        "安装前核对完整指纹，任何一位不符都请停止。",
      ),
    ),
    link,
    select,
    steps,
    element(
      "p",
      t(
        "Return here and retry. If the two-minute code expired, scan a new one without reinstalling. Remove the CA when testing ends.",
        "完成后返回此页重试。两分钟配对码已过期时，重新扫码即可，无需重复安装。测试结束后请移除该证书。",
      ),
    ),
  );
  const retry = element(
    "button",
    t("Check connection after setup", "安装后检查连接"),
  );
  retry.className = "primary";
  retry.type = "button";
  const status = element("p", "");
  status.setAttribute("role", "status");
  retry.onclick = async () => {
    retry.disabled = true;
    status.textContent = t("Checking computer identity…", "正在验证电脑身份…");
    try {
      status.textContent = await check();
    } finally {
      retry.disabled = false;
    }
  };
  next.append(retry, status);
  const release = () => {
    if (link.hasAttribute("href")) URL.revokeObjectURL(link.href);
    link.removeAttribute("href");
  };
  input.oninput = () => {
    const match = input.value.toLowerCase() === root.hash.slice(0, 8);
    next.hidden = !match;
    result.textContent =
      input.value.length === 8 && !match
        ? t(
            "Fingerprint mismatch. Check your own computer.",
            "指纹不匹配，请核对你自己的电脑。",
          )
        : "";
    release();
    if (match)
      link.href = URL.createObjectURL(
        new Blob([root.der], { type: "application/x-x509-ca-cert" }),
      );
  };
  details.append(
    element(
      "summary",
      t("First time? Set up the LAN certificate", "首次连接？设置局域网证书"),
    ),
    element(
      "p",
      t(
        "Only continue for a code on your own computer. Trusting a root can affect other sites on this device.",
        "仅限扫描自己电脑上的二维码。信任根证书可能影响本机对其他网站的信任。",
      ),
    ),
    label,
    result,
    next,
  );
  container.append(details);
  return release;
}
