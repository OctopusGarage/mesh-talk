/* Optional motion layer. Content and native interactions never wait for it. */
(() => {
  if (typeof Element.prototype.animate !== "function") return;

  const preference = matchMedia("(prefers-reduced-motion: reduce)");
  const active = new Map();
  const generations = new WeakMap();
  const easing = "cubic-bezier(0.16, 1, 0.3, 1)";
  let epoch = 0;

  function cancel(element) {
    active.get(element)?.cancel();
    active.delete(element);
  }

  function play(element, frames, duration, delay = 0, timing = easing) {
    if (!element || preference.matches || document.hidden) return;
    cancel(element);
    const animation = element.animate(frames, {
      duration,
      delay,
      easing: timing,
      fill: "backwards",
    });
    active.set(element, animation);
    // A cancelled animation rejects finished; always consume both outcomes.
    animation.finished.then(
      () => {
        if (active.get(element) === animation) active.delete(element);
      },
      () => {},
    );
  }

  function cancelAll() {
    epoch++;
    for (const element of active.keys()) cancel(element);
  }

  preference.addEventListener("change", cancelAll);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) cancelAll();
  });

  const duet = document.querySelector(".duet");
  const nav = document.querySelector(".nav");
  function updateScroll() {
    if (preference.matches || document.hidden) return;
    const y = Math.max(0, window.scrollY);
    nav.classList.toggle("compact", y > 80);
    const height = Math.max(1, document.documentElement.scrollHeight - innerHeight);
    nav.style.setProperty("--progress", Math.min(1, y / height));
    const tilt = Math.max(0, 1 - y / 430);
    duet.style.setProperty("--tilt", tilt);
    duet.style.setProperty("--spread", (1 - tilt) * 3 + "%");
  }
  window.addEventListener("scroll", updateScroll, { passive: true });
  preference.addEventListener("change", updateScroll);
  document.addEventListener("visibilitychange", updateScroll);
  if ("ResizeObserver" in window) new ResizeObserver(updateScroll).observe(document.body);
  updateScroll();

  const precise = matchMedia("(hover: hover) and (pointer: fine)");
  for (const card of document.querySelectorAll(".chat-window, .cap, .package-action")) {
    const magnetic = card.classList.contains("package-action");
    card.addEventListener("pointermove", (event) => {
      if (preference.matches || !precise.matches) return;
      const box = card.getBoundingClientRect();
      const x = event.clientX - box.left;
      const y = event.clientY - box.top;
      if (magnetic) {
        card.style.setProperty("--pull-x", (x / box.width - .5) * 5 + "px");
        card.style.setProperty("--pull-y", (y / box.height - .5) * 5 + "px");
      } else {
        card.style.setProperty("--x", x + "px");
        card.style.setProperty("--y", y + "px");
      }
    });
    card.addEventListener("pointerleave", () => {
      card.style.removeProperty("--pull-x");
      card.style.removeProperty("--pull-y");
    });
  }
  if ("IntersectionObserver" in window && !location.hash) {
    const reveal = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        reveal.unobserve(entry.target);
        // A scroll-to-click must not move a link out from under the pointer.
        const heading = entry.target.querySelector("h2");
        if (heading) play(heading, [{ opacity: 0.68, transform: "translateY(14px)" }, { opacity: 1, transform: "none" }], 420);
      }
    });
    document.querySelectorAll(".section__head").forEach((el) => reveal.observe(el));
  }

  // One finite sequence. The resting UI is also the reduced-motion and no-JS view.
  const bubbles = [...duet.querySelectorAll(".bubble")];
  function exchange() {
    // Show the receipt after the outgoing file has finished transferring.
    const arrivals = [100, 620, 1060, 1720, 2160, 2690];
    bubbles.forEach((bubble, i) => {
      const side = bubble.classList.contains("outgoing") ? 1 : -1;
      play(bubble, [
        { opacity: 0, transform: `translate(${side * 10}px, 8px) scale(.92)` },
        { opacity: 1, transform: "none" },
      ], 340, arrivals[i]);
    });
    play(duet.querySelector(".typing"), [{ opacity: 0 }, { opacity: 1, offset: .3 }, { opacity: 1, offset: .8 }, { opacity: 0 }], 470, 170);
    play(duet.querySelector(".transfer"), [{ transform: "scaleX(0)" }, { transform: "scaleX(1)" }], 450, 1240);
    const waveform = duet.querySelector(".audio-note svg");
    play(waveform, [
      { clipPath: "inset(0 100% 0 0)" },
      { clipPath: "inset(0 0 0 0)" },
    ], 580, 2240);
  }
  if (!location.hash && scrollY < 100) exchange();
  duet.addEventListener("pointerenter", () => {
    if (precise.matches && !active.has(bubbles.at(-1))) exchange();
  });

  const sticker = document.querySelector(".stamp");
  sticker.addEventListener("mesh-sticker-send", () => {
    play(sticker, [
      { transform: "translateY(18px) scale(.6)", opacity: .2 },
      { transform: "none", opacity: 1 },
    ], 260);
  });
  const bar = document.querySelector(".reel-bar");
  const scenes = document.querySelector(".scenes");
  bar.addEventListener("mesh-clip-change", () => {
    play(scenes, [{ opacity: .4 }, { opacity: 1 }], 220);
    play(bar.querySelector("div"), [
      { opacity: .3, transform: "translateY(5px)" },
      { opacity: 1, transform: "none" },
    ], 240);
  });

  const face = document.querySelector(".pack-sample strong svg");
  document.querySelector(".pack-lab").addEventListener("click", (event) => {
    if (event.target.closest("[data-face]"))
      play(face, [{ opacity: .3, transform: "scale(.84)" }, { opacity: 1, transform: "none" }], 200);
  });

  // Hint once, leaving the actual comparison range untouched.
  const panel = document.querySelector("#customization-panel");
  if ("IntersectionObserver" in window && !preference.matches && CSS.registerProperty) {
    const seam = panel.querySelector(".seam");
    const hint = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting || seam.hidden) return;
      hint.disconnect();
      play(panel, [
        { "--nudge": "0%" }, { "--nudge": "7%" }, { "--nudge": "-4%" }, { "--nudge": "0%" },
      ], 1250, 120, "ease-in-out");
      play(seam, [{ scale: 1 }, { scale: 1.14 }, { scale: 1 }], 850);
    }, { threshold: .5 });
    const stopHint = () => {
      hint.disconnect();
      cancel(panel);
      cancel(seam);
    };
    const theme = panel.closest("figure");
    for (const event of ["pointerdown", "focusin", "input"])
      theme.addEventListener(event, stopHint, true);
    hint.observe(seam);
  }

  const features = document.querySelectorAll(".cap-art");
  function illustrate(art) {
    play(art.querySelector("i"), [{ opacity: 0, transform: "translateX(-8px)" }, { opacity: 1, transform: "none" }], 320);
    play(art.querySelector("svg"), [{ transform: "translateY(6px) scale(.8)" }, { transform: "none" }], 320);
  }
  if ("IntersectionObserver" in window) {
    const seen = new IntersectionObserver((entries) => {
      for (const entry of entries) if (entry.isIntersecting) {
        illustrate(entry.target);
        seen.unobserve(entry.target);
      }
    });
    for (const art of features) {
      seen.observe(art);
      art.parentElement.addEventListener("pointerenter", () => illustrate(art));
    }
  }
  const peers = document.querySelector(".peers");
  const layer = peers.querySelector(".flights");
  function clearFlights() {
    peers.querySelectorAll("small, .flights > *").forEach(cancel);
    layer.replaceChildren();
  }
  peers.addEventListener("mesh-transfer", ({ detail: { source, targets } }) => {
    clearFlights();
    if (!targets.length || preference.matches || document.hidden) return;
    // Geometry comes from the actual cards, including the narrow two-row layout.
    const anchor = (peer) => [peer.offsetLeft + peer.offsetWidth / 2, peer.offsetTop + 24];
    const [x, y] = anchor(source);
    targets.forEach((target, i) => {
      const [endX, endY] = anchor(target);
      const arc = Math.min(y, endY) - 65 - i * 8;
      const path = document.createElementNS(layer.namespaceURI, "path");
      const curve = y === endY
        ? `Q${(x + endX) / 2} ${arc} ${endX} ${endY}`
        : `C${x + 42} ${y + 65} ${endX + 42} ${endY - 65} ${endX} ${endY}`;
      path.setAttribute("d", `M${x} ${y} ${curve}`);
      const file = document.createElementNS(layer.namespaceURI, "use");
      file.setAttribute("href", "#file-glyph");
      layer.append(path, file);
      const length = path.getTotalLength();
      const frames = Array.from({ length: 33 }, (_, step) => {
        const point = path.getPointAtLength(length * step / 32);
        return {
          opacity: step === 0 || step === 32 ? 0 : 1,
          transform: `translate(${point.x}px, ${point.y}px)`,
        };
      });
      play(path, [{ opacity: 0 }, { opacity: .9, offset: .2 }, { opacity: 0 }], 1050, i * 120);
      play(file, frames, 900, i * 120, "ease-in-out");
      play(target.querySelector("small"), [
        { opacity: 0, transform: "translateY(4px)" },
        { opacity: 1, transform: "none" },
      ], 220, 760 + i * 120);
    });
  });
  preference.addEventListener("change", clearFlights);
  window.addEventListener("resize", clearFlights);
  document.querySelector(".network-proof").addEventListener("mesh-route-change", clearFlights);

  // The ownership statement resolves first; the real app settles into its
  // frame. Run once at the top of a visit, never on section navigation.
  if (!location.hash && window.scrollY < 100) {
    play(
      document.querySelector(".hero h1 span"),
      [{ opacity: 0.45 }, { opacity: 1 }],
      520,
    );
    play(
      document.querySelector(".hero__cta"),
      [{ transform: "translateY(8px)", opacity: 0.7 }, { transform: "none", opacity: 1 }],
      240,
      60,
    );
    play(
      document.querySelector(".duet"),
      [
        { transform: "scale(0.985)", opacity: 0.72 },
        { transform: "scale(1)", opacity: 1 },
      ],
      640,
      60,
    );
  }

  // The source of truth changes immediately in site.js. Decode only to avoid
  // animating an empty bitmap; rapid changes invalidate older decode work.
  document.addEventListener("mesh-preview-change", async (event) => {
    const image = event.detail?.element;
    if (!(image instanceof HTMLImageElement)) return;
    const generation = (generations.get(image) ?? 0) + 1;
    generations.set(image, generation);
    cancel(image);
    if (image.id === "preview-image") cancel(image.closest(".preview-link"));
    if (preference.matches || document.hidden) return;
    const currentEpoch = epoch;
    const source = image.src;
    try {
      await image.decode();
    } catch {
      return;
    }
    if (
      generations.get(image) !== generation ||
      currentEpoch !== epoch ||
      image.src !== source ||
      !image.isConnected ||
      image.closest("dialog:not([open])")
    )
      return;
    const distance = event.detail.direction === -1 ? -4 : 4;
    play(
      image,
      [
        { opacity: 0.85, transform: `translateX(${distance}px)` },
        { opacity: 1, transform: "translateX(0)" },
      ],
      180,
    );
  });

  document.querySelectorAll("dialog").forEach((dialog) => {
    const observer = new MutationObserver(() => {
      if (!dialog.open) {
        cancelDialog();
        return;
      }
      play(
        dialog,
        [
          { opacity: 0.65, transform: "translateY(8px) scale(0.99)" },
          { opacity: 1, transform: "translateY(0) scale(1)" },
        ],
        240,
      );
    });
    function cancelDialog() {
      cancel(dialog);
      dialog.querySelectorAll("img").forEach((image) => {
        generations.set(image, (generations.get(image) ?? 0) + 1);
        cancel(image);
      });
    }
    observer.observe(dialog, { attributes: true, attributeFilter: ["open"] });
    dialog.addEventListener("close", cancelDialog);
  });
})();
