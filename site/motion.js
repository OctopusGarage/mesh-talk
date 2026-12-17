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

  function play(element, frames, duration, delay = 0) {
    if (!element || preference.matches || document.hidden) return;
    cancel(element);
    const animation = element.animate(frames, {
      duration,
      delay,
      easing,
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
    const height = Math.max(1, document.documentElement.scrollHeight - innerHeight);
    nav.style.setProperty("--progress", Math.min(1, y / height));
    duet.style.setProperty("--tilt", Math.max(0, 1 - y / 430));
  }
  window.addEventListener("scroll", updateScroll, { passive: true });
  preference.addEventListener("change", updateScroll);
  document.addEventListener("visibilitychange", updateScroll);
  if ("ResizeObserver" in window) new ResizeObserver(updateScroll).observe(document.body);
  updateScroll();

  const precise = matchMedia("(hover: hover) and (pointer: fine)");
  for (const card of document.querySelectorAll(".duet, .cap")) {
    const paired = card.classList.contains("duet");
    card.addEventListener("pointermove", (event) => {
      if (preference.matches || !precise.matches) return;
      const box = card.getBoundingClientRect();
      const x = event.clientX - box.left;
      const y = event.clientY - box.top;
      if (paired) {
        card.style.setProperty("--rx", (0.5 - y / box.height) * 4 + "deg");
        card.style.setProperty("--ry", (x / box.width - 0.5) * 4 + "deg");
      } else {
        card.style.setProperty("--x", x + "px");
        card.style.setProperty("--y", y + "px");
      }
    });
    card.addEventListener("pointerleave", () => {
      card.style.removeProperty("--rx");
      card.style.removeProperty("--ry");
    });
  }
  if ("IntersectionObserver" in window && !location.hash) {
    const reveal = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        reveal.unobserve(entry.target);
        play(entry.target, [{ opacity: 0.68, transform: "translateY(14px)" }, { opacity: 1, transform: "none" }], 360);
      }
    });
    document.querySelectorAll(".section__head").forEach((el) => reveal.observe(el));
  }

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
