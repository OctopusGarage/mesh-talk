import {
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
  type ComponentProps,
} from "react";
import { isMacOverlay } from "@/lib/platform";
import {
  draftShortcut,
  matchesShortcut,
  speechShortcut,
} from "@/lib/screenshotShortcuts";
import { useSettings } from "@/store/settings";
import type { VoiceCaptureDialog } from "./VoiceCaptureDialog";
import type { SpeechScope } from "./attachments/voiceInput";

export type VoicePanel = Pick<
  ComponentProps<typeof VoiceCaptureDialog>,
  "initial" | "reserveDraft" | "retain" | "onCancel" | "onSend"
> & { scope?: SpeechScope; current: () => boolean };
// The intake owner retains files only for this session. A weak marker lets a
// restored recording show beside its existing draft without inserting text twice.
const transcribed = new WeakSet<File>();
type Snapshot = { before: string; after: string; revision: number; file: File };

export function insertSpeech(
  text: string,
  start: number,
  end: number,
  words: string,
) {
  const left = text.slice(0, start),
    right = text.slice(end);
  const gap = (a: string, b: string) =>
    /[a-z0-9]$/i.test(a) && /^[a-z0-9]/i.test(b) ? " " : "";
  const prefix = left + gap(left, words) + words;
  return { text: prefix + gap(words, right) + right, caret: prefix.length };
}

export function useVoiceDraft(
  panel: VoicePanel | undefined,
  open: (() => void) | undefined,
  editor: RefObject<HTMLTextAreaElement | null>,
  text: string,
  revision: RefObject<number>,
  change: (next: string) => void,
  blocked: boolean,
) {
  const restored = panel?.initial?.clip;
  const [submitting, setSubmitting] = useState(false);
  const [review, setReview] = useState<File>();
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const snapshot = useRef<Snapshot | undefined>(undefined);
  const origin = useRef<
    { revision: number; start: number; end: number } | undefined
  >(undefined);
  const hold = useRef<AbortController | undefined>(undefined);
  const caret = useRef<number | undefined>(undefined);
  const language = useSettings((s) => s.local.speechLanguage);
  const voiceKey = useSettings((s) =>
    speechShortcut(
      s.local.speechShortcut,
      s.screenshotShortcuts,
      draftShortcut(s.local.draftShortcut, s.screenshotShortcuts),
    ),
  );
  const mac = isMacOverlay();
  const visible = !!panel;
  useLayoutEffect(() => {
    if (!visible) {
      setSubmitting(false);
      setReview(undefined);
      snapshot.current = undefined;
      hold.current?.abort();
      hold.current = undefined;
    }
    return () => {
      if (visible) hold.current?.abort();
    };
  }, [visible]);
  useLayoutEffect(() => {
    if (caret.current === undefined || !editor.current) return;
    const el = editor.current;
    el.focus({ preventScroll: true });
    el.setSelectionRange(caret.current, caret.current);
    el.style.height = "auto";
    el.style.height = Math.min(160, el.scrollHeight) + "px";
    caret.current = undefined;
  });
  function start(event?: KeyboardEvent) {
    if (!open || panel || blocked) return false;
    if (event) {
      if (!mac || !matchesShortcut(event, voiceKey)) return false;
      event.preventDefault();
      const controller = new AbortController();
      hold.current = controller;
      const release = () => controller.abort();
      const options = { capture: true, signal: controller.signal };
      window.addEventListener(
        "keyup",
        (e) => {
          if (e.code === event.code || /^(Meta|Alt|Control|Shift)/.test(e.code))
            release();
        },
        options,
      );
      // Hiding the editor blurs the textarea. Only a window blur ends the hold.
      window.addEventListener("blur", release, { signal: controller.signal });
    } else hold.current = undefined;
    const el = editor.current;
    origin.current = {
      revision: revision.current,
      start: el?.selectionStart ?? text.length,
      end: el?.selectionEnd ?? text.length,
    };
    open();
    return true;
  }
  function restore(file: File) {
    const saved = snapshot.current;
    if (
      saved?.file !== file ||
      saved.revision !== revision.current ||
      saved.after !== text
    )
      return false;
    change(saved.before);
    snapshot.current = undefined;
    return true;
  }
  return {
    start,
    shortcut: mac ? voiceKey : null,
    review: submitting
      ? undefined
      : (review ??
        (restored && transcribed.has(restored) ? restored : undefined)),
    undo(event: KeyboardEvent) {
      return (
        mac &&
        event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        !event.shiftKey &&
        event.code === "KeyZ" &&
        !!snapshot.current &&
        restore(snapshot.current.file)
      );
    },
    panel: panel && {
      ...panel,
      speech:
        mac && panel.scope
          ? {
              scope: panel.scope,
              language,
              blocked,
              restored: !!restored && transcribed.has(restored),
              release: hold.current?.signal,
              onText(file: File, words: string) {
                const source = origin.current;
                if (
                  !mounted.current ||
                  !panel.current() ||
                  !source ||
                  source.revision !== revision.current ||
                  blocked
                )
                  return false;
                const next = insertSpeech(
                  text,
                  source.start,
                  source.end,
                  words,
                );
                caret.current = next.caret;
                change(next.text);
                snapshot.current = {
                  before: text,
                  after: next.text,
                  revision: revision.current,
                  file,
                };
                transcribed.add(file);
                setReview(file);
                return true;
              },
            }
          : undefined,
      async onSend(file: File) {
        if (blocked || submitting) return false;
        setSubmitting(true);
        try {
          const accepted = await panel.onSend(file);
          if (mounted.current && accepted) restore(file);
          return accepted;
        } finally {
          if (mounted.current) setSubmitting(false);
        }
      },
    },
  };
}
