// Browser fetch hides DNS, TLS and cross-origin policy failures behind a
// network error. Only a readable HTTP response establishes reachability.
export class ConnectionProblem extends Error {
  constructor(origin, status = 0) {
    super(status ? "Gateway responded over HTTPS" : "Cannot verify HTTPS");
    this.origin = origin;
    this.status = status;
  }
}

export async function contact(url, options) {
  try {
    return await fetch(url, options);
  } catch {
    throw new ConnectionProblem(url.origin);
  }
}

// A login page or a proxy error can return 200 without speaking Mesh Talk.
export async function identityReply(response) {
  if (!response.ok)
    throw new ConnectionProblem(new URL(response.url).origin, response.status);
  const reply = await response.json().catch(() => null);
  if (
    typeof reply?.signature !== "string" ||
    !/^[0-9a-f]{128}$/i.test(reply.signature)
  )
    throw new ConnectionProblem(new URL(response.url).origin, response.status);
  return reply;
}

function platform() {
  const { userAgent, maxTouchPoints } = navigator;
  if (
    /iPhone|iPad|iPod/.test(userAgent) ||
    (/Macintosh/.test(userAgent) && maxTouchPoints > 1)
  )
    return "ios";
  if (/Android/.test(userAgent)) return "android";
  return "other";
}

export const element = (tag, text) => {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
};
export function platformSelect(t) {
  const select = document.createElement("select");
  select.setAttribute("aria-label", t("Operating system", "操作系统"));
  for (const [value, label] of [
    ["ios", "iPhone / iPad"],
    ["android", "Android"],
    ["other", t("Other devices", "其他设备")],
  ])
    select.add(new Option(label, value));
  select.value = platform();
  return select;
}
export function connectionGuide(container, problem, t, hasRoot = false) {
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
        problem.status === 429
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
  const link = element("a", problem.origin);
  link.href = problem.origin + "/";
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
  select.onchange = () => {
    steps.textContent = {
      ios: t(
        "For an administrator-provided private CA, verify its fingerprint first. After installing the profile, go to Settings → General → About → Certificate Trust Settings.",
        "私有 CA 请先向管理员核对根证书指纹。安装描述文件后，到「设置 → 通用 → 关于本机 → 证书信任设置」检查信任状态。",
      ),
      android: t(
        "For a private CA, search Settings for “Trusted credentials”. Check the administrator-verified CA and retry in this browser. Menus vary by device.",
        "如果使用私有 CA，在系统设置中搜索「受信任的凭据」，核对管理员确认过的根证书，再用当前浏览器重试。不同机型菜单可能不同。",
      ),
      other: t(
        "For a private CA, ask your administrator to verify the certificate in your system or browser trust store.",
        "如果使用私有 CA，请让管理员检查系统或浏览器的受信任证书列表。",
      ),
    }[select.value];
  };
  select.onchange();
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
export function certificateHint(container, hint, t) {
  container.replaceChildren();
  container.hidden = !hint;
  if (!hint) return;
  if (hint === "none") {
    container.append(
      element(
        "p",
        t(
          "The computer could not read the certificate. You can still try connecting.",
          "电脑未能读取网关证书，仍可尝试连接。",
        ),
      ),
    );
    return;
  }
  const [, status, start, end, hash] = hint.split(".");
  const now = Date.now();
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
    element("code", hash.toUpperCase().match(/.{4}/g).join(" ")),
  );
  container.append(details);
}
