/* Progressive enhancement: links, screenshots, FAQs and platform content work
   without JavaScript. No analytics or runtime dependencies. Release downloads are owned by downloads.js. */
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

  const header = document.querySelector(".nav");
  // Website appearance is local to this page. Keep the existing dark default.
  const appearance = header.querySelector(".appearance");
  const systemLight = matchMedia("(prefers-color-scheme: light)");
  const modes = ["Dark", "Light", "System"];
  let mode = 0;
  const denseSource = (source) => source.replace(/\.webp$/, "@2x.webp");
  const candidates = (source) =>
    `${source} 1280w, ${denseSource(source)} 2560w`;
  const captures = [...document.querySelectorAll('a[data-zoom] img[src*="/app-"]')]
    .map(image => ({ image, source: image.getAttribute("src") }));
  function paint() {
    const light = mode === 1 || (mode === 2 && systemLight.matches);
    document.documentElement.classList.toggle("daylight", light);
    for (const { image, source } of captures) {
      const src = light ? source.replace(".webp", "-light.webp") : source;
      if (image.getAttribute("src") === src) continue;
      image.srcset = candidates(src);
      image.src = src;
      image.closest("a").href = denseSource(src);
    }
    appearance.textContent = ["☾", "☀", "◐"][mode];
    const values = { mode: modes[mode], next: modes[(mode + 1) % modes.length] };
    for (const name of ["aria-label", "title"])
      putAttribute(appearance, name, "Appearance: {mode}. Switch to {next}", values);
  }
  appearance.hidden = false;
  appearance.onclick = () => {
    mode = (mode + 1) % modes.length;
    paint();
  };
  systemLight.addEventListener("change", paint);
  paint();

  {
    // No storage, network, account data or background tick. At most one note
    // and one expiry deadline survive until replacement, reset or page exit.
    const sandbox = document.querySelector("#try-chat");
    sandbox.hidden = false;
    const form = sandbox.querySelector("form");
    const draft = form.querySelector("input");
    const sent = form.querySelector(".sent");
    const output = sandbox.querySelector("output");
    const [open, reset] = sandbox.querySelectorAll(".recipient button");
    let note = "", delivery, expiry;
    function clearNote(status) {
      clearTimeout(expiry);
      note = "";
      sent.hidden = true;
      sent.querySelector("bdi").textContent = "";
      output.classList.remove("reading");
      open.hidden = true;
      output.querySelector("bdi").textContent = "";
      output.querySelector("span").hidden = false;
      put(output.querySelector("span"), status);
    }
    function reveal() {
      output.querySelector("span").hidden = true;
      output.querySelector("bdi").textContent = note;
      if (delivery !== "protected") note = "";
    }
    form.onsubmit = (event) => {
      event.preventDefault();
      if (!draft.value.trim()) return;
      clearNote("New message");
      note = draft.value.trim();
      draft.value = "";
      delivery = form.elements.delivery.value;
      sent.hidden = false;
      sent.querySelector("span").hidden = delivery === "normal";
      if (delivery === "normal") {
        sent.querySelector("bdi").textContent = note;
        reveal();
      } else {
        const protectedNote = delivery === "protected";
        put(sent.querySelector("span"), protectedNote ? "Protected" : "View once");
        put(open, protectedNote ? "Simulate verification" : "Open message");
        open.hidden = false;
      }
    };
    open.onclick = () => {
      reveal();
      open.hidden = true;
      if (delivery === "protected") {
        expiry = setTimeout(() => {
          output.querySelector("bdi").textContent = "";
          output.querySelector("span").hidden = false;
          open.hidden = false;
        }, 30000);
        return;
      }
      output.classList.add("reading");
      expiry = setTimeout(() => clearNote("Message expired"), 5000);
    };
    function resetChat() {
      clearNote("Waiting for a message");
      form.reset();
    }
    reset.onclick = resetChat;
    window.addEventListener("pagehide", resetChat);

    const lab = document.querySelector(".pack-lab");
    const sample = lab.querySelector(".pack-sample");
    lab.hidden = false;
    lab.onclick = (event) => {
      const button = event.target.closest("button");
      if (!button) return;
      const { face, stamp } = button.dataset;
      if (stamp || face) {
        for (const option of button.parentElement.querySelectorAll("button"))
          option.setAttribute("aria-pressed", String(option === button));
      }
      if (button.matches(".reset-pack")) {
        lab.querySelector("[data-face=fox]").click();
        lab.querySelector("[data-stamp=sun]").click();
        document.querySelector("#theme-messi").click();
      }
      if (face) sample.querySelector("strong use").setAttribute("href", "#" + face);
      if (stamp) {
        const art = sample.querySelector(".stamp");
        art.querySelector("use").setAttribute("href", "#" + stamp);
        art.dispatchEvent(new Event("mesh-sticker-send"));
      }
    };
  }
  const language = header.querySelector(".language-control");
  function shortLanguage() {
    const code = document.documentElement.lang;
    language.dataset.short = { "zh-Hans": "简", "zh-Hant": "繁", yue: "粵" }[code] ?? code.slice(0, 2).toUpperCase();
  }
  shortLanguage();
  document.addEventListener("mesh-language-change", shortLanguage);
  const menu = header.querySelector(".menu-toggle");
  menu.hidden = false;
  header.dataset.enhanced = "";
  const resources = header.querySelector(".resources");
  const closeMenu = () => {
    resources.open = false;
    menu.setAttribute("aria-expanded", "false");
  };
  header.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && resources.open) {
      resources.open = false;
      resources.querySelector("summary").focus();
      event.stopImmediatePropagation();
    }
  });
  document.addEventListener("click", (event) => {
    if (!resources.contains(event.target)) resources.open = false;
  });
  resources.addEventListener("focusout", (event) => {
    if (event.relatedTarget && !resources.contains(event.relatedTarget)) resources.open = false;
  });
  menu.addEventListener("click", () => {
    menu.setAttribute(
      "aria-expanded",
      String(menu.getAttribute("aria-expanded") !== "true"),
    );
  });
  header.querySelectorAll("nav a, .quick-download").forEach((link) =>
    link.addEventListener("click", () => {
      closeMenu();
      if (!mobile.matches || !link.hash || link.origin !== location.origin)
        return;
      const destination = document.getElementById(link.hash.slice(1));
      if (destination) {
        destination.tabIndex = -1;
        destination.focus({ preventScroll: true });
      }
    }),
  );
  header.addEventListener("keydown", (event) => {
    if (
      event.key === "Escape" &&
      menu.getAttribute("aria-expanded") === "true"
    ) {
      closeMenu();
      if (mobile.matches) menu.focus();
    }
  });
  document.addEventListener("click", (event) => {
    if (!header.contains(event.target)) closeMenu();
  });
  const mobile = matchMedia("(max-width: 1100px)");
  mobile.addEventListener("change", () => {
    closeMenu();
    if (
      mobile.matches &&
      header.querySelector("nav").contains(document.activeElement)
    )
      menu.focus();
  });

  const bitmaps = new Map();
  function loadBitmap(source, responsive = null) {
    const url = new URL(source, location.href).href;
    const key = responsive
      ? `${url}|${responsive.sizes}|${innerWidth}|${devicePixelRatio}`
      : url;
    if (!bitmaps.has(key)) {
      const image = new Image();
      if (responsive) {
        image.sizes = responsive.sizes;
        image.srcset = responsive.srcset;
      }
      image.src = url;
      const decoded = image.decode().catch((error) => {
        bitmaps.delete(key);
        throw error;
      });
      bitmaps.set(key, decoded);
    }
    return bitmaps.get(key);
  }

  // Arrow, Home and End keys move focus and selection together in each tablist.
  function tabs(list, activate) {
    const items = [...list.querySelectorAll('[role="tab"]')];
    const select = (item) => {
      const commit = () =>
        items.forEach((tab) => {
          tab.setAttribute("aria-selected", String(tab === item));
          tab.tabIndex = tab === item ? 0 : -1;
        });
      const activation = activate(item);
      if (activation?.then)
        activation
          .then((accepted) => {
            if (accepted !== false) commit();
          })
          .catch(() => {});
      else commit();
    };
    list.hidden = false;
    items.forEach((item) => item.addEventListener("click", () => select(item)));
    list.addEventListener("keydown", (event) => {
      const current = items.indexOf(document.activeElement);
      if (current < 0) return;
      let next;
      if (event.key === "ArrowRight") next = (current + 1) % items.length;
      if (event.key === "ArrowLeft")
        next = (current - 1 + items.length) % items.length;
      if (event.key === "Home") next = 0;
      if (event.key === "End") next = items.length - 1;
      if (next === undefined) return;
      event.preventDefault();
      select(items[next]);
      items[next].focus();
    });
    select(items[0]);
    return select;
  }

  // Keep all four sections readable without JS and preserve incoming anchors.
  const routes = document.querySelector(".routes");
  const paths = [...routes.querySelectorAll("button")];
  const panels = paths.map((button) => document.getElementById(button.getAttribute("aria-controls")));
  const routeCaptions = {
    recovery: "An optional relay can hold encrypted copies for offline recipients. Storage is not delivery.",
    how: "Signed discovery finds devices on the same LAN, even without internet. Peers connect directly and sync encrypted events.",
    networks: "Illustrative topology. Post offices are optional; cross-site communication requires reachable routes and explicit trust.",
    devices: "Link certified devices to one account. Choose which history, file cards and attachment contents synchronize over reachable device-to-device paths.",
  };
  const chooseRoute = tabs(routes, (item) => {
    const figure = document.querySelector(".network-proof");
    const route = item.getAttribute("aria-controls");
    if (figure.dataset.path !== route) {
      const previous = panels.findIndex((panel) => panel.id === figure.dataset.path);
      figure.dataset.direction = previous > paths.indexOf(item) ? "back" : "forward";
      figure.dataset.path = route;
      put(figure.querySelector("figcaption"), routeCaptions[route]);
      for (const scene of figure.querySelectorAll("[data-scene]")) {
        scene.setAttribute("display", scene.dataset.scene === route ? "inline" : "none");
      }
      figure.querySelector("svg").setAttribute("aria-labelledby",
        route === "networks" ? "network-title network-description" : item.id);
      figure.dispatchEvent(new Event("mesh-route-change"));
    }
    panels.forEach((panel, i) => {
      panel.hidden = paths[i] !== item;
      panel.setAttribute("role", "tabpanel");
      panel.setAttribute("aria-labelledby", paths[i].id);
      panel.tabIndex = 0;
    });
  });
  function followRoute() {
    const i = panels.findIndex((panel) => location.hash === "#" + panel.id);
    if (i < 0) return;
    chooseRoute(paths[i]);
    routes.scrollIntoView({ block: "start", behavior: "instant" });
  }
  followRoute();
  window.addEventListener("hashchange", followRoute);
  function saveRoute() {
    const selected = paths.find((button) => button.getAttribute("aria-selected") === "true");
    history.replaceState(history.state, "", "#" + selected.getAttribute("aria-controls"));
    const bounds = routes.getBoundingClientRect();
    if (bounds.top < header.getBoundingClientRect().bottom || bounds.bottom + 240 > innerHeight)
      routes.scrollIntoView({ block: "start" });
  }
  routes.addEventListener("click", saveRoute);
  routes.addEventListener("keydown", (event) => {
    if (event.defaultPrevented) saveRoute();
  });

  // One file, two authorized recipients. Only an online holder can serve a copy.
  const demo = document.querySelector(".delivery");
  const peers = [...demo.querySelectorAll(".peers button")];
  const [send, reset] = demo.querySelectorAll(".delivery-actions button");
  const online = () => peers.map((peer) => peer.getAttribute("aria-pressed") === "true");
  const copies = new Set();
  const tally = demo.querySelector(".receipt-count b");
  const origins = peers.map((peer) => {
    const origin = document.createElement("span");
    origin.className = "copy-origin";
    peer.append(origin);
    return origin;
  });
  function renderDelivery() {
    const connected = online();
    const source = connected.findIndex((on, i) => on && copies.has(i));
    const available = source >= 0;
    const targets = [];
    if (available) {
      connected.forEach((on, i) => {
        if (!on || copies.has(i)) return;
        targets.push(peers[i]);
        // Keep the immediate source visible after the flight, even if they disconnect.
        put(origins[i], "From {source}", {
          source: ["Alice", "Post office", "Bob", "Carol"][source],
        });
        copies.add(i);
      });
    }
    peers.forEach((peer, i) => {
      peer.toggleAttribute("data-copy", copies.has(i));
      origins[i].hidden = !copies.has(i) || i === 0;
      put(peer.querySelector("span"), connected[i] ? "Online" : "Offline");
      put(peer.querySelector("small"), copies.has(i) ? (i > 1 ? "Received" : "Encrypted copy") : "—");
    });
    send.disabled = !connected[0] || copies.size > 0;
    const count = Number(copies.has(2)) + Number(copies.has(3));
    tally.textContent = count + " / 2";
    demo.toggleAttribute("data-unreachable", copies.size > 0 && !available && count < 2);
    let hint = "Send a file, then toggle each device to bring it online or offline.";
    if (!connected[0] && !copies.size) hint = "Reconnect Alice to send a file.";
    if (copies.size) {
      if (count === 2) hint = "Both recipients received the file.";
      else if (!available) hint = "No copy is reachable. Reconnect a source.";
      else if (!count && connected[0] && connected[1])
        hint = "Take Alice offline, then reconnect Bob and Carol.";
      else hint = "Received by {count} of 2. Reconnect the remaining devices.";
    }
    put(demo.querySelector("output"), hint, { count });
    demo.querySelector(".peers").dispatchEvent(new CustomEvent("mesh-transfer", {
      detail: { source: peers[source], targets },
    }));
  }
  peers.forEach((peer) => {
    peer.append(document.createElement("small"));
    peer.onclick = () => {
      peer.setAttribute("aria-pressed", String(peer.getAttribute("aria-pressed") !== "true"));
      renderDelivery();
    };
  });
  send.onclick = () => {
    copies.add(0);
    renderDelivery();
  };
  reset.onclick = () => {
    copies.clear();
    peers.forEach((peer, i) => peer.setAttribute("aria-pressed", String(i < 2)));
    renderDelivery();
  };
  renderDelivery();
  demo.hidden = false;

  const assetPrefix =
    document.documentElement.dataset.landing &&
    document.documentElement.dataset.landing !== "en"
      ? "../"
      : "";
  const preview = document.querySelector(".customization-link");
  const previewImage = document.querySelector("#customization-image");
  const imagePanel = document.querySelector("#customization-panel");
  const comparison = document.querySelector(".comparison");
  const divider = comparison.querySelector("input");
  const original = document.querySelector("#preview-image");
  function compare() {
    imagePanel.style.setProperty("--split", divider.value + "%");
  }
  function enableComparison() {
    if (!original.naturalWidth) return;
    preview.style.setProperty("--original", 'url("' + original.currentSrc + '")');
    comparison.hidden = false;
    imagePanel.querySelectorAll("span").forEach((label) => label.hidden = false);
    compare();
  }
  // A deep link can skip the lazy app preview entirely (notably in Firefox).
  if ("IntersectionObserver" in window) {
    const nearThemes = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      nearThemes.disconnect();
      original.loading = "eager";
    }, { rootMargin: "300px" });
    nearThemes.observe(preview);
  } else original.loading = "eager";
  original.addEventListener("load", enableComparison);
  enableComparison();
  divider.addEventListener("input", compare);

  // Let the seam itself be dragged while keeping ordinary clicks for zoom.
  let dragging = false, dividerPointer;
  preview.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary || event.button) return;
    dragging = false;
    dividerPointer = undefined;
    if (comparison.hidden) return;
    const box = preview.getBoundingClientRect();
    if (Math.abs(event.clientX - box.left - box.width * divider.valueAsNumber / 100) > 20) return;
    event.preventDefault();
    dividerPointer = event.pointerId;
    preview.setPointerCapture(event.pointerId);
  });
  preview.addEventListener("pointermove", (event) => {
    if (event.pointerId !== dividerPointer || !preview.hasPointerCapture(event.pointerId)) return;
    const box = preview.getBoundingClientRect();
    dragging = true;
    divider.valueAsNumber = 100 * (event.clientX - box.left) / box.width;
    compare();
  });
  preview.addEventListener("click", (event) => {
    if (!dragging || !event.detail) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    dragging = false;
  });
  const themeNames = {
    messi: "Messi",
    barcelona: "Barcelona",
    argentina: "Argentina",
  };
  let themeRequest = 0;
  const previewStatus = document.querySelector(".preview-status");
  document.querySelectorAll("[data-theme]").forEach((item) => {
    const preload = () => {
      const src = `${assetPrefix}screenshots/hero-${item.dataset.theme}.webp`;
      return loadBitmap(src, {
        srcset: candidates(src),
        sizes: previewImage.sizes,
      }).catch(() => {});
    };
    item.addEventListener("pointerenter", preload);
    item.addEventListener("focus", preload);
  });
  tabs(document.querySelector(".preview-tabs"), async (item) => {
    const request = ++themeRequest;
    const name = item.dataset.theme;
    const src = `${assetPrefix}screenshots/hero-${name}.webp`;
    imagePanel.setAttribute("aria-busy", "true");
    try {
      const responsive = { srcset: candidates(src), sizes: previewImage.sizes };
      await loadBitmap(src, responsive);
      if (request !== themeRequest) return false;
      previewImage.srcset = responsive.srcset;
      previewImage.src = src;
      document.querySelector(".pack-sample").dataset.look = name;
      putAttribute(
        previewImage,
        "alt",
        "An optional {theme} theme installed in Mesh-Talk. Demo data.",
        { theme: themeNames[name] },
      );
      preview.href = denseSource(src);
      imagePanel.querySelector(".after-label").textContent = themeNames[name];
      imagePanel.setAttribute("aria-labelledby", item.id);
      put(previewStatus, "");
      document.dispatchEvent(
        new CustomEvent("mesh-preview-change", {
          detail: { element: previewImage, direction: 1 },
        }),
      );
      return true;
    } catch {
      if (request === themeRequest)
        put(previewStatus, "Preview couldn’t load. Choose it again to retry.");
      return false;
    } finally {
      if (request === themeRequest) imagePanel.removeAttribute("aria-busy");
    }
  });

  const selectPlatform = tabs(
    document.querySelector(".platform-tabs"),
    (item) => {
      document.dispatchEvent(
        new CustomEvent("mesh-platform-selected", {
          detail: item.dataset.platform,
        }),
      );
      document.querySelectorAll(".platform").forEach((panel) => {
        panel.setAttribute("role", "tabpanel");
        panel.tabIndex = 0;
        panel.hidden = panel.id !== item.getAttribute("aria-controls");
      });
    },
  );

  document.addEventListener("mesh-platform-detected", (event) => {
    const item = document.querySelector(`[data-platform="${event.detail}"]`);
    if (item) selectPlatform(item);
  });

  const sectionLinks = [
    ...document.querySelectorAll('.nav__links a[href^="#"]'),
  ];
  if ("IntersectionObserver" in window) {
    const sections = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) return;
          sectionLinks.forEach((link) => {
            if (link.hash === `#${entry.target.id}`)
              link.setAttribute("aria-current", "location");
            else link.removeAttribute("aria-current");
          });
        });
      },
      { rootMargin: "-15% 0px -55% 0px" },
    );
    sectionLinks.forEach((link) => {
      const section = document.getElementById(link.hash.slice(1));
      // Inline links inside a section must not take over its navigation state.
      if (section?.matches("section")) sections.observe(section);
    });
  }

  // Native fragment navigation can reach a closed details element. Open the
  // owning answer on entry, hash changes and browser history navigation.
  function openAnswer() {
    const answer = document.getElementById(location.hash.slice(1));
    if (!answer?.matches(".faq-list details")) return;
    answer.open = true;
    answer.scrollIntoView({ block: "start" });
  }
  openAnswer();
  addEventListener("hashchange", openAnswer);

  // One copy interaction for source commands and installation commands. Closed
  // dialogs invalidate pending clipboard work so it cannot update a new visit.
  document.querySelectorAll("[data-copy-target]").forEach((button) => {
    const code = document.getElementById(button.dataset.copyTarget);
    const feedback = document.getElementById(button.dataset.copyStatus);
    const owner = button.closest("dialog");
    let generation = 0;
    owner?.addEventListener("close", () => {
      generation++;
      delete button.dataset.copied;
      put(feedback, "");
      button.disabled = false;
    });
    button.addEventListener("click", async () => {
      const current = ++generation;
      button.disabled = true;
      delete button.dataset.copied;
      put(feedback, "");
      try {
        await navigator.clipboard.writeText(code.textContent);
        if (current !== generation) return;
        button.dataset.copied = "";
        put(feedback, owner ? "Command copied." : "Commands copied.");
      } catch {
        if (current !== generation) return;
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
        put(
          feedback,
          "Copy isn’t available. The command is selected; press Control+C or Command+C to copy.",
        );
      } finally {
        if (current === generation) button.disabled = false;
      }
    });
  });

  // Keep the posters and file links usable even without inline playback.
  const reel = document.querySelector(".reel");
  if (reel) {
    const stage = reel.querySelector(".tour-clips");
    const slides = [...stage.children];
    // With JS the stage owns fragment positioning, even for an inert neighbor.
    stage.querySelectorAll("a[id]").forEach((link) => link.removeAttribute("id"));
    const strip = reel.querySelector(".reel-strip");
    const bar = reel.querySelector(".reel-bar");
    const [previous, next] = bar.querySelectorAll("button");
    const video = document.createElement("video");
    video.playsInline = video.muted = true;
    video.disablePictureInPicture = true;
    video.setAttribute("aria-hidden", "true");
    const expiryNote = "Three days later, the chat disappears for everyone.";
    const subtitles = {
      "reel-overview": [[35.4, 39.7, expiryNote]],
      "reel-calls": [[15, 18.8, "Next, three people join a voice meeting."]],
      "reel-files": [[8.2, 12.5, "Each group member receives a separate copy."]],
      "reel-devices": [
        [0.2, 5, "Both devices use the same account. The laptop is offline."],
        [9, 15.4, "The laptop syncs the note, then downloads the file from the Mac."],
      ],
      "reel-offline": [
        [3.6, 8.1, "The post office holds a copy while both recipients are offline."],
        [9, 16.5, "The sender is offline. Each member catches up on reconnect."],
      ],
      "reel-privacy": [
        [5.6, 11.5, "Verify each time to view the message for up to 30 seconds."],
        [14.5, 19.9, "The timer starts at send time. Fast-forward to the final seconds."],
      ],
      "reel-agents": [
        [0, 4.6, "Alex selects Design Team for one hour of access."],
        [5, 8, "Enabling access requires identity verification."],
        [8.04, 14.6, "Alex asks an external AI assistant to notify the group."],
        [17.6, 22.9, "Mia receives the update from Alex’s account."],
        [23.2, 26, "Alex turns off access. The assistant cannot read chat history."],
      ],
      "reel-temporary": [
        [5.1, 9.4, "This chat expires three days after creation."],
        [11.84, 18.3, expiryNote],
      ],
    };
    // One native track owns timing and seeks. A single caption follows the
    // available space, including the phone layout and fullscreen changes.
    const narrow = matchMedia("(max-width: 720px)");
    const summary = bar.querySelector(".clip-story").parentElement;
    const note = document.createElement("div");
    note.className = "window-caption";
    note.lang = "en";
    note.translate = false;
    const explanation = document.createElement("p");
    let track;
    function renderNote() {
      const text = track.activeCues?.[0]?.text ?? "";
      explanation.textContent = text;
      note.hidden = !text;
    }
    function placeNote() {
      if (!note.isConnected) return;
      const compact = narrow.matches && !stage.classList.contains("focused-view") &&
        document.fullscreenElement !== reel;
      const parent = compact ? summary : video.parentElement;
      if (parent !== note.parentElement) parent.append(note);
    }
    narrow.addEventListener("change", placeNote);
    const cues = [];
    function clearCues() {
      for (const cue of cues) track.removeCue(cue);
      cues.length = 0;
      note.remove();
    }
    function showCues(id) {
      if (!subtitles[id] || !window.VTTCue || !video.addTextTrack) return;
      if (!track) {
        track = video.addTextTrack("subtitles", "English", "en");
        track.mode = "hidden";
        track.oncuechange = renderNote;
      }
      note.hidden = true;
      note.replaceChildren(tabs[index].querySelector("svg").cloneNode(true), explanation);
      video.after(note);
      placeNote();
      for (const [start, end, source] of subtitles[id]) {
        const cue = new VTTCue(start, end, source);
        track.addCue(cue);
        cues.push(cue);
      }
    }
    const styles = {
      overview: ["Overview", "#77ead1", "M5 4l15 8-15 8Z"],
      messages: ["Messages", "#80cdff", "M3 4h18v13H9l-6 4Z"],
      calls: ["Calls", "#c1a0ff", "M2 5h13v14H2ZM15 10l7-4v12l-7-4"],
      capture: ["Capture", "#ffb878", "M8 3H3v5m13-5h5v5M3 16v5h5m8 0h5v-5M8 8h8v8H8Z"],
      files: ["Files", "#91adff", "M2 5h8l2 3h10v12H2Z"],
      devices: ["My devices", "#aaa6ff", "M12 17H2V4h16v4M6 20h5m4-9h7v10h-7Z"],
      offline: ["Offline", "#85efac", "M12 2v13m-5-5 5 5 5-5M3 15v6h18v-6"],
      privacy: ["Privacy", "#fcd17b", "M5 10h14v11H5ZM8 10V7a4 4 0 0 1 8 0v3"],
      temporary: ["Temporary", "#ff9eaf", "M4 3h16M4 21h16M6 3c0 9 12 9 12 18M18 3c0 9-12 9-12 18"],
      agents: ["AI", "#90e4cd", "M4 7h16v13H4ZM12 3v4M8 12v2m8-2v2M1 11v4m22-4v4"],
      style: ["Style", "#eea5ff", "M12 2l3 7 7 3-7 3-3 7-3-7-7-3 7-3Z"],
    };
    const stories = {
      overview: "Meet your team on the local network.",
      messages: "Mix text, voice notes and video in one chat.",
      calls: "Call a friend or join a group voice meeting.",
      capture: "Capture a detail, mark it up and share it.",
      files: "Send files and folders to a person or a group.",
      devices: "Pick up your own files on another device.",
      offline: "Watch two members reconnect and receive a file.",
      privacy: "Unlock a protected message and watch it disappear.",
      temporary: "See what happens when a temporary chat expires.",
      agents: "Let an AI assistant post test results to an approved group.",
      style: "Change your theme, avatar and stickers.",
    };
    const tools = reel.querySelector(".reel-tools");
    const toggle = tools.querySelector(".motion-toggle");
    const expand = tools.querySelector(".expand-clip");
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    const saver = navigator.connection?.saveData;
    tools.hidden = false;
    let autoplay = !reduced.matches && !saver && "IntersectionObserver" in window;
    expand.hidden = !reel.requestFullscreen || !document.fullscreenEnabled;
    let index = 0, pending, visible = false, attempted = false;
    const tabs = slides.map((slide, i) => {
      const link = slide.querySelector("a");
      link.setAttribute("role", "button");
      link.setAttribute("aria-labelledby", link.querySelector("span").id);
      const button = document.createElement("button");
      button.setAttribute("aria-describedby", link.querySelector("span").id);
      const key = link.querySelector("span").id.slice(5);
      const [label, color, path] = styles[key];
      button.dataset.clip = key;
      button.style.setProperty("--clip", color);
      button.innerHTML = '<svg aria-hidden="true" viewBox="0 0 24 24"><path d="' + path + '"/></svg><span></span>';
      put(button.querySelector("span"), label);
      button.prepend(link.querySelector("img").cloneNode());
      button.onclick = () => select(i);
      strip.append(button);
      link.draggable = false;
      link.onclick = (event) => {
        if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        if (slide.dataset.failed && i === index) return;
        event.preventDefault();
        if (i !== index) return select(i);
        toggleMotion();
      };
      return button;
    });
    let playback = 0, resumePending = false, initialTime = 0;
    function suspend() {
      clearTimeout(pending);
      if (!video.isConnected || video.paused || video.ended) return;
      resumePending = autoplay;
      video.pause();
    }
    // The transparent hit target stays on the poster link throughout playback.
    // The footer is also an explicit way to restart after autoplay denial.
    function isMoving() {
      return video.isConnected ? !video.paused : autoplay && !attempted;
    }
    function updateMotion() {
      const moving = isMoving();
      put(toggle, moving ? "Pause" : "Play");
      for (const [i, slide] of slides.entries()) {
        if (!slide.dataset.failed)
          slide.querySelector("a").setAttribute("aria-pressed", String(i === index && moving));
      }
    }
    function toggleMotion() {
      if (slides[index].dataset.failed) return;
      if (isMoving()) {
        clearTimeout(pending);
        autoplay = resumePending = false;
        video.pause();
      } else {
        autoplay = !reduced.matches && !saver;
        play();
      }
      updateMotion();
    }
    toggle.onclick = toggleMotion;
    video.onpause = video.onplaying = updateMotion;
    function play(start) {
      resumePending = false;
      clearTimeout(pending);
      const slide = slides[index];
      if (document.hidden || slide.dataset.failed) return;
      attempted = true;
      if (!video.isConnected) {
        const link = slide.querySelector("a");
        const id = link.querySelector("span").id;
        video.poster = link.querySelector("img").src;
        video.muted = true;
        video.classList.add("awaiting-frame");
        slide.append(video);
        video.src = link.href;
        showCues(id);
        if (initialTime) start ??= initialTime;
      }
      if (start !== undefined) {
        // Before loadedmetadata this sets the initial playback position.
        video.currentTime = start;
        if (!video.paused) return;
      }
      const request = ++playback;
      video.play().then(() => {
        if (request !== playback) return;
        video.classList.remove("awaiting-frame");
        updateMotion();
      }, () => {
        if (request !== playback) return;
        // Leave the cover visible and allow a gesture to retry.
        updateMotion();
      });
    }
    function schedule() {
      clearTimeout(pending);
      const slide = slides[index];
      const automatic = autoplay && (!attempted || resumePending) && !slide.dataset.failed;
      if (!visible || !automatic || document.hidden) return;
      // A rapid swipe through the strip should request only the final clip.
      pending = setTimeout(() => play(), 240);
    }
    function stop() {
      clearTimeout(pending);
      resumePending = false;
      playback++;
      if (!video.isConnected) return;
      video.pause();
      clearCues();
      video.removeAttribute("src");
      video.load();
      video.remove();
      syncScene();
    }
    function dismiss() {
      attempted = true;
      stop();
      updateMotion();
      slides[index].querySelector("a").focus({ preventScroll: true });
    }
    video.onended = () => {
      if (video.ended && autoplay && visible && !document.hidden)
        select(index + 1);
      else updateMotion();
    };
    expand.onclick = () => {
      const change = document.fullscreenElement === reel
        ? document.exitFullscreen()
        : reel.requestFullscreen();
      change.catch(() => { expand.hidden = true; });
    };
    document.addEventListener("fullscreenchange", () => {
      placeNote();
      put(expand, document.fullscreenElement === reel ? "Exit full screen" : "Full screen");
    });
    reduced.addEventListener("change", () => {
      if (!reduced.matches) return;
      autoplay = false;
      stop();
      updateMotion();
    });
    video.onerror = () => {
      if (!video.isConnected || !video.error) return;
      slides[index].dataset.failed = "true";
      const link = slides[index].querySelector("a");
      link.removeAttribute("role");
      link.removeAttribute("aria-pressed");
      toggle.hidden = true;
      jumps.hidden = true;
      if (stage.contains(document.activeElement)) dismiss();
      else stop();
    };
    // Offsets refer to the edited recordings, not the duration of a real action.
    const scenes = {
      calls: [["Voice", 0], ["Video", 7.5], ["Group", 15]],
      files: [["Direct", 0], ["Group", 8.2]],
      devices: [["Offline", 0], ["Reconnect", 9]],
      offline: [["Offline", 0], ["Reconnect", 9]],
      privacy: [["Protected", 0], ["Expiry", 14.5]],
      agents: [["Access", 0], ["Send", 8.04], ["Revoke", 23.2]],
      temporary: [["New message", 0], ["Expiry", 11.84]],
    };
    const jumps = reel.querySelector(".scenes");
    // Keep the controls mounted during rapid seeks and clip transitions.
    const sceneButtons = Array.from({ length: Math.max(...Object.values(scenes).map(list => list.length)) }, (_, i) => {
      const button = document.createElement("button");
      button.onclick = () => {
        const key = tabs[index].dataset.clip;
        const [name, start] = scenes[key][i];
        history.replaceState(history.state, "", "#tour-" + key + "/" + sceneId(name));
        initialTime = start;
        play(start);
      };
      jumps.append(button);
      return button;
    });
    // Scene names are the English recording labels, independent of display locale.
    const sceneId = (name) => name.toLowerCase().replaceAll(" ", "-");
    const focus = reel.querySelector(".panel-focus");
    const views = [...focus.querySelectorAll("button")];
    let columns = 0;
    function focusView(view) {
      views.forEach((button, i) => button.setAttribute("aria-pressed", String(view === i)));
      stage.classList.toggle("focused-view", view > 0);
      placeNote();
      stage.style.setProperty("--view-x", view === 1 ? "0%" : view === columns ? "100%" : "50%");
    }
    views.forEach((button, i) => { button.onclick = () => focusView(i); });
    function setColumns(count) {
      if (columns === count) return;
      columns = count;
      focus.hidden = !count;
      stage.style.setProperty("--views", count);
      views.forEach((button, i) => {
        button.hidden = i > count;
        if (i) putAttribute(button, "aria-label", "Focus on window {number}", { number: i });
      });
      focusView(0);
    }
    function syncScene() {
      const key = tabs[index].dataset.clip;
      const options = scenes[key];
      if (video.isConnected && video.seeking) return;
      const time = video.isConnected ? video.currentTime : initialTime;
      const group = (key === "calls" || key === "files") && time >= options.at(-1)[1];
      setColumns(group || key === "offline" ? 3 :
        ["calls", "files", "devices", "privacy"].includes(key) ? 2 : 0);
      if (!options) return;
      const current = options.findLastIndex(([, start]) => time >= start);
      if (sceneButtons[current]?.hasAttribute("aria-current")) return;
      jumps.querySelector("[aria-current]")?.removeAttribute("aria-current");
      sceneButtons[current]?.setAttribute("aria-current", "true");
      jumps.style.setProperty("--scene", current);
    }
    video.ontimeupdate = video.onseeked = syncScene;
    function caption() {
      const slide = slides[index];
      const options = scenes[tabs[index].dataset.clip] ?? [];
      jumps.hidden = !!slide.dataset.failed;
      jumps.style.setProperty("--count", options.length || 1);
      sceneButtons.forEach((button, i) => {
        button.hidden = !options[i];
        button.removeAttribute("aria-current");
        if (options[i]) {
          const [name, start] = options[i];
          const seconds = Math.floor(start);
          button.dataset.time = Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
          put(button, name);
        }
      });
      syncScene();
      bar.querySelector("small").textContent =
        String(index + 1).padStart(2, "0") + " / " + String(slides.length).padStart(2, "0");
      put(bar.querySelector(".clip-story"), stories[tabs[index].dataset.clip]);
      bar.querySelector("strong").textContent = slide.querySelector("span").textContent;
      tabs.forEach((button, i) => {
        button.title = slides[i].querySelector("span").textContent;
      });
    }
    function select(n, updateAddress = true, start = 0) {
      const focusSlide = stage.contains(document.activeElement);
      stop();
      attempted = false;
      initialTime = start;
      focusView(0);
      index = (n + slides.length) % slides.length;
      const key = tabs[index].dataset.clip;
      reel.style.setProperty("--accent", styles[key][1]);
      if (updateAddress) history.replaceState(history.state, "", "#tour-" + key);
      slides.forEach((slide, i) => {
        let offset = i - index;
        if (offset > slides.length / 2) offset -= slides.length;
        if (offset < -slides.length / 2) offset += slides.length;
        slide.dataset.position = String(Math.max(-2, Math.min(2, offset)));
        slide.querySelector("a").tabIndex = offset ? -1 : 0;
        slide.inert = Math.abs(offset) > 1;
        tabs[i].setAttribute("aria-pressed", String(!offset));
      });
      caption();
      if (updateAddress) bar.dispatchEvent(new Event("mesh-clip-change"));
      toggle.hidden = !!slides[index].dataset.failed;
      updateMotion();
      schedule();
      centerTab();
      if (focusSlide) slides[index].querySelector("a").focus({ preventScroll: true });
    }
    function centerTab() {
      if (strip.scrollWidth > strip.clientWidth) {
        const tab = tabs[index];
        strip.scrollLeft = tab.offsetLeft - (strip.clientWidth - tab.offsetWidth) / 2;
      }
    }
    if ("ResizeObserver" in window) new ResizeObserver(centerTab).observe(strip);
    // WebKit leaves clicked buttons unfocused. Keep keyboard navigation and dismissal in the reel.
    for (const button of [previous, next, toggle, ...tabs, ...views, ...sceneButtons]) {
      button.addEventListener("click", () => button.focus({ preventScroll: true }));
    }
    previous.onclick = () => select(index - 1);
    next.onclick = () => select(index + 1);
    document.addEventListener("mesh-language-change", () => { caption(); centerTab(); });
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) suspend();
      else schedule();
    });
    if ("IntersectionObserver" in window)
      new IntersectionObserver((entries) => {
        const entry = entries.at(-1);
        visible = entry.intersectionRatio >= .45;
        if (!entry.isIntersecting) suspend();
        schedule();
      }, { threshold: [0, .45] }).observe(stage);
    reel.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && video.isConnected && !document.fullscreenElement) return dismiss();
      if (event.key === " " && event.target.matches('.reel-slide a[role="button"]')) {
        event.preventDefault();
        if (!event.repeat) event.target.click();
        return;
      }
      if (event.altKey || event.metaKey || event.ctrlKey) return;
      const target = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: slides.length - 1 }[event.key];
      if (typeof target !== "number") return;
      event.preventDefault();
      select(target);
      if (strip.contains(event.target)) tabs[index].focus({ preventScroll: true });
    });
    // One slide per horizontal trackpad gesture, including its momentum tail.
    let lastWheel = -Infinity, travel = 0;
    stage.addEventListener("wheel", (event) => {
      if (event.ctrlKey || Math.abs(event.deltaX) <= Math.abs(event.deltaY)) return;
      if (event.timeStamp - lastWheel > 180) travel = 0;
      lastWheel = event.timeStamp;
      if (travel === null) return;
      travel += event.deltaX;
      if (Math.abs(travel) >= 48) {
        select(index + Math.sign(travel));
        travel = null;
      }
    }, { passive: true });

    let drag, swiped = false;
    function resetDrag() {
      drag = null;
      stage.classList.remove("dragging");
      stage.style.removeProperty("--drag");
    }
    stage.addEventListener("pointerdown", (event) => {
      resetDrag();
      swiped = false;
      if (!event.isPrimary || event.button || event.target.closest("button")) return;
      const link = event.target.closest("a");
      if (!link) return;
      link.setPointerCapture(event.pointerId);
      drag = { x: event.clientX, y: event.clientY, id: event.pointerId };
    });
    stage.addEventListener("pointermove", (event) => {
      if (drag?.id !== event.pointerId) return;
      const dx = event.clientX - drag.x;
      if (Math.abs(dx) < 6 && !stage.classList.contains("dragging")) return;
      stage.classList.add("dragging");
      stage.style.setProperty("--drag", Math.max(-160, Math.min(160, dx * .65)) + "px");
    });
    stage.addEventListener("pointercancel", resetDrag);
    stage.addEventListener("lostpointercapture", resetDrag);
    stage.addEventListener("pointerup", (event) => {
      if (drag?.id !== event.pointerId) return;
      const dx = event.clientX - drag.x, dy = event.clientY - drag.y;
      resetDrag();
      swiped = Math.abs(dx) >= 36 && Math.abs(dx) >= Math.abs(dy) * 1.4;
      if (swiped) select(index - Math.sign(dx));
    });
    stage.addEventListener("click", (event) => {
      if (swiped && event.detail) {
        event.preventDefault();
        event.stopPropagation();
      }
      swiped = false;
    }, true);
    function followClip() {
      const match = /^#tour-([a-z]+)(?:\/([a-z-]+))?$/.exec(location.hash);
      if (!match) return;
      const [, key, chapter] = match;
      const i = tabs.findIndex((button) => button.dataset.clip === key);
      if (i < 0) return;
      const scene = scenes[key]?.find(([name]) => sceneId(name) === chapter);
      if (i === index && video.isConnected && scene) {
        initialTime = scene[1];
        if (video.paused) video.currentTime = scene[1];
        else play(scene[1]);
      } else select(i, false, scene?.[1] ?? 0);
      reel.scrollIntoView({ block: "start", behavior: "instant" });
    }
    // Native file links remain usable without scripting. A repeated fragment
    // does not fire hashchange, so return to the existing player explicitly.
    for (const link of document.querySelectorAll("a[data-tour]")) {
      link.href = "#tour-" + link.dataset.tour;
      link.addEventListener("click", (event) => {
        if (link.hash !== location.hash || event.button || event.metaKey ||
            event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        if (link.dataset.tour.includes("/")) return followClip();
        reel.scrollIntoView({ block: "start", behavior: "instant" });
      });
    }
    window.addEventListener("hashchange", followClip);
    select(0, false);
    strip.hidden = bar.hidden = false;
    reel.classList.add("is-ready");
    followClip();
  }

  const viewer = document.querySelector(".image-viewer");
  if (typeof viewer.showModal === "function") {
    const image = viewer.querySelector("img");
    image.draggable = false;
    let slides = [],
      index = 0,
      opener = null,
      gesture = null,
      requestedIndex = 0,
      slideRequest = 0;
    const show = async (next) => {
      const request = ++slideRequest;
      requestedIndex = (next + slides.length) % slides.length;
      const targetIndex = requestedIndex;
      const direction = next < index ? -1 : 1;
      const slide = slides[targetIndex];
      viewer.setAttribute("aria-busy", "true");
      const loading = viewer.querySelector(".viewer-loading");
      put(loading, "Loading preview…");
      loading.hidden = false;
      try {
        await loadBitmap(slide.src);
        if (request !== slideRequest || !viewer.open) return;
        index = targetIndex;
        image.src = slide.src;
        putAttribute(image, "alt", slide.alt, slide.altValues);
        put(
          viewer.querySelector(".viewer-caption"),
          slide.alt,
          slide.altValues,
        );
        viewer.querySelector(".viewer-position").textContent =
          `${index + 1} / ${slides.length}`;
        viewer.querySelector("[data-viewer-original]").href = slide.src;
        loading.hidden = true;
        document.dispatchEvent(
          new CustomEvent("mesh-preview-change", {
            detail: { element: image, direction },
          }),
        );
      } catch {
        if (request === slideRequest)
          put(loading, "Preview couldn’t load. Choose it again to retry.");
      } finally {
        if (request === slideRequest) viewer.removeAttribute("aria-busy");
      }
    };
    viewer.querySelector(".viewer-controls").hidden = false;
    document.querySelectorAll("a[data-zoom]").forEach((link) => {
      link.addEventListener("click", (event) => {
        if (
          event.button !== 0 ||
          event.metaKey ||
          event.ctrlKey ||
          event.shiftKey ||
          event.altKey
        )
          return;
        event.preventDefault();
        opener = link;
        // Resolve the current preview theme at open time and de-duplicate the
        // repeated gallery captures while keeping their original captions.
        const unique = new Map();
        document.querySelectorAll("a[data-zoom]").forEach((item) => {
          if (!unique.has(item.href)) {
            const binding = window.MeshTalkLocale?.binding(
              item.querySelector("img"),
              "alt",
            ) ?? { source: item.querySelector("img").alt, values: {} };
            unique.set(item.href, {
              src: item.href,
              alt: binding.source,
              altValues: binding.values,
            });
          }
        });
        slides = [...unique.values()];
        show(slides.findIndex((slide) => slide.src === link.href));
        viewer.showModal();
      });
    });
    viewer
      .querySelector("[data-viewer-prev]")
      .addEventListener("click", () => show(requestedIndex - 1));
    viewer
      .querySelector("[data-viewer-next]")
      .addEventListener("click", () => show(requestedIndex + 1));
    viewer.addEventListener("keydown", (event) => {
      if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
        event.preventDefault();
        show(requestedIndex + (event.key === "ArrowRight" ? 1 : -1));
      }
    });
    image.addEventListener("pointerdown", (event) => {
      if (event.pointerType !== "touch" || !event.isPrimary) return;
      gesture = { id: event.pointerId, x: event.clientX, y: event.clientY };
      image.setPointerCapture(event.pointerId);
    });
    image.addEventListener("pointerup", (event) => {
      if (gesture?.id !== event.pointerId) return;
      const dx = event.clientX - gesture.x,
        dy = event.clientY - gesture.y;
      gesture = null;
      if (Math.abs(dx) > 48 && Math.abs(dx) > Math.abs(dy) * 1.5)
        show(requestedIndex + (dx < 0 ? 1 : -1));
    });
    ["pointercancel", "lostpointercapture"].forEach((type) =>
      image.addEventListener(type, () => {
        gesture = null;
      }),
    );
    viewer.addEventListener("close", () => {
      gesture = null;
      slideRequest++;
      viewer.removeAttribute("aria-busy");
      opener?.focus({ preventScroll: true });
    });
    viewer.addEventListener("click", (event) => {
      if (event.target !== viewer) return;
      const bounds = viewer.getBoundingClientRect();
      if (
        event.clientX < bounds.left ||
        event.clientX > bounds.right ||
        event.clientY < bounds.top ||
        event.clientY > bounds.bottom
      )
        viewer.close();
    });
  }
})();
