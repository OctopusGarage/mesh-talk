import { hex } from "./wire.js";
import { platformSelect, element } from "./connection.js";

// The fragment and its checksum are untrusted. Show the digest for visual
// comparison with the desktop. Only the OS can grant trust.
export async function readRoot(value: string | undefined, gateway: string) {
  if (!value) return;
  const host = new URL(gateway).hostname;
  function invalid(): never {
    throw Error("Invalid desktop invitation");
  }
  if (!/^[a-z0-9-]{1,63}\.local$/.test(host)) invalid();
  const [hash, encoded] = value.split(".");
  let der: Uint8Array<ArrayBuffer>;
  try {
    der = Uint8Array.from(
      atob(encoded.replaceAll("-", "+").replaceAll("_", "/")),
      (c) => c.charCodeAt(0),
    );
  } catch {
    invalid();
  }
  const names = new TextDecoder().decode(der);
  // Bound the file to one DER sequence of the native issuer's profile.
  if (
    der.length < 300 ||
    der.length > 768 ||
    der[0] !== 0x30 ||
    der[1] !== 0x82 ||
    4 + 256 * der[2] + der[3] !== der.length ||
    !(
      names.includes("Mesh Talk Phone CA (" + host + ")") ||
      (names.includes("Mesh Talk Phone CA (managed LAN)") &&
        der.some(
          (tag, i) =>
            tag === 0x82 &&
            der[i + 1] === host.length &&
            Array.from(host).every(
              (ch, j) => der[i + 2 + j] === ch.charCodeAt(0),
            ),
        ))
    ) ||
    hex(new Uint8Array(await crypto.subtle.digest("SHA-256", der))) !== hash
  )
    invalid();
  return { der, hash };
}

