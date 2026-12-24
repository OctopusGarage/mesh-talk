/**
 * "Ink & Signal" shared motion — restrained, silky, reduced-motion aware.
 *
 * Durations stay short (120–260ms) and eases are tasteful. The global CSS already
 * neutralizes CSS transitions/animations under `prefers-reduced-motion`; this module
 * covers JS-driven (framer-motion) animation. Use `useMotionOK()` to no-op motion when
 * the user prefers reduced motion.
 */
import {
  useSyncExternalStore,
  useLayoutEffect,
  useRef,
  type RefObject,
} from "react";
import type { Transition, Variants } from "framer-motion";

/** Default tasteful ease (a soft, slightly-overshootless out-curve). */
export const ease = [0.22, 1, 0.36, 1] as const;

/** Standard timed transition for entrances. */
export const transition: Transition = { duration: 0.22, ease };

/** Shared motion tokens for small state changes. Keep these stable so related
 * controls feel like one product instead of a collection of local timings. */
export const motionTokens = {
  fast: 0.12,
  standard: 0.18,
  surface: 0.22,
  emphasis: 0.3,
} as const;

export const iconSwap: Variants = {
  hidden: { opacity: 0, scale: 0.78, filter: "blur(2px)" },
  visible: {
    opacity: 1,
    scale: 1,
    filter: "blur(0px)",
    transition: { duration: motionTokens.fast, ease },
  },
  exit: {
    opacity: 0,
    scale: 0.86,
    filter: "blur(2px)",
    transition: { duration: 0.08, ease },
  },
};

export const buttonState: Variants = {
  idle: { opacity: 1, scale: 1 },
  busy: { opacity: 0.88, scale: 0.98, transition: { duration: 0.1, ease } },
  success: {
    opacity: 1,
    scale: [1, 1.04, 1],
    transition: { duration: 0.3, ease },
  },
};

/** A short, snappy transition for hover/tap micro-interactions. */
const transitionFast: Transition = { duration: 0.13, ease };

/** Fade + small upward slide — the workhorse entrance for content. */
export const fadeSlideUp: Variants = {
  hidden: { opacity: 0, y: 8 },
  visible: { opacity: 1, y: 0, transition },
  exit: { opacity: 0, y: 8, transition: transitionFast },
};

/** Stagger container for lists — pair with `fadeSlideUp` on each child. */
export const listStagger: Variants = {
  hidden: {},
  visible: { transition: { staggerChildren: 0.04, delayChildren: 0.02 } },
};

/** Keep list entrances within a short, visible window. Longer lists appear at once. */
export const MAX_STAGGER_ITEMS = 6;

let preferenceQuery: MediaQueryList | null = null;
let querySource: typeof window.matchMedia | undefined;

function motionPreference(): MediaQueryList | null {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function")
    return null;
  if (querySource !== window.matchMedia) {
    querySource = window.matchMedia;
    try {
      preferenceQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
    } catch {
      preferenceQuery = null;
    }
  }
  return preferenceQuery;
}

function subscribePreference(notify: () => void) {
  const query = motionPreference();
  if (!query) return () => {};
  query.addEventListener("change", notify);
  return () => query.removeEventListener("change", notify);
}

// Unknown/server preferences never opt a user into animation. The same live
// observer serves transitions and static sticker previews, including OS changes.
const reducedOnServer = () => true;
const reducedSnapshot = () => motionPreference()?.matches !== false;

/**
 * Returns `true` when JS-driven motion should run, `false` when the user prefers
 * reduced motion. Components should gate animation props on this:
 *
 *   const ok = useMotionOK();
 *   <motion.div initial={ok ? "hidden" : false} animate="visible" variants={fadeSlideUp} />
 */
export function useMotionOK(): boolean {
  return !useSyncExternalStore(
    subscribePreference,
    reducedSnapshot,
    reducedOnServer,
  );
}

// Only live transitions need a listener. History rows stay idle.
export function animateIndicator(
  node: Element,
  frames: Keyframe[],
  timing: KeyframeAnimationOptions,
) {
  if (!node.animate || reducedSnapshot()) return;
  const animation = node.animate(frames, timing);
  const unsubscribe = subscribePreference(() => {
    if (reducedSnapshot()) cancel();
  });
  function cancel() {
    unsubscribe();
    animation.cancel();
  }
  animation.finished.then(unsubscribe, unsubscribe);
  return cancel;
}

// Measure only on selection. The marker belongs to the current button, so
// scrolling, relabeling and resizing never need a position observer.
export function useNavigationMarker(
  host: RefObject<HTMLElement | null>,
  selection: string | null,
) {
  const prior = useRef<HTMLElement | null>(null);
  const motion = useMotionOK();
  useLayoutEffect(() => {
    const nav = host.current;
    const previous = prior.current;
    const current =
      selection && nav
        ? nav.querySelector<HTMLElement>('[aria-current="page"]')
        : null;
    prior.current = current;
    if (
      !motion ||
      !nav ||
      !current ||
      !previous ||
      previous === current ||
      !nav.contains(previous) ||
      current.matches(":focus-visible")
    )
      return;
    const from = previous.getBoundingClientRect();
    const to = current.getBoundingClientRect();
    const dx = from.left - to.left;
    const dy = from.top - to.top;
    if (
      !from.height ||
      !to.height ||
      Math.abs(dx) > nav.clientWidth ||
      Math.abs(dy) > nav.clientHeight
    )
      return;
    current.style.setProperty("--marker-from", dx + "px " + dy + "px");
    current.setAttribute("data-marker-move", "");
    return () => {
      current.removeAttribute("data-marker-move");
      current.style.removeProperty("--marker-from");
    };
  }, [host, motion, selection]);
}
