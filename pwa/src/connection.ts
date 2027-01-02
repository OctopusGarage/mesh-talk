export { ConnectionProblem, contact, identityReply } from "./http.js";

export function pairingPlatform() {
  const { userAgent, maxTouchPoints } = navigator;
  if (/Android/.test(userAgent)) return "android";
  if (
    /iPhone|iPad|iPod/.test(userAgent) ||
    ((/Macintosh/.test(userAgent) || navigator.platform === "MacIntel") && maxTouchPoints > 1)
  )
    return "ios";
  if (/Windows/.test(userAgent)) return "windows";
  if (/Macintosh/.test(userAgent)) return "macos";
  return "other";
}

export const element = <K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text: string,
) => {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
};
export function platformSelect(t: Translate) {
  const select = document.createElement("select");
  select.setAttribute("aria-label", t("Operating system", "操作系统"));
  for (const [value, label] of [
    ["ios", "iPhone / iPad"],
    ["android", "Android"],
    ["macos", "macOS"],
    ["windows", "Windows"],
    ["other", t("Other devices", "其他设备")],
  ])
    select.add(new Option(label, value));
  select.value = pairingPlatform();
  return select;
}

export function desktopBrowser() {
  const os = pairingPlatform();
  return os === "macos" || os === "windows" || os === "other";
}

// Fetch hides DNS, TLS, local-network permission and CORS failures. Keep
// the user's actual browser result separate from the desktop's QR hint.
export function desktopConnectionGuide(
  container: HTMLElement,
  origin: string,
  t: Translate,
  hasRoot: boolean,
) {
  const gateway = new URL(origin);
  if (gateway.origin !== origin || gateway.protocol !== "https:" ||
      !/^[a-z0-9-]{1,63}\.local$/.test(gateway.hostname)) return false;
  const mac = pairingPlatform() === "macos";
  const chromium = /(?:Chrome|Edg)\//.test(navigator.userAgent);
  const link = element("a", gateway.origin);
  link.href = gateway.origin + "/";
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  const choice = (title: string, ...content: HTMLElement[]) => {
    const row = document.createElement("details");
    row.append(element("summary", title), ...content);
    return row;
  };
  const cert = choice(
    t("I see a certificate warning", "提示证书不受信任"),
    element("p", t(
      "Stop at the warning. Check the computer name and certificate dates. Never continue past a warning.",
      "请停在警告页，核对电脑名称和证书有效期。不要跳过警告。",
    )),
  );
  if (mac && chromium) {
    cert.append(element("p", t(
      "Chrome and Edge skip Mac trust rules limited to one hostname. Reinstalling the same root won’t help. You can use Safari with a fresh QR code.",
      "Chrome 和 Edge 会忽略 Mac 针对单个主机的信任规则。重复安装同一根证书无效。可用 Safari 打开本站，用新码配对。",
    )));
    cert.append(choice(
      t("Using Chrome or Edge on the same Mac?", "想在运行 Mesh Talk 的这台 Mac 上继续用当前浏览器？"),
      element("p", t(
        "Only on your own Mac, check that the name above matches the desktop app. In Keychain Access, select login → File → Import Items. Press ⇧⌘G and enter the local path below.",
        "仅限自己的 Mac。确认上方主机名与桌面端一致。在「钥匙串访问」中选「登录」→「文件」→「导入项目」，按 ⇧⌘G，输入以下本机文件路径。",
      )),
      element("code", "~/.mesh-talk/phone-tls/" + gateway.hostname + "/server.der"),
      element("p", t(
        "Use only this Mac’s server.der. Check the hostname before importing. Open that server certificate → Trust → Secure Sockets Layer (SSL) → Always Trust. Close and authenticate. Check again when the certificate changes.",
        "只选本机的 server.der，核对主机名后导入。双击这张服务器证书，展开「信任」，仅把「安全套接字层（SSL）」设为「始终信任」。关闭并验证身份。换证后需要重新核对。",
      )),
    ));
  }
  if (hasRoot) cert.append(element("p", t(
    "For a new root, open LAN certificate setup below. Compare its full fingerprint with your desktop app first.",
    "首次安装根证书时，展开下方「设置局域网证书」，先与桌面端核对完整根证书指纹。",
  )));
  const permission = choice(
    t("It opens, even with a 404", "能打开，或显示 404"),
    element("p", chromium
      ? t(
          "Return to this tab. Open the site controls beside the address → Site settings → Local network access → Allow. Then check the connection again.",
          "回到本页，点地址栏旁的站点图标 → 网站设置 → 本地网络访问 → 允许，再检测连接。",
        )
      : t(
          "Return to this tab and allow local network access for Mesh Talk in your browser and system settings.",
          "回到本页，在浏览器和系统设置中允许 Mesh Talk 访问本地网络。",
        )),
    element("p", t(
      "If access is already allowed, check that Link a phone on the computer shows the site below.",
      "如果已允许，请在电脑「连接手机」中确认选择的是这个站点。",
    )),
    element("code", location.origin),
  );
  container.replaceChildren(
    element("strong", t("Open this address in a new tab", "用新标签页打开这个地址")),
    link, cert, permission,
    choice(
      t("The address won’t load", "找不到地址或连接超时"),
      element("p", t(
        "Keep Mesh Talk signed in on the computer. Use the same local network. Check the computer name and port against the QR screen.",
        "让电脑端 Mesh Talk 保持登录，确认两端在同一局域网。对照配对页核对电脑名称和端口。",
      )),
    ),
  );
  container.hidden = false;
  if (chromium && navigator.permissions) {
    // One snapshot per failed action. Do not prompt or subscribe to changes.
    void navigator.permissions.query({ name: "local-network-access" as PermissionName })
      .then(({ state }) => {
        if (state !== "denied" || permission.parentNode !== container || container.hidden) return;
        permission.querySelector("summary")!.textContent = t(
          "Local network access is blocked", "浏览器已阻止本地网络访问",
        );
        permission.open = true;
        container.prepend(permission);
      }).catch(() => {});
  }
  return true;
}

