"use strict";
(() => {
  const $ = id => document.getElementById(id);
  const repo = "https://github.com/OctopusGarage/mesh-talk";
  const releases = repo + "/releases/latest";
  const captions = [...document.querySelectorAll("[data-zh]")].map(el => [el, el.textContent]);
  let zh = navigator.language.startsWith("zh");
  try {
    const language = localStorage.getItem("mesh-talk.language");
    if (language === "zh" || language === "en") zh = language === "zh";
  } catch {}
  const t = (en, cn) => zh ? cn : en;
  let stable;
  function platform() {
    const target = $("office-platform").value;
    const worker = target === "worker", docker = target === "docker";
    const macos = target === "macos_arm64" || target === "macos_x86_64";
    const windows = target === "windows_arm64" || target === "windows_x86_64";
    $("native").hidden = worker;
    $("cloud").hidden = !worker;
    const doc = worker ? "network/post-office-federation.md#provision-an-office"
      : docker ? "post-office-release.md#linux-container-image"
      : macos ? "operations/post-office-macos-service.md"
      : windows ? "operations/post-office-windows-service.md"
      : "post-office-release.md";
    const asset = stable?.offices.get(target);
    const ref = stable && !worker ? stable.tag : "main";
    const link = $("package");
    const compose = $("compose");
    compose.hidden = !docker || !stable;
    compose.removeAttribute("href");
    if (!compose.hidden) {
      const yaml = `services:
  post-office:
    image: ghcr.io/octopusgarage/mesh-talk-post-office:${stable.tag}
    restart: unless-stopped
    network_mode: host
    volumes:
      - type: bind
        source: /srv/mesh-talk-post-office
        target: /var/lib/mesh-talk
        bind:
          create_host_path: false
    command:
      - --keystore
      - /var/lib/mesh-talk/identity.keystore
      - --password-file
      - /var/lib/mesh-talk/password
      - --name
      - post-office
      - --port
      - "47479"
      - --discovery-port
      - "47478"
      - --lan-announce-port
      - "47474"
`;
      compose.href = "data:application/yaml;charset=utf-8," + encodeURIComponent(yaml);
    }
    const instructions = repo + "/blob/" + ref + "/docs/" + doc;
    $("instructions").href = instructions;
    link.href = worker ? repo + "/tree/main/services/public-post-office"
      : docker ? instructions : asset || releases;
    link.textContent = worker ? t("Worker source", "Worker 源码")
      : docker ? t("Docker instructions", "Docker 安装步骤")
      : asset ? t("Download ZIP · ", "下载 ZIP · ") + stable.tag
      : t("Browse Stable releases", "查看正式版发布包");
    $("install-note").textContent = worker
      ? t("An independent public office. Build and deploy the Worker separately. Skip the native profile below.",
        "独立公网邮局。需要单独构建并部署 Worker，无需原生邮局配置。")
      : docker ? t("Use Linux host networking on AMD64 or ARM64. Follow the storage and password steps first. Then run docker compose up -d beside the downloaded file. ",
        "适用于 AMD64 或 ARM64 Linux 主机网络。先按照安装步骤准备持久化目录和密码，再在下载文件旁执行 docker compose up -d。") +
        (stable ? "ghcr.io/octopusgarage/mesh-talk-post-office:" + stable.tag : "")
      : macos ? t("Verify SHA256SUMS. Use the matching macOS script to prepare and activate a boot service.",
        "先核对 SHA256SUMS，再用对应版本的 macOS 脚本准备并启用开机服务。")
      : windows ? t("Verify SHA256SUMS and run the included PowerShell installer as administrator.",
        "核对 SHA256SUMS 后，以管理员身份运行随包提供的 PowerShell 安装脚本。")
      : t("Verify SHA256SUMS. Run mesh-talk-node with --post-office, a persistent keystore and a private password file.",
        "核对 SHA256SUMS。使用 --post-office、持久化密钥库和私有密码文件启动 mesh-talk-node。");
  }
  function language() {
    document.documentElement.lang = zh ? "zh-Hans" : "en";
    $("language").textContent = t("中文", "English");
    for (const [el, en] of captions) el.textContent = t(en, el.dataset.zh);
    platform();
  }
  $("language").onclick = () => { zh = !zh; language(); };
  $("office-platform").onchange = platform;
  language();
  window.officeRelease.then(value => { stable = value; platform(); });

  const origin = input => {
    const url = new URL(input);
    if (!/^https:\/\/[^/?#@\\\s]+\/?$/i.test(input) || url.protocol !== "https:" || url.href !== url.origin + "/" || url.origin.length > 2048)
      throw Error();
    return url.origin;
  };
  if (location.protocol === "https:") $("origin").value = location.origin;
  $("profile").oninput = () => {
    $("files").replaceChildren();
    $("proxy").hidden = !$("remote").checked;
  };
  $("profile").onsubmit = event => {
    event.preventDefault();
    const files = $("files");
    files.replaceChildren();
    const host = $("host").value.trim().toLowerCase(), account = $("account").value;
    if (!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.local$/.test(host)) {
      files.textContent = t("Enter one local hostname such as mac-mini.local.", "请填写本地主机名，例如 mac-mini.local。");
      return;
    }
    let site;
    try { site = origin($("origin").value); } catch {
      files.textContent = t("Enter the trusted HTTPS origin without a path.", "请填写受信任的 HTTPS 来源，不含路径。");
      return;
    }
    function download(name, data) {
      const a = document.createElement("a");
      a.href = "data:application/json;charset=utf-8," + encodeURIComponent(JSON.stringify(data, null, 2));
      a.download = a.textContent = name;
      files.append(a);
    }
    download("config.json", { host, port: 8878, origin: site, require_approval: true });
    download("grants.json", [{ role: "account", account }]);
    if ($("remote").checked) download("proxy.json", { port: 18879, accounts: [account] });
  };
  const figure = document.querySelector("figure");
  $("code").oninput = () => {
    figure.hidden = true;
    $("qr").removeAttribute("src");
    $("save-qr").hidden = true;
    $("save-qr").removeAttribute("href");
    $("code-error").textContent = "";
  };
  $("code").onsubmit = event => {
    event.preventDefault();
    $("code").oninput();
    try {
      const url = origin($("address").value);
      if ($("key").value === $("account").value) throw Error();
      const code = window.qrcode(0, "M");
      code.addData(["mesh-talk-office-v1", url, $("key").value].join("\n"));
      code.make();
      // The phone accepts PNG or JPEG. Preserve sharp modules and the quiet border.
      const canvas = document.createElement("canvas");
      const size = code.getModuleCount();
      canvas.width = canvas.height = (size + 8) * 6;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "white";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.fillStyle = "black";
      for (let y = 0; y < size; y++)
        for (let x = 0; x < size; x++)
          if (code.isDark(y, x)) ctx.fillRect((x + 4) * 6, (y + 4) * 6, 6, 6);
      $("qr").src = $("save-qr").href = canvas.toDataURL("image/png");
      $("save-qr").hidden = false;
      figure.querySelector("figcaption").textContent = url;
      figure.hidden = false;
    } catch {
      $("code-error").textContent = t("Check the HTTPS origin and use the office public key.", "请检查 HTTPS 地址并使用邮局公钥。");
    }
  };
})();
