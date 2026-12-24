import {
  useContext,
  useLayoutEffect,
  useEffectEvent,
  useRef,
  useState,
  type RefObject,
  type KeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { Languages, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSettings } from "@/store/settings";
import {
  ariaShortcut,
  draftShortcut,
  formatShortcut,
  matchesShortcut,
  shortcutPlatformIsMac,
} from "@/lib/screenshotShortcuts";
import { DraftTranslation } from "./ConversationTranslation";
import {
  TranslationContext,
  useMessageTranslation,
} from "./useConversationTranslation";
import { eligibleText, languageName } from "./translationQueue";
import {
  draftMode,
  translationAvailable,
  isRelay,
  profile,
  profileLabel,
} from "./translationSession";

type Range = { start: number; end: number };
type Snapshot = { scope: string; text: string };
type Intent = Snapshot &
  Range & {
    selection: Range;
    revision: number;
    follow: boolean;
    review?: boolean;
    serial: number;
  };
type Undo = Snapshot & Range & { original: string; revision: number };

// Preserve surrounding whitespace and never silently alter a pasted link, a
// mention, or the paragraph structure of the original draft.
function intact(original: string, translation: string) {
  const tokens = (s: string) =>
    s.match(/(?:https?:\/\/|www\.)\S+|@[\p{L}\p{N}_-]+|\n/giu) ?? [];
  const a = tokens(original),
    b = tokens(translation);
  return a.length === b.length && a.every((token, i) => token === b[i]);
}

export function useDraftEditor({
  editor,
  revision,
  text,
  enabled,
  change,
}: {
  editor: RefObject<HTMLTextAreaElement | null>;
  revision: RefObject<number>;
  text: string;
  enabled: boolean;
  change: (next: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const context = useContext(TranslationContext);
  const capture = useSettings((s) => s.screenshotShortcuts);
  const saved = useSettings((s) => s.local?.draftShortcut);
  const shortcut = draftShortcut(saved, capture);
  const provider = context?.provider ?? "system";
  const config = profile(context ?? undefined, provider);
  const target = context?.draft_target || context?.target;
  const mode = context ? draftMode(context) : "off";
  const allowed =
    enabled && context && !context.retryLoad && translationAvailable(context);
  const scope = allowed
    ? JSON.stringify([context.scope, provider, config?.revision, target, mode])
    : "";
  const [intent, setIntent] = useState<Intent>();
  const [dismissed, dismiss] = useState<Snapshot>();
  const [range, select] = useState<Range & { text: string }>();
  const selection = range?.text === text ? range : undefined;
  const [rejected, setRejected] = useState<Snapshot>();
  const invalid =
    !!rejected && rejected.scope === scope && rejected.text === text;
  const reject = (failed: boolean) =>
    setRejected(failed && scope ? { scope, text } : undefined);
  const [composing, compose] = useState(false);
  const undo = useRef<Undo | undefined>(undefined);
  const serial = useRef(0);
  const caret = useRef<Range | undefined>(undefined);
  const current = (value?: Snapshot) =>
    !!scope && value?.scope === scope && value.text === text;
  const active =
    current(intent) && context?.visible && !composing ? intent : undefined;
  const suppressed = current(dismissed);
  const input =
    !scope || composing || suppressed || (!active && !context?.preview)
      ? ""
      : active
        ? text.slice(active.start, active.end)
        : text;
  const explicit = active && !active.follow;
  const tx = useMessageTranslation(
    explicit ? "draft-" + active.serial : "draft",
    input,
    true,
    explicit ? "draft_once" : "draft",
  );
  const result = tx.result;
  const value =
    result?.status === 0 ? result.text.replace(/\r\n?/g, "\n").trim() : "";
  const safe = !!value && intact(input.trim(), value);
  const ready = safe && value !== input.trim();
  const waiting = !!active && !result;
  const focus = () => editor.current?.focus({ preventScroll: true });
  const cancel = () => {
    reject(false);
    setIntent(undefined);
    dismiss({ scope, text });
  };
  function replace(range: Range, translated: string) {
    const el = editor.current;
    if (!el || el.value !== text || !scope || !context || document.hidden)
      return;
    const original = text.slice(range.start, range.end);
    if (!translated || !intact(original.trim(), translated)) return;
    const insert =
      original.slice(0, original.length - original.trimStart().length) +
      translated +
      original.slice(original.trimEnd().length);
    const next = text.slice(0, range.start) + insert + text.slice(range.end);
    if (next === text) return;
    if (!intact(text, next)) {
      cancel();
      reject(true);
      return;
    }
    const pos = range.start + insert.length;
    caret.current = { start: pos, end: pos };
    change(next);
    undo.current = {
      scope: context.scope,
      text: next,
      original: text,
      revision: revision.current,
      start: el.selectionStart,
      end: el.selectionEnd,
    };
    dismiss({ scope, text: next });
    setIntent(undefined);
  }
  function selectionMoved(el: HTMLTextAreaElement) {
    return (
      active &&
      el.value === text &&
      (el.selectionStart !== active.selection.start ||
        el.selectionEnd !== active.selection.end)
    );
  }
  const checkSelection = useEffectEvent(() => {
    const el = editor.current;
    if (el && selectionMoved(el)) {
      cancel();
      return false;
    }
    return true;
  });
  useLayoutEffect(() => {
    const el = editor.current;
    if (!active || !el) return;
    const changed = () => {
      checkSelection();
    };
    el.addEventListener("selectionchange", changed);
    return () => el.removeEventListener("selectionchange", changed);
  }, [active, editor]);
  const reconcile = useEffectEvent(() => {
    const el = editor.current;
    if (el && caret.current) {
      const { start, end } = caret.current;
      caret.current = undefined;
      focus();
      el.setSelectionRange(start, end);
      el.style.height = "auto";
      el.style.height = Math.min(160, el.scrollHeight) + "px";
    }
    if (
      undo.current &&
      (undo.current.scope !== context?.scope ||
        undo.current.text !== text ||
        undo.current.revision !== revision.current)
    )
      undo.current = undefined;
    if (rejected && !invalid) setRejected(undefined);
    if (range && !selection) select(undefined);
    if (dismissed && !suppressed) dismiss(undefined);
    if (intent && (!active || revision.current !== intent.revision)) {
      setIntent(undefined);
      return;
    }
    // Following an existing preview does not authorize replacing the draft.
    if (active?.follow && result) {
      setIntent(undefined);
      return;
    }
    if (
      active &&
      !active.review &&
      ready &&
      el === document.activeElement &&
      document.hasFocus() &&
      checkSelection()
    )
      replace(active, value);
  });
  useLayoutEffect(() => {
    reconcile();
  });
  function translate() {
    const el = editor.current;
    if (
      !scope ||
      context?.saving ||
      !el ||
      composing ||
      waiting ||
      el.value !== text
    )
      return;
    const selected = el.selectionStart !== el.selectionEnd;
    const start = selected ? el.selectionStart : 0,
      end = selected ? el.selectionEnd : text.length;
    if (!eligibleText(text.slice(start, end))) {
      reject(selected || !!text.trim());
      return;
    }
    // Never send a fragment of an address, mention or surrogate pair.
    if (selected && (start > 0 || end < text.length)) {
      for (const match of text.matchAll(
        /(?:https?:\/\/|www\.)\S+|@[\p{L}\p{N}_-]+|[\u{10000}-\u{10ffff}]/giu,
      )) {
        const inside = (pos: number) =>
          pos > match.index && pos < match.index + match[0].length;
        if (inside(start) || inside(end)) {
          reject(true);
          return;
        }
      }
    }
    const full = start === 0 && end === text.length;
    reject(false);
    focus();
    if (full && !active && ready) {
      replace({ start, end }, value);
      return;
    }
    dismiss(undefined);
    setIntent({
      scope,
      text,
      start,
      end,
      revision: revision.current,
      selection: { start: el.selectionStart, end: el.selectionEnd },

      follow: full && !!context?.preview && !result,
      serial: ++serial.current,
    });
  }
  function keyDown(event: KeyboardEvent | globalThis.KeyboardEvent) {
    const e = "nativeEvent" in event ? event.nativeEvent : event;
    if (
      !enabled ||
      composing ||
      e.target !== editor.current ||
      e.defaultPrevented ||
      e.isComposing ||
      e.keyCode === 229
    )
      return false;
    const plain = !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey;
    const previous = undo.current;
    if (
      previous &&
      previous.scope === context?.scope &&
      previous.text === text &&
      previous.revision === revision.current &&
      e.code === "KeyZ" &&
      !e.altKey &&
      !e.shiftKey &&
      (shortcutPlatformIsMac()
        ? e.metaKey && !e.ctrlKey
        : e.ctrlKey && !e.metaKey)
    ) {
      event.preventDefault();
      undo.current = undefined;
      caret.current = previous;
      change(previous.original);
      dismiss({ scope, text: previous.original });
      setIntent(undefined);
      return true;
    }
    if (!scope || context?.saving) return false;
    if (
      plain &&
      e.key === "Escape" &&
      (active || result || invalid || tx.wanted)
    ) {
      event.preventDefault();
      event.stopPropagation();
      cancel();
      return true;
    }
    if (waiting && e.key === "Enter" && !e.shiftKey) {
      event.preventDefault();
      return true;
    }
    if (
      plain &&
      e.key === "Tab" &&
      editor.current &&
      (editor.current.selectionStart === editor.current.selectionEnd ||
        (editor.current.selectionStart === 0 &&
          editor.current.selectionEnd === text.length)) &&
      ready &&
      (!active ||
        (active.review && active.start === 0 && active.end === text.length)) &&
      !invalid &&
      !suppressed &&
      !tx.downloading &&
      !tx.pending
    ) {
      event.preventDefault();
      replace({ start: 0, end: text.length }, value);
      return true;
    }
    if (matchesShortcut(e, shortcut)) {
      event.preventDefault();
      translate();
      return true;
    }
    return false;
  }
  const service =
    isRelay(provider) && context
      ? profileLabel(context, provider, t)
      : t(provider === "google" ? "translation.google" : "translation.apple");
  const label =
    scope && target
      ? [
          t("translation.translate", {
            language: languageName(target, i18n.language),
          }),
          service,
          config && new URL(config.endpoint).host,
          formatShortcut(shortcut),
        ]
          .filter(Boolean)
          .join(" · ")
      : "";
  const candidate = selection
    ? text.slice(selection.start, selection.end)
    : text;
  const button =
    scope &&
    context?.visible &&
    !composing &&
    (!ready || selection) &&
    (waiting || (mode !== "off" && eligibleText(candidate))) ? (
      <Button
        type="button"
        size="icon"
        variant="ghost"
        className="size-9 shrink-0 text-muted-foreground"
        data-testid="draft-translate"
        aria-label={waiting ? t("common.cancel") : label}
        title={waiting ? t("common.cancel") : label}
        disabled={context?.saving && !waiting}
        aria-keyshortcuts={waiting ? "Escape" : ariaShortcut(shortcut)}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          if (waiting) {
            cancel();
            focus();
          } else translate();
        }}
      >
        {waiting ? (
          <LoaderCircle className="motion-safe:animate-spin" />
        ) : (
          <Languages />
        )}
      </Button>
    ) : null;
  return {
    button,
    waiting,
    keyDown,
    blur: () => {
      if (waiting) cancel();
    },
    selectionChanged(el: HTMLTextAreaElement) {
      const { selectionStart: start, selectionEnd: end } = el;
      if (selectionMoved(el)) cancel();
      if (mode === "off" && !invalid && !selection) return;
      if (invalid) reject(false);
      if (start === end) {
        if (selection) select(undefined);
      } else if (selection?.start !== start || selection.end !== end)
        select({ start, end, text: el.value });
    },
    composition: compose,
    feedback: waiting ? (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t("translation.translating")}
      </p>
    ) : scope && invalid ? (
      <p role="alert" className="px-3 py-2 text-xs">
        {t("translation.selectText")}
      </p>
    ) : scope && !suppressed && !composing ? (
      <DraftTranslation
        showTab={
          (!selection ||
            (selection.start === 0 && selection.end === text.length)) &&
          (!active ||
            !!(
              active.review &&
              active.start === 0 &&
              active.end === text.length
            )) &&
          !invalid &&
          !suppressed &&
          !tx.downloading &&
          !tx.pending
        }
        text={input}
        tx={{
          ...tx,
          request: (show) => {
            if (active && show) setIntent({ ...active, review: true });
            tx.request(show);
          },
        }}
        focusEditor={focus}
        apply={() => replace(active ?? { start: 0, end: text.length }, value)}
        unsafe={result?.status === 0 && !safe}
      />
    ) : null,
  };
}