export function connectionGuide(
  container: HTMLElement,
  problem: { origin: string; status: number },
  t: Translate,
  hasRoot = false,
) {
  container.replaceChildren();
  container.hidden = false;
  if (problem.status) {
    container.append(
      element(
        "strong",
        t("HTTPS responded", "已收到 HTTPS 响应") + " · " + problem.status,
      ),
      element(
        "p",
        problem.status === 403
          ? t(
              "The gateway refused access. Check the allowed app site and the local network. No certificate change is needed.",
              "网关拒绝访问。请核对允许的应用站点和局域网，无需更改证书。",
            )
          : problem.status === 429
          ? t(
              "Too many requests. Wait a moment and try again.",
              "请求太频繁，请稍后重试。",
            )
          : t(
              "Check that this address serves the Mesh Talk gateway. No certificate setup is needed for this response.",
              "请确认这个地址提供的是 Mesh Talk 网关服务。此响应无需调整证书设置。",
            ),
      ),
    );
    return;
  }
  // Only expose a canonical HTTPS origin, never an arbitrary error string.
  let gateway: URL;
  try {
    gateway = new URL(problem.origin);
    if (gateway.protocol !== "https:" || gateway.origin !== problem.origin)
      throw new Error("Invalid gateway origin");
  } catch {
    container.append(element("strong", t("Check the connection", "检查连接")));
    return;
  }
  const link = element("a", gateway.origin);
  link.href = "https://" + gateway.host + "/";
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  container.append(
    element("strong", t("Check the connection", "检查连接")),
    element(
      "p",
      t(
        "For a LAN node, join the same Wi-Fi and allow local network access. Open the address below in your browser.",
        "内网节点需连接同一局域网并允许本地网络访问。请打开下方地址。",
      ),
    ),
    link,
    element(
      "p",
      t(
        "If it opens without a warning, even with a 404, check the node’s allowed PWA origin. If it cannot load, check the address and that the node is running.",
        "打不开时，检查节点地址和网络。若无警告且能打开（包括 404），检查网关是否允许此 PWA 站点。",
      ),
    ),
  );
  if (hasRoot) return;
  const details = document.createElement("details");
  const select = platformSelect(t);
  const steps = element("p", "");
  const update = () => {
    steps.textContent = {
      ios: t(
        "For an administrator-provided private CA, verify its fingerprint first. After installing the profile, go to Settings → General → About → Certificate Trust Settings.",
        "私有 CA 请先向管理员核对根证书指纹。安装描述文件后，到「设置 → 通用 → 关于本机 → 证书信任设置」检查信任状态。",
      ),
      android: t(
        "For a private CA, search Settings for “Trusted credentials”. Check the administrator-verified CA and retry in this browser. Menus vary by device.",
        "如果使用私有 CA，在系统设置中搜索「受信任的凭据」，核对管理员确认过的根证书，再用当前浏览器重试。不同机型菜单可能不同。",
      ),
      macos: t(
        "For a verified private CA, check the SSL trust setting in Keychain Access. Adding a certificate alone may leave it untrusted.",
        "对已核对的私有根证书，请在「钥匙串访问」中检查 SSL 信任设置。仅添加证书可能仍未受信任。",
      ),
      windows: t(
        "Check the verified private CA in Trusted Root Certification Authorities for the current user.",
        "请在当前用户的「受信任的根证书颁发机构」中检查已核对的私有根证书。",
      ),
      other: t(
        "For a private CA, ask your administrator to verify the certificate in your system or browser trust store.",
        "如果使用私有 CA，请让管理员检查系统或浏览器的受信任证书列表。",
      ),
    }[select.value as ReturnType<typeof pairingPlatform>];
  };
  select.onchange = update;
  update();
  details.append(
    element(
      "summary",
      t("Browser shows a certificate warning?", "浏览器提示证书异常？"),
    ),
    element(
      "p",
      t(
        "Do not bypass a warning or trust a root from a QR code. Have the node owner fix missing HTTPS, expiry or a name mismatch.",
        "不要跳过警告或信任未知根证书。证书缺失、过期或域名不符需由节点管理员修复。",
      ),
    ),
    select,
    steps,
  );
  container.append(details);
}

