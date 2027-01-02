/* Public Stable download adapter. The release workflow owns package names and
   publication; the API supplies the exact immutable asset URLs and sizes. */
(() => {
  const put = (element, source, values = {}) => {
    if (window.MeshTalkLocale)
      window.MeshTalkLocale.text(element, source, values);
    else
      element.textContent = source.replace(
        /\{(\w+)\}/g,
        (_, key) => values[key] ?? `{${key}}`,
      );
  };
  const putAttribute = (element, name, source, values = {}) => {
    if (window.MeshTalkLocale)
      window.MeshTalkLocale.attr(element, name, source, values);
    else if (source === null) element.removeAttribute(name);
    else
      element.setAttribute(
        name,
        source.replace(/\{(\w+)\}/g, (_, key) => values[key] ?? `{${key}}`),
      );
  };

  const releases = "https://github.com/OctopusGarage/mesh-talk/releases";
  const endpoint =
    "https://api.github.com/repos/OctopusGarage/mesh-talk/releases/latest";
  const platforms = {
    macos: {
      name: "macOS",
      title: "Open Mesh-Talk on your Mac",
      targets: { arm64: "Apple silicon", x86_64: "Intel" },
    },
    windows: {
      name: "Windows",
      title: "Install Mesh-Talk on Windows",
      targets: { x86_64: "x64", arm64: "ARM64" },
    },
    linux: {
      name: "Linux",
      title: "Install Mesh-Talk on Linux",
      targets: { x86_64: "x64", aarch64: "ARM64" },
    },
  };
  if (document.querySelector("#office-platform")) {
    // Share the Stable tag, upload status and exact asset URL checks.
    window.officeRelease = fetchRelease().catch(() => null);
    return;
  }
  const actions = document.querySelectorAll(".package-action a");
  const status = document.querySelector("#release-status");
  const retry = document.querySelector("#release-retry");
  const notes = document.querySelector("#release-notes");
  const phoneSetup = new URLSearchParams(location.search).get("phone") === "1";
  const setup = document.querySelector("#phone-setup");
  const phoneNext = document.querySelector("#phone-next");
  if (phoneSetup) {
    setup.hidden = false;
    setup.closest("#download").classList.add("checking-phone");
  }
  const dialog = document.querySelector(".install-dialog");
  const picker = dialog.querySelector(".install-package-picker");
  const canShowDialog = typeof dialog.showModal === "function";
  let packages = new Map(),
    releaseTag = null,
    opener = null,
    loading = false;
  let architecture = null;

  function detectPlatform() {
    const ua = navigator.userAgent;
    if (
      navigator.userAgentData?.mobile ||
      /Android|iPhone|iPad|iPod/i.test(ua) ||
      (/Macintosh/i.test(ua) && navigator.maxTouchPoints > 1)
    )
      return null;
    const platform = navigator.userAgentData?.platform ?? ua;
    if (/Windows/i.test(platform)) return "windows";
    if (/macOS|Macintosh|MacIntel/i.test(platform)) return "macos";
    if (/Linux/i.test(platform)) return "linux";
    return null;
  }
  const detected = detectPlatform();
  let selectedPlatform = detected;
  let choices = {};
  try {
    const stored = JSON.parse(
      sessionStorage.getItem("mesh-talk-download-choices") ?? "{}",
    );
    if (stored && typeof stored === "object" && !Array.isArray(stored)) {
      for (const os of Object.keys(platforms)) {
        if (Object.hasOwn(platforms[os].targets, stored[os]))
          choices[os] = stored[os];
      }
    }
  } catch {
    /* Preferences are optional when session storage is blocked. */
  }
  function remember(key, asset) {
    selectedPlatform = asset.os;
    choices[asset.os] = key.slice(asset.os.length + 1);
    try {
      sessionStorage.setItem(
        "mesh-talk-download-choices",
        JSON.stringify(choices),
      );
    } catch {
      /* Download remains usable. */
    }
    refreshPrimary();
  }
  if (detected)
    document.dispatchEvent(
      new CustomEvent("mesh-platform-detected", { detail: detected }),
    );

  function selectedKey() {
    const arch = choices[selectedPlatform] ??
      (selectedPlatform === detected ? architecture : null);
    return arch ? `${selectedPlatform}_${arch}` : null;
  }

  function refreshPrimary() {
    const key = selectedKey();
    for (const link of document.querySelectorAll(".package-link"))
      markArchitecture(link, key);
    for (const primary of actions) renderAction(primary);
  }

  function renderAction(primary) {
    const summary = primary.parentElement.querySelector(".package-summary");
    summary.hidden = true;
    primary.removeAttribute("data-requested");
    primary.removeAttribute("data-package");
    primary.removeAttribute("data-installer");
    primary.href = "#download";
    put(
      primary,
      phoneSetup && !releaseTag
        ? "Connecting a phone?"
        : selectedPlatform
          ? "Download for {platform}"
          : "Choose a desktop download",
      { platform: platforms[selectedPlatform]?.name },
    );
    const key = selectedKey();
    const asset = packages.get(key);
    if (asset && !(asset.os === "linux" && asset.individual.length)) {
      const installer = asset.individual.find((item) => item.format === "EXE");
      summary.hidden = false;
      put(summary, "Stable {version} · {label} · {format} · {size} MB", {
        version: releaseTag.slice(1),
        label: asset.label,
        format: installer?.format ?? "ZIP",
        size: ((installer?.size ?? asset.size) / 1_000_000).toFixed(1),
      });
      primary.href = installer?.browser_download_url ?? asset.url;
      if (installer) primary.dataset.installer = key;
      else primary.dataset.package = key;
      putAttribute(primary, "aria-label", "Download for {platform}", {
        platform: platforms[selectedPlatform].name,
      });
    } else putAttribute(primary, "aria-label", null);
  }
  refreshPrimary();
  document.addEventListener("mesh-platform-selected", (event) => {
    if (!Object.hasOwn(platforms, event.detail)) return;
    selectedPlatform = event.detail;
    refreshPrimary();
  });

  // MacIntel in Safari identifies both Apple silicon and Intel Macs. Do not infer
  // a CPU from it. Use explicit client hints when supplied, otherwise offer both.
  async function detectArchitecture() {
    if (!detected) return;
    let timer;
    try {
      const hints = navigator.userAgentData?.getHighEntropyValues?.([
        "architecture",
        "bitness",
      ]);
      if (!hints) return;
      const values = await Promise.race([
        hints,
        new Promise((resolve) => {
          timer = setTimeout(() => resolve(null), 1200);
        }),
      ]);
      if (values?.bitness === "64") {
        if (values.architecture === "arm")
          architecture = detected === "linux" ? "aarch64" : "arm64";
        if (values.architecture === "x86") architecture = "x86_64";
      }
    } catch {
      /* Missing/denied hints leave an explicit architecture choice. */
    } finally {
      clearTimeout(timer);
      refreshPrimary();
    }
  }
  detectArchitecture();

  // Mirror stableParts in scripts/release/version.mjs. Public hotfix tags
  // retain the positive revision in both the release path and the asset name.
  function isStableTag(tag) {
    if (typeof tag !== "string" || !tag.startsWith("v")) return false;
    const fields = tag.slice(1).split(".");
    return (
      (fields.length === 3 || fields.length === 4) &&
      fields.every((field, i) =>
        (i === 3 ? /^[1-9]\d*$/ : /^(0|[1-9]\d*)$/).test(field) &&
        Number.isSafeInteger(Number(field)),
      )
    );
  }

  function parseRelease(data) {
    if (
      !data ||
      data.draft !== false ||
      data.prerelease !== false ||
      !isStableTag(data.tag_name) ||
      !Array.isArray(data.assets)
    )
      throw Error("Invalid Stable release");
    const tag = data.tag_name;
    const result = new Map();
    const offices = new Map();
    function publishedAsset(name) {
      const matches = data.assets.filter((asset) => asset?.name === name);
      if (matches.length !== 1) return null;
      const asset = matches[0];
      const url = `${releases}/download/${tag}/${name}`;
      return asset.state === "uploaded" &&
        asset.browser_download_url === url &&
        Number.isSafeInteger(asset.size) &&
        asset.size > 0 &&
        asset.size <= 1024 ** 3
        ? asset
        : null;
    }
    for (const [os, platform] of Object.entries(platforms)) {
      for (const [arch, label] of Object.entries(platform.targets)) {
        const key = `${os}_${arch}`;
        const office = publishedAsset(`mesh-talk-post-office_${tag}_${key}.zip`);
        if (office) offices.set(key, office.browser_download_url);
        const name = `mesh-talk_${tag}_${key}.zip`;
        const asset = publishedAsset(name);
        if (!asset) continue;
        const executable = `mesh-talk-update_${tag}_${key}.nsis.exe`;
        const standalone =
          os === "windows" && publishedAsset(`${executable}.sig`)
            ? publishedAsset(executable)
            : null;
        const individual = [];
        if (standalone) individual.push({ ...standalone, format: "EXE" });
        if (os === "linux") {
          for (const format of ["deb", "rpm", "AppImage"]) {
            const installer = publishedAsset(
              `mesh-talk-installer_${tag}_${key}.${format}`,
            );
            const update = `mesh-talk-update_${tag}_${key}.AppImage`;
            const image =
              format === "AppImage" && publishedAsset(`${update}.sig`)
                ? publishedAsset(update)
                : null;
            if (installer || image)
              individual.push({ ...(installer ?? image), format });
          }
        }
        result.set(key, {
          url: asset.browser_download_url,
          label,
          size: asset.size,
          os,
          individual,
        });
      }
    }
    if (!result.size) throw Error("No desktop packages");
    return { tag, packages: result, offices };
  }

  function markArchitecture(link, key) {
    const match = (link.dataset.package ?? link.dataset.installer) === key;
    link.toggleAttribute("data-match", match);
    put(link.querySelector("small"), match ? "Selected architecture" : "");
  }

  function packageLink(key, asset, standalone = null) {
    const link = document.createElement("a");
    link.className = "package-link";
    link.href = standalone?.browser_download_url ?? asset.url;
    if (standalone) link.dataset.installer = key;
    else link.dataset.package = key;
    const label = document.createElement("strong");
    put(label, "Download for {label}", { label: asset.label });
    const detail = document.createElement("span");
    put(detail, standalone ? "{format} · {size} MB" : "ZIP · {size} MB", {
      format: standalone?.format,
      size: ((standalone?.size ?? asset.size) / 1_000_000).toFixed(1),
    });
    link.append(label, detail, document.createElement("small"));
    markArchitecture(link, selectedKey());
    return link;
  }

  async function fetchRelease() {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 8000);
    try {
      const response = await fetch(endpoint, {
        signal: controller.signal,
        headers: { Accept: "application/vnd.github+json" },
        credentials: "omit",
        referrerPolicy: "no-referrer",
      });
      if (!response.ok) throw Error("Release lookup failed");
      return parseRelease(await response.json());
    } finally {
      clearTimeout(timeout);
    }
  }

  async function loadRelease() {
    if (loading) return;
    loading = true;
    retry.hidden = true;
    put(status, "Loading the latest Stable packages…");
    if (phoneSetup) {
      status.hidden = true;
      put(setup.querySelector("p"), "Loading the latest Stable packages…");
    }
    try {
      const selected = await fetchRelease();
      status.hidden = false;
      // Historical feature boundary, independent of the current build version.
      // The fourth (maintenance) component cannot enable browser enrollment.
      const [major, minor, patch] = selected.tag.slice(1).split(".").map(Number);
      const supportsPhone = major > 0 || minor > 4 || (minor === 4 && patch >= 10);
      if (phoneSetup && !supportsPhone) {
        put(setup.querySelector("p"), "This release doesn’t support phone pairing. Wait for a compatible Stable release before installing.");
        put(status, "Stable {version}", { version: selected.tag.slice(1) });
        return;
      }
      if (phoneSetup) {
        setup.closest("#download").classList.remove("checking-phone");
        put(setup.querySelector("p"), "Install the desktop app, then open More → Link a device → Mobile & web. Keep your phone nearby.");
      }
      phoneNext.hidden = !supportsPhone;
      releaseTag = selected.tag;
      packages = selected.packages;
      document.querySelectorAll("[data-packages]").forEach((container) => {
        const os = container.dataset.packages;
        const choices = Object.entries(platforms[os].targets).flatMap(
          ([arch, label]) => {
            const key = `${os}_${arch}`;
            const asset = packages.get(key);
            if (asset)
              return [
                ...asset.individual.map((installer) =>
                  packageLink(key, asset, installer),
                ),
                packageLink(key, asset),
              ];
            const missing = document.createElement("p");
            missing.className = "package-unavailable";
            put(missing, "{label} is unavailable in this release.", { label });
            return [missing];
          },
        );
        container.replaceChildren(...choices);
      });
      notes.href = `${releases}/tag/${releaseTag}`;
      put(notes, "Release notes & verification");
      put(
        status,
        "Stable {version} · Choose your computer’s architecture. Downloads are hosted on GitHub.",
        { version: releaseTag.slice(1) },
      );
      document.querySelectorAll("[data-verification-link]").forEach((link) => {
        link.href = notes.href;
      });
      refreshPrimary();
    } catch {
      if (phoneSetup)
        put(setup.querySelector("p"), "We couldn’t confirm phone pairing support. Try again before downloading.");
      put(
        status,
        "We couldn’t load direct downloads. Try again or browse the Stable release on GitHub.",
      );
      retry.hidden = false;
    } finally {
      loading = false;
    }
  }
  retry.addEventListener("click", loadRelease);
  loadRelease();

  function showGuide(
    os,
    source,
    requested = false,
    choose = false,
    asset = null,
    installer = null,
  ) {
    if (!canShowDialog) return;
    document.querySelectorAll("[data-install-guide]").forEach((guide) => {
      guide.hidden = guide.dataset.installGuide !== os;
    });
    for (const step of dialog.querySelectorAll("[data-archive-only]"))
      step.hidden = !!installer;
    for (const step of dialog.querySelectorAll("[data-format]"))
      step.hidden = !step.dataset.format.split(" ").includes(installer?.format);
    put(dialog.querySelector("#install-title"), platforms[os].title);
    put(
      dialog.querySelector("#install-download-status"),
      requested
        ? "Download requested. Check your browser’s downloads, then follow these steps."
        : choose
          ? "Choose your package, then follow these steps."
          : "Follow these steps after downloading the package.",
    );
    put(dialog.querySelector(".copy-feedback"), "");
    picker.hidden = !choose;
    put(
      picker.querySelector("p"),
      architecture
        ? "The matching package is unavailable. Choose a different architecture only if it matches your computer."
        : "Your browser cannot reliably identify your chip. Choose the matching package:",
    );
    if (choose)
      picker
        .querySelector(".package-options")
        .replaceChildren(
          ...[...packages]
            .filter(([, asset]) => asset.os === os)
            .map(([key, asset]) => packageLink(key, asset)),
        );
    const info = dialog.querySelector("[data-download-info]");
    info.hidden = !asset;
    if (installer)
      put(info, "Stable {version} · {label} · {format} · {size} MB", {
        version: releaseTag.slice(1),
        label: asset.label,
        format: installer.format,
        size: (installer.size / 1_000_000).toFixed(1),
      });
    else if (asset)
      put(info, "Stable {version} · {platform} · {label} · {size} MB ZIP", {
        version: releaseTag.slice(1),
        platform: platforms[os].name,
        label: asset.label,
        size: (asset.size / 1_000_000).toFixed(1),
      });
    const again = dialog.querySelector("[data-download-again]");
    again.hidden = !asset;
    if (asset) {
      again.href = installer?.browser_download_url ?? asset.url;
      delete again.dataset.package;
      delete again.dataset.installer;
      again.dataset[installer ? "installer" : "package"] =
        `${asset.os}_${choices[asset.os]}`;
    }
    if (!dialog.open) {
      opener = source;
      dialog.showModal();
    } else if (requested) {
      // Selecting a chip hides the chooser: move focus to a stable action.
      again.focus({ preventScroll: true });
    }
  }

  if (detected && canShowDialog) {
    const guide = document.querySelector("[data-platform-guide]");
    put(guide, platforms[detected].title);
    guide.hidden = false;
    guide.onclick = () => showGuide(detected, guide);
  }
  document.querySelectorAll("[data-install]").forEach((button) => {
    button.hidden = !canShowDialog;
    button.addEventListener("click", () =>
      showGuide(button.dataset.install, button),
    );
  });
  document.addEventListener("click", (event) => {
    const link = event.target.closest("a[data-package], a[data-installer]");
    if (
      !link ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    const key = link.dataset.package ?? link.dataset.installer;
    const asset = packages.get(key);
    if (asset) {
      const installer = asset.individual.find((item) => item.browser_download_url === link.href);
      if (!installer && asset.url !== link.href) return;
      remember(key, asset);
      showGuide(asset.os, link, true, false, asset, installer);
      if (installer && link.matches(".package-action a")) {
        put(link.parentElement.querySelector(".package-summary"), "Download requested");
        link.setAttribute("data-requested", "");
      }
    }
    // Preserve the native attachment request for archives and individual packages. The
    // page never buffers the archive or claims download/verification completed.
  });
  for (const primary of actions) {
    primary.addEventListener("click", handleDownload);
    primary.addEventListener("blur", () => {
      if (primary.hasAttribute("data-requested")) renderAction(primary);
    });
  }

  function handleDownload(event) {
    const primary = event.currentTarget;
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (primary.getAttribute("href") !== "#download") return;
    if (!selectedPlatform || !canShowDialog) return;
    if (
      [...packages.values()].some(
        (asset) => asset.os === selectedPlatform && asset.individual.length,
      )
    )
      return; // The normal anchor leads to the individual format choices.
    if (![...packages.values()].some((asset) => asset.os === selectedPlatform))
      return;
    event.preventDefault();
    showGuide(selectedPlatform, primary, false, true);
  }
  dialog.addEventListener("close", () => {
    if (opener?.hasAttribute("data-requested")) renderAction(opener);
    opener?.focus({ preventScroll: true });
  });
  dialog.addEventListener("click", (event) => {
    if (event.target !== dialog) return;
    const rect = dialog.getBoundingClientRect();
    if (
      event.clientX < rect.left ||
      event.clientX > rect.right ||
      event.clientY < rect.top ||
      event.clientY > rect.bottom
    )
      dialog.close();
  });
})();
