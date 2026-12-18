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
  "initial" | "claimOpening" | "reserveDraft" | "retain" | "onCancel" | "onSend"
> & {
  scope?: SpeechScope;
  current: () => boolean;
  captureRevision?: (expected: string) => () => boolean;
  restoreDetached?: (text: string) => void;
};
// The intake owner retains files only for this session. A weak marker lets a
// restored recording show beside its existing draft without inserting text twice.
const transcribed = new WeakMap<File, Snapshot | null>();
// Pasting a file invalidates undo authority without changing the visible text.
// Equality only settles a text-only send. It must never authorize draft writes.
const transcriptText = new WeakMap<File, string>();
type Snapshot = {
  start: number;
  end: number;
  before: string;
  after: string;
  revision: number;
  file: File;
  unchanged?: () => boolean;
};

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
  const [confirming, setConfirming] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [review, setReview] = useState<File | null>();
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const snapshot = useRef<Snapshot | undefined>(undefined);
  const retained = panel?.initial?.previous ?? restored;
  useLayoutEffect(() => {
    const saved = retained && transcribed.get(retained);
    if (saved && !snapshot.current && saved.after === text) {
      snapshot.current = { ...saved, revision: revision.current };
    }
    const linked = snapshot.current;
    if (
      linked &&
      (linked.after !== text || linked.revision !== revision.current)
    ) {
      transcribed.set(linked.file, null);
      snapshot.current = undefined;
    }
  });
  const origin = useRef<
    | {
        revision: number;
        start: number;
        end: number;
        unchanged?: () => boolean;
      }
    | undefined
  >(undefined);
  // The initial microphone gesture precedes mounting the conversation panel.
  // Bind it once, before capture starts. Never rebase an in-flight recognition.
  useLayoutEffect(() => {
    if (panel && origin.current && !origin.current.unchanged)
      origin.current.unchanged = panel.captureRevision?.(text);
  }, [panel, text]);
  const hold = useRef<AbortController | undefined>(undefined);
  const caret = useRef<number | undefined>(undefined);
  const language = useSettings((s) => s.local.speechLanguage);
  const auto = useSettings((s) => s.local.speechAuto);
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
      setConfirming(false);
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
    // WebKit can put focus on the non-interactive shell when a button disappears.
    const focused = document.activeElement;
    if (
      focused === document.body ||
      (focused instanceof HTMLElement &&
        focused.tabIndex < 0 &&
        focused.contains(el)) ||
      document.activeElement?.hasAttribute("data-voice-record")
    )
      el.focus({ preventScroll: true });
    el.setSelectionRange(caret.current, caret.current);
    el.style.height = "auto";
    el.style.height = Math.min(160, el.scrollHeight) + "px";
    caret.current = undefined;
  });
  function start(event?: KeyboardEvent) {
    if (!open || panel || blocked) return false;
    if (event) {
      if (
        !mac ||
        document.activeElement !== editor.current ||
        !matchesShortcut(event, voiceKey)
      )
        return false;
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
    snapshotSelection();
    open();
    return true;
  }
  function snapshotSelection() {
    // Inserting speech must never consume a selected draft fragment.
    const at = editor.current?.selectionEnd ?? text.length;
    origin.current = {
      revision: revision.current,
      unchanged: panel?.captureRevision?.(text),
      start: at,
      end: at,
    };
  }
  function restore(file: File) {
    const saved = snapshot.current;
    if (
      saved?.file !== file ||
      saved.revision !== revision.current ||
      saved.unchanged?.() === false ||
      saved.after !== text
    )
      return false;
    transcribed.set(file, null);
    change(saved.before);
    snapshot.current = undefined;
    return true;
  }
  return {
    start,
    confirming,
    isTranscript(file: File) {
      return transcriptText.get(file) === text;
    },
    shortcut: mac ? voiceKey : null,
    audioOnly: !auto,
    review: submitting
      ? undefined
      : review === undefined && restored && transcribed.has(restored)
        ? restored
        : review,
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
      onCancel() {
        panel.onCancel();
        if (panel.current() && !editor.current?.hidden)
          editor.current?.focus({ preventScroll: true });
      },
      speech:
        mac && panel.scope
          ? {
              setConfirming,
              scope: panel.scope,
              language,
              auto,
              edited: () =>
                !snapshot.current || snapshot.current.unchanged?.() === false,
              blocked,
              restored: !!restored && transcribed.has(restored),
              release: hold.current?.signal,
              snapshot: snapshotSelection,
              captureOrigin() {
                const source = origin.current;
                return () =>
                  !!source &&
                  mounted.current &&
                  panel.current() &&
                  origin.current === source &&
                  source.revision === revision.current &&
                  source.unchanged?.() !== false;
              },
              reviewTake(file: File | null) {
                const linked = file && transcribed.has(file) ? file : null;
                setReview(linked);
                if (
                  file &&
                  snapshot.current &&
                  snapshot.current.file !== file
                ) {
                  restore(snapshot.current.file);
                  snapshot.current = undefined;
                }
                return !!linked;
              },
              onText(file: File, words: string) {
                const source = origin.current;
                if (
                  !mounted.current ||
                  !panel.current() ||
                  !source ||
                  source.revision !== revision.current ||
                  source.unchanged?.() === false ||
                  blocked
                )
                  return false;
                const prior = snapshot.current;
                const reuse =
                  prior?.file === file &&
                  prior.after === text &&
                  prior.unchanged?.() !== false;
                const before = reuse ? prior.before : text;
                const start = reuse ? prior.start : source.start;
                const end = reuse ? prior.end : source.end;
                const next = insertSpeech(before, start, end, words);
                caret.current = next.caret;
                change(next.text);
                snapshot.current = {
                  before,
                  start,
                  end,
                  after: next.text,
                  unchanged: panel.captureRevision?.(next.text),
                  revision: revision.current,
                  file,
                };
                transcriptText.set(file, next.text);
                transcribed.set(file, snapshot.current);
                setReview(file);
                return true;
              },
            }
          : undefined,
      async onSend(file: File, caption?: string) {
        if (blocked || submitting) return false;
        setSubmitting(true);
        try {
          const saved = snapshot.current;
          const accepted = await panel.onSend(file, caption);
          if (accepted && mounted.current) restore(file);
          else if (accepted && saved?.file === file && saved.unchanged?.()) {
            panel.restoreDetached?.(saved.before);
            transcribed.delete(file);
          }
          return accepted;
        } finally {
          if (mounted.current) setSubmitting(false);
        }
      },
    },
  };
}