// A QR can be forged. These details never authorize a request or change trust.
export function certificateHint(
  container: HTMLElement,
  hint: string | undefined,
  t: Translate,
) {
  container.replaceChildren();
  container.hidden = !hint;
  if (!hint) return;
  if (hint === "none") {
    container.append(
      element(
        "p",
        t(
          "This code has no server certificate details. Your browser will verify the connection.",
          "此码未包含服务器证书详情，连接时由当前浏览器验证。",
        ),
      ),
    );
    return;
  }
  const [, status, start, end, hash] = hint.split(".");
  const now = new Date();
  const from = new Date(Number(start) * 1000);
  const until = new Date(Number(end) * 1000);
  const warning =
    now > until
      ? t(
          "The certificate in this code has expired. Check your clock and ask the gateway owner to renew it.",
          "二维码中的证书已过期。请检查系统时间，并联系网关管理员更新证书。",
        )
      : now < from
        ? t(
            "This certificate is not valid yet. Check your clock and the gateway configuration.",
            "此证书尚未生效，请检查系统时间和网关配置。",
          )
        : status === "u"
          ? t(
              "The computer could not verify HTTPS. Check the gateway address and certificate.",
              "电脑未能验证 HTTPS，请核对网关地址和证书。",
            )
          : "";
  if (warning) container.append(element("p", warning));
  const details = document.createElement("details");
  details.append(
    element("summary", t("Gateway certificate", "网关证书")),
    element(
      "p",
      status === "v"
        ? t(
            "The computer verified HTTPS. This browser checks independently.",
            "电脑已验证 HTTPS。此浏览器会独立验证。",
          )
        : t("HTTPS was not verified on the computer.", "电脑未能验证 HTTPS。"),
    ),
    element("p", from.toLocaleString() + " – " + until.toLocaleString()),
    element(
      "p",
      t(
        "Server fingerprint from QR (SHA-256). This is not a root CA fingerprint.",
        "二维码中的服务器证书指纹（SHA-256），不能用于核对根证书。",
      ),
    ),
    element("code", hash.toUpperCase().match(/.{4}/g)?.join(" ") ?? ""),
  );
  container.append(details);
}