export function rootSetup(
  container: HTMLElement,
  root: Awaited<ReturnType<typeof readRoot>>,
  t: Translate,
  check: (button: HTMLButtonElement) => Promise<string>,
  officeHost?: string,
  group?: string[],
) {
  container.hidden = !root;
  container.replaceChildren();
  if (!root) return;
  const details = document.createElement("details");
  const next = document.createElement("div");
  const link = element("a", t("Download root certificate", "下载根证书"));
  link.download = officeHost
    ? "Mesh-Talk-" + officeHost + ".cer"
    : "Mesh-Talk-Phone-CA.cer";
  const select = platformSelect(t);
  const steps = document.createElement("ol");
  const update = () => {
    const instructions: Record<string, string[]> = {
      ios: [
        t(
          "Allow the download. If needed, open the file in Files → Downloads.",
          "允许下载。若没有提示，在「文件 → 下载项」打开证书。",
        ),
        t(
          "Go to Settings → Profile Downloaded → Install.",
          "打开「设置 → 已下载描述文件」，点「安装」。",
        ),
        t(
          "In Settings → General → About → Certificate Trust Settings, enable trust for this Mesh Talk CA.",
          "在「设置 → 通用 → 关于本机 → 证书信任设置」中，仅为这张 Mesh Talk 根证书开启完全信任。",
        ),
      ],
      android: [
        t(
          "In Settings, search for Install a certificate and choose CA certificate. Menus vary by device.",
          "在设置中搜索「安装证书」，选择「CA 证书」。不同机型菜单可能不同。",
        ),
        officeHost
          ? t(
              "Select " + link.download + " in Downloads and confirm.",
              "在下载目录选 " + link.download + " 并确认安装。",
            )
          : t(
              "Choose Mesh-Talk-Phone-CA.cer in Downloads and confirm.",
              "在下载目录选 Mesh-Talk-Phone-CA.cer，确认安装。",
            ),
      ],
      macos: [
        t(
          "Check your login keychain first. If the matching root is missing, open the .cer file and add it there.",
          "先查看「登录」钥匙串。找不到指纹相同的根证书时，再双击 .cer 文件添加。",
        ),
        t(
          "In Keychain Access, find Mesh Talk Phone CA. Double-click the matching certificate and expand Trust.",
          "在「钥匙串访问」中搜索 Mesh Talk Phone CA，双击指纹一致的证书，展开「信任」。",
        ),
        t(
          "Always Trust for Secure Sockets Layer (SSL) on a root can affect other sites. Only enable it if you trust this issuer for HTTPS. Close and authenticate.",
          "为根证书的「安全套接字层（SSL）」开启「始终信任」会影响其他站点。仅在信任该签发者用于 HTTPS 时开启，关闭窗口并验证身份。",
        ),
      ],
      windows: [
        t(
          "Open the .cer file. Select Install Certificate, then Current User.",
          "双击 .cer 文件，点「安装证书」，选择「当前用户」。",
        ),
        t(
          "Select Place all certificates in the following store. Browse to Trusted Root Certification Authorities.",
          "选择「将所有的证书都放入下列存储」，点「浏览」，选「受信任的根证书颁发机构」。",
        ),
        t(
          "Finish the import only if you verified the root fingerprint. Allow local network access for this site if prompted.",
          "请确认根证书指纹一致后再完成导入。若浏览器询问，请允许本站访问本地网络。",
        ),
      ],
      other: [
        t(
          "Install the verified CA for HTTPS in your system certificate settings.",
          "请在系统证书设置中安装已核对的 CA，用于 HTTPS。",
        ),
      ],
    };
    steps.replaceChildren(
      ...(instructions[select.value] ?? instructions.other).map((text) =>
        element("li", text),
      ),
    );
  };
  select.onchange = update;
  update();
  next.append(
    element("code", root.hash.toUpperCase().match(/.{8}/g)!.join(" ")),
    element(
      "p",
      group
        ? t(
            "Compare the fingerprint with the computer or LAN administrator before installing.",
            "安装前请与电脑上显示的指纹或局域网管理员提供的指纹核对。",
          )
        : officeHost
          ? t(
              "Check this fingerprint with the office operator before installing.",
              "安装前请与邮局管理员核对指纹，无需输入。",
            )
          : t(
              "Compare this fingerprint with your computer. Download only if they match.",
              "与电脑上的根证书指纹对照，一致再下载，无需输入。",
            ),
    ),
    link,
    select,
    steps,
    element(
      "p",
      group
        ? t(
            "Return here to verify the listed nodes. Remove this CA when you no longer use them.",
            "安装后返回此处验证列出的节点。不再使用这些节点时移除此根证书。",
          )
        : officeHost
          ? t(
              "Return here and tap Connect after setup. Remove this CA when you stop using the office.",
              "安装后返回此页点「安装后连接」。停用此邮局时移除这张根证书。",
            )
          : t(
              "Production and preview share this computer’s certificate. If the code expires, get a new code. Keep the certificate until you stop using this computer.",
              "正式版和开发版可共用这张证书。配对码过期只需换新码，无需重装证书。停用这台电脑后请移除此证书。",
            ),
    ),
  );
  const retry = element(
    "button",
    group
      ? t("Verify connections", "验证连接")
      : t("Connect after setup", "安装后连接"),
  );
  retry.className = "primary";
  retry.type = "button";
  const status = element("p", "");
  status.setAttribute("role", "status");
  retry.onclick = async () => {
    retry.disabled = true;
    status.textContent = group
      ? t("Verifying identities…", "正在核对节点身份…")
      : officeHost
        ? t("Checking the post office…", "正在验证邮局…")
        : t("Checking computer identity…", "正在验证电脑身份…");
    try {
      status.textContent = await check(retry);
    } finally {
      retry.disabled = false;
    }
  };
  next.append(retry, status);
  const release = () => {
    if (link.hasAttribute("href")) URL.revokeObjectURL(link.href);
    link.removeAttribute("href");
  };
  link.href = URL.createObjectURL(
    new Blob([root.der], { type: "application/x-x509-ca-cert" }),
  );
  details.append(
    element(
      "summary",
      group
        ? group.join(" · ")
        : officeHost
          ? t("Set up HTTPS · ", "设置证书 · ") + officeHost
          : t(
              "First time? Set up the LAN certificate",
              "首次连接？设置局域网证书",
            ),
    ),
    element(
      "p",
      group
        ? t(
            "Join the correct Wi-Fi network and allow LAN access. A trusted root can affect other sites.",
            "连接对应的 Wi-Fi 并允许局域网访问。信任根证书也会影响其他网站。",
          )
        : officeHost
          ? t(
              "Use the office Wi-Fi and allow local network access. Only trust a verified office. A trusted root can affect other sites.",
              "请连接邮局所在局域网并允许本地网络访问。仅信任已核实的邮局，根证书也可能影响其他网站。",
            )
          : t(
              "Use the same Wi-Fi and allow local network access. Only install from your own computer. A trusted root can affect other sites.",
              "先连同一 Wi-Fi，允许本地网络访问。仅安装自己电脑的证书，信任根证书可能影响其他网站。",
            ),
    ),
    next,
  );
  container.append(details);
  return release;
}
