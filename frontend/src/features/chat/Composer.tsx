import { hasEditedCaption, captions } from "@/lib/voiceCaption";
import { useVoiceDraft, type VoicePanel } from "./useVoiceDraft";
import { useDraftEditor } from "./useDraftEditor";
import { DirectSend, TransferPresets } from "./DirectTransfer";
import { useDirectDevices } from "./useDirectDevices";
import { deferredView } from "./deferredView";
import {
  CameraCaptureDialog,
  ScreenshotEditor,
  VoiceCaptureDialog,
} from "./chatViews";
import { useStickerActions } from "./useStickerActions";
import type { AttachmentTransferMode } from "@/lib/types";
import { decodeCodeBlock, encodeCodeBlock } from "@/lib/codeBlock";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  type ReactElement,
  useCallback,
  useId,
  useLayoutEffect,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { ComposerImagePreview } from "./ComposerImagePreview";
import { AnimatePresence, motion } from "framer-motion";
import { useTranslation } from "react-i18next";
import {
  Code2,
  SendHorizontal,
  X,
  CornerUpLeft,
  Paperclip,
  ChevronDown,
  Info,
  Lock,
  LockOpen,
  SlidersHorizontal,
  Zap,
  FolderUp,
  Smile,
  Sticker as StickerIcon,
  Camera,
  Video,
  Mic,
  ImagePlus,
  Images,
  Plus,
  Check,
  Timer,
  Scissors,
  Shield,
  Languages,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { isMacOverlay } from "@/lib/platform";
import {
  applyExternalSelectionText,
  isExternalSelectionEnabled,
  startExternalSelectionMonitor,
  type ExternalSelectionPayload,
  watchExternalSelectionEnabled,
} from "@/lib/externalSelection";
import { cn } from "@/lib/utils";
import { ease, useMotionOK } from "@/lib/motion";
import { ReplyPreview } from "./ReplyPreview";
import type { ChatMessage } from "@/store/chat";
import { clipboardFiles } from "./clipboardFiles";
import { useSettings } from "@/store/settings";
import { ariaShortcut, formatShortcut } from "@/lib/screenshotShortcuts";
import {
  AttachmentBatchError,
  removeHandedOffFiles,
} from "./attachments/attachmentBatch";
const StickerPicker = deferredView(
  async () => (await import("./StickerPicker")).StickerPicker,
);

// Each entry point needs its own trigger for positioning and Escape focus.
function ComposerMenu({
  trigger,
  children,
}: {
  trigger: ReactElement;
  children: (close: () => void) => ReactElement;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>{trigger}</PopoverTrigger>
      {children(() => setOpen(false))}
    </Popover>
  );
}

const expiryOptions = [
  [null, "composer.keep"],
  [60_000, "composer.oneMinute"],
  [300_000, "composer.fiveMinutes"],
  [3_600_000, "composer.oneHour"],
  [86_400_000, "composer.oneDay"],
] as const;

const CODE_LANGUAGES = [
  "javascript",
  "typescript",
  "python",
  "rust",
  "go",
  "java",
  "c",
  "cpp",
  "csharp",
  "json",
  "html",
  "css",
  "sql",
  "bash",
  "yaml",
  "markdown",
];

// A small curated palette — enough for everyday chat without pulling in a heavy emoji library.
const EMOJIS = [
  "😀",
  "😂",
  "🙂",
  "😉",
  "😍",
  "😎",
  "🤔",
  "😅",
  "😭",
  "😡",
  "👍",
  "👎",
  "🙏",
  "👏",
  "🙌",
  "💪",
  "👀",
  "👋",
  "🤝",
  "🤙",
  "🔥",
  "🎉",
  "✨",
  "⭐",
  "❤️",
  "💯",
  "✅",
  "❌",
  "🚀",
  "💡",
  "☕",
  "🍻",
  "🥳",
  "🤯",
  "🙈",
  "😴",
  "🎯",
  "📎",
  "💀",
  "🤗",
];

type PanelMotion = { pointer: boolean; reduced: boolean };
const panelVariants = {
  hidden: ({ pointer, reduced }: PanelMotion) => ({
    opacity: pointer ? 0 : 1,
    transform: reduced
      ? "none"
      : pointer
        ? "translateY(4px) scale(1)"
        : "translateY(0px) scale(1)",
    transition: { duration: pointer ? (reduced ? 0.08 : 0.1) : 0, ease },
  }),
  visible: ({ pointer, reduced }: PanelMotion) => ({
    opacity: 1,
    transform: reduced ? "none" : "translateY(0px) scale(1)",
    transition: { duration: pointer ? (reduced ? 0.08 : 0.14) : 0, ease },
  }),
};

type SelectionActionMode = "translate" | "polish" | "fix" | "explain";

function selectionActionPreview(mode: SelectionActionMode, input: string) {
  const text = input.trim();
  if (!text) return "";
  if (mode === "translate") return text;
  if (mode === "polish")
    return text.replace(/\s+/g, " ").replace(/\s*([,.!?;:])\s*/g, "$1 ");
  if (mode === "fix")
    return text.replace(
      /[，；：。！？]/g,
      (char) =>
        ({ "，": ",", "；": ";", "：": ":", "。": ".", "！": "!", "？": "?" })[
          char
        ] ?? char,
    );
  return `Explanation:\n${text}`;
}

function textareaSelectionAnchor(
  textarea: HTMLTextAreaElement,
  offset: number,
): { x: number; y: number } | null {
  const rect = textarea.getBoundingClientRect();
  if (!rect.width || !rect.height) return null;
  const value = textarea.value;
  const cursor = Math.max(0, Math.min(offset, value.length));
  const style = window.getComputedStyle(textarea);
  const mirror = document.createElement("div");
  const marker = document.createElement("span");
  marker.textContent = "\u200b";
  mirror.style.position = "fixed";
  mirror.style.left = `${rect.left}px`;
  mirror.style.top = `${rect.top}px`;
  mirror.style.width = `${rect.width}px`;
  mirror.style.height = `${rect.height}px`;
  mirror.style.boxSizing = "border-box";
  mirror.style.overflow = "hidden";
  mirror.style.visibility = "hidden";
  mirror.style.whiteSpace = "pre-wrap";
  mirror.style.wordBreak = "break-word";
  mirror.style.font = style.font;
  mirror.style.letterSpacing = style.letterSpacing;
  mirror.style.lineHeight = style.lineHeight;
  mirror.style.padding = style.padding;
  mirror.style.border = style.border;
  mirror.style.textIndent = style.textIndent;
  mirror.style.textTransform = style.textTransform;
  mirror.style.tabSize = style.tabSize;
  mirror.textContent = value.slice(0, cursor);
  mirror.append(marker);
  document.body.append(mirror);
  mirror.scrollTop = textarea.scrollTop;
  mirror.scrollLeft = textarea.scrollLeft;
  const markerRect = marker.getBoundingClientRect();
  mirror.remove();
  return { x: markerRect.left, y: markerRect.top };
}

export function Composer({
  onSend,
  admissionPending = false,
  initialDraft = "",
  initialProtection,
  acceptedClear,
  protectionReset,
  onAttachmentDraftChange,
  onProtectionChange,
  onDraftChange,
  onAttach,
  allowPlainTransfer,
  directRecipient,
  onCamera,
  onVoice,
  voicePanel,
  onAttachDirectory,
  onPasteFiles,
  onScreenshot,
  screenshotAvailable = true,
  stagedScreenshot,
  captureActive = !!stagedScreenshot,
  onCaptureConsumed,
  placeholder,
  replyTo,
  replyAuthorName,
  onCancelReply,
  mentionNames,
  myName,
  prefill,
  onSendSticker,
  onImage,
  onPhotoLibrary,
  expiryDurationMs = null,
  onExpiryDurationChange,
}: {
  onSend: (
    text: string,
    protection?: import("@/lib/types").MessageProtection,
  ) => boolean | Promise<boolean>;
  /** A conversation-scoped durable admission may outlive this keyed composer. */
  admissionPending?: boolean;
  onAttachmentDraftChange?: (count: number, edited?: boolean) => void;
  protectionReset?: { n: number; applyIf: () => boolean };
  acceptedClear?: { n: number; applyIf: () => boolean };
  initialDraft?: string;
  initialProtection?: import("@/lib/types").MessageProtection;
  onProtectionChange?: (
    protection: import("@/lib/types").MessageProtection | undefined,
  ) => void;
  onDraftChange?: (text: string) => void;
  onCamera?: () => void;
  voicePanel?: VoicePanel;
  onVoice?: () => void;
  onAttach?: (mode?: AttachmentTransferMode) => void;
  allowPlainTransfer?: boolean;
  directRecipient?: { owner: string; account: string; name: string };
  onAttachDirectory?: (mode?: AttachmentTransferMode) => void;
  /** Send copied files after the user presses Enter or Send. */
  onPasteFiles?: (files: File[]) => Promise<void>;
  /** Capture and edit a screenshot (hideWindow = hide the app first). */
  onScreenshot?: (hideWindow: boolean) => void;
  screenshotAvailable?: boolean;
  /** A confirmed screenshot joins copied files and waits for explicit Send. */
  stagedScreenshot?: File | null;
  captureActive?: boolean;
  onCaptureConsumed?: (file: File) => void;
  placeholder: string;
  replyTo?: ChatMessage | null;
  replyAuthorName?: string;
  onCancelReply?: () => void;
  mentionNames: string[];
  /** The current user's display name — excluded from mention suggestions (can't @ yourself). */
  myName?: string;
  /** Drop text into the composer from outside (WeChat-style "re-edit" of a recalled
   * message). `n` is a bump counter so the same text can be re-applied. */
  prefill?: { text: string; n: number; applyIf?: () => boolean } | null;
  /** Send a bundled sticker (by id, with its emoji fallback) as its own message. */
  onSendSticker?: (
    stickerId: string,
    fallback: string,
    saved?: import("@/lib/personalStickers").Saved,
  ) => void;
  /** Pick + send an image/video via the NATIVE file dialog (reliable in the webview;
   * a JS `<input type=file>` is flaky in WKWebView). Paste/screenshot still use bytes. */
  onImage?: () => void;
  onPhotoLibrary?: () => void;
  expiryDurationMs?: number | null;
  onExpiryDurationChange?: (durationMs: number | null) => void;
}) {
  const { t } = useTranslation();
  const screenshotBindings = useSettings((s) => s.screenshotShortcuts);
  const globalScreenshotActive = useSettings(
    (s) => s.screenshotRegistration.global_active,
  );
  const screenshotScope = t(
    globalScreenshotActive
      ? "screenshot.shortcuts.scopeGlobal"
      : "screenshot.shortcuts.scopeApp",
  );
  const captureHint = (label: string, binding: string | null) =>
    [label, formatShortcut(binding), binding ? screenshotScope : ""]
      .filter(Boolean)
      .join(" · ");
  const motionOK = useMotionOK();
  const [text, setText] = useState(initialDraft);
  const codeBlock = useMemo(() => decodeCodeBlock(text), [text]);
  const [protection, setProtection] = useState<
    import("@/lib/types").MessageProtection | undefined
  >(initialProtection);
  const [sendRejected, setSendRejected] = useState(false);
  const [screenshotMenuOpen, setScreenshotMenuOpen] = useState(false);

  const [mediaMenu, setMediaMenu] = useState<"camera" | "files" | null>(null);
  const [showTools, setShowTools] = useState(false);
  const [pendingSend, setPendingSend] = useState<"text" | "files" | null>(null);
  const queuing = pendingSend === "text";
  const sendingFiles = pendingSend === "files";
  const sendPendingRef = useRef(false);
  const sendEpoch = useRef(0);
  const draftRevision = useRef(0);
  useEffect(
    () => () => {
      sendEpoch.current += 1;
    },
    [],
  );
  const setDraftText = (next: string) => {
    draftRevision.current += 1;
    setText(next);
  };
  // Durable acceptance may settle after this keyed composer remounts. The
  // owning draft revision decides whether this is still the accepted draft.
  useEffect(() => {
    if (!acceptedClear?.applyIf()) return;
    setDraftText("");
    setProtection(undefined);
    setSendRejected(false);
    // The owner has already cleared its exact accepted revision.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [acceptedClear?.n]);
  useEffect(() => {
    if (protectionReset?.applyIf()) setProtection(undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [protectionReset?.n]);
  const [pendingFiles, setPendingFiles] = useState<File[]>([]);
  const attachmentEditRevision = useRef(0);
  const observedAttachmentRevision = useRef(0);
  useEffect(() => {
    onAttachmentDraftChange?.(
      pendingFiles.length,
      attachmentEditRevision.current !== observedAttachmentRevision.current,
    );
    observedAttachmentRevision.current = attachmentEditRevision.current;
    // Explicit edits invalidate captured policy; transferred-prefix retirement does not.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingFiles]);
  const hasCaptures = useRef(false);
  const screenshotFiles = useRef(new WeakSet<File>());
  useEffect(() => {
    if (!captureActive) {
      if (hasCaptures.current) {
        const stale = screenshotFiles.current;
        attachmentEditRevision.current++;
        setPendingFiles((files) => files.filter((file) => !stale.has(file)));
        screenshotFiles.current = new WeakSet();
        hasCaptures.current = false;
      }
      return;
    }
    if (!stagedScreenshot || screenshotFiles.current.has(stagedScreenshot))
      return;
    hasCaptures.current = true;
    screenshotFiles.current.add(stagedScreenshot);
    attachmentEditRevision.current++;
    setPendingFiles((files) => [...files, stagedScreenshot]);
    onCaptureConsumed?.(stagedScreenshot);
    ref.current?.focus();
  }, [captureActive, stagedScreenshot, onCaptureConsumed]);
  const ref = useRef<HTMLTextAreaElement>(null);
  const [expressionTab, setExpressionTab] = useState<
    "emoji" | "stickers" | null
  >(null);
  const [stickerPack, setStickerPack] = useState<string | null>(null);
  const stickerNotice = useStickerActions(
    useCallback((id: string) => {
      setStickerPack(id);
      setExpressionTab("stickers");
    }, []),
  );
  const [panelPointerMotion, setPanelPointerMotion] = useState(false);
  const panelMotion = { pointer: panelPointerMotion, reduced: !motionOK };

  // Apply an external prefill (re-edit): replace the draft and focus, caret at the end.
  // Keyed on the bump counter so re-editing the same text twice still re-applies.
  useEffect(() => {
    if (!prefill || (prefill.applyIf && !prefill.applyIf())) return;
    setDraftText(prefill.text);
    onDraftChange?.(prefill.text);
    if (!prefill.text) return;
    queueMicrotask(() => {
      const el = ref.current;
      if (el) {
        el.focus();
        el.setSelectionRange(prefill.text.length, prefill.text.length);
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefill?.n]);
  const [mentionQuery, setMentionQuery] = useState<string | null>(null);
  const composerRef = useRef<HTMLDivElement>(null);
  const [selectionPanelOpen, setSelectionPanelOpen] = useState(false);
  const [selectionMode, setSelectionMode] =
    useState<SelectionActionMode>("translate");
  const [selectionDraft, setSelectionDraft] = useState("");
  const [selectionSource, setSelectionSource] = useState<"local" | "external">(
    "local",
  );
  const [externalSelectionEnabled, setExternalSelectionEnabled] = useState(
    isExternalSelectionEnabled(),
  );
  const [externalSelection, setExternalSelection] =
    useState<ExternalSelectionPayload | null>(null);
  const [externalApplyPending, setExternalApplyPending] = useState(false);
  const [selectionAction, setSelectionAction] = useState<{
    visible: boolean;
    x: number;
    y: number;
    start: number;
    end: number;
    text: string;
  }>({ visible: false, x: 0, y: 0, start: 0, end: 0, text: "" });

  const keyboardFocusTarget = useRef<string | null>(null);
  useLayoutEffect(() => {
    const selector = keyboardFocusTarget.current;
    keyboardFocusTarget.current = null;
    if (selector) document.querySelector<HTMLButtonElement>(selector)?.focus();
  }, [expressionTab, showTools]);

  // Dismiss the expression / screenshot panels on an outside click or Escape — they're
  // plain popovers, so without this they'd only close by clicking their button again. Panels
  // AND their toggle buttons carry `data-composer-popover`, so a click on a toggle is ignored
  // here and left to the button's own handler (no close-then-reopen fight).
  useEffect(() => {
    if (!expressionTab) return;
    const close = () => {
      setExpressionTab(null);
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!(e.target as Element | null)?.closest("[data-composer-popover]")) {
        setPanelPointerMotion(true);
        close();
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.isComposing) return;
      const focusedPanel = (document.activeElement as Element | null)?.closest(
        "#composer-expression-panel",
      );
      const returnTo = focusedPanel
        ? document.querySelector<HTMLButtonElement>(
            '[data-testid="composer-emoji"]',
          )
        : null;
      setPanelPointerMotion(false);
      close();
      if (returnTo) queueMicrotask(() => returnTo.focus());
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKey);
    };
  }, [expressionTab]);

  const insertEmoji = (emoji: string) => {
    const el = ref.current;
    const caret = el?.selectionStart ?? text.length;
    const next = text.slice(0, caret) + emoji + text.slice(caret);
    setDraftText(next);
    onDraftChange?.(next);
    setPanelPointerMotion(false);
    setExpressionTab(null);

    queueMicrotask(() => {
      el?.focus();
      const pos = caret + emoji.length;
      el?.setSelectionRange(pos, pos);
    });
  };

  const suggestions = useMemo(() => {
    if (mentionQuery === null) return [];
    const q = mentionQuery.toLowerCase();
    return mentionNames
      .filter((n) => n && n.toLowerCase().startsWith(q) && n !== myName)
      .slice(0, 6);
  }, [mentionQuery, mentionNames, myName]);

  const detectMention = (value: string, caret: number) => {
    const before = value.slice(0, caret);
    const m = before.match(/@([\p{L}\p{N}_-]*)$/u);
    setMentionQuery(m ? m[1] : null);
  };

  const applyMention = (name: string) => {
    const el = ref.current;
    if (!el) return;
    const caret = el.selectionStart ?? text.length;
    const before = text
      .slice(0, caret)
      .replace(/@([\p{L}\p{N}_-]*)$/u, `@${name} `);
    const next = before + text.slice(caret);
    setDraftText(next);
    onDraftChange?.(next);
    setMentionQuery(null);
    queueMicrotask(() => el.focus());
  };

  const voiceBlocked = !!(
    protection ||
    pendingSend ||
    admissionPending ||
    codeBlock
  );
  const voice = useVoiceDraft(
    voicePanel,
    onVoice,
    ref,
    text,
    draftRevision,
    (next) => {
      setDraftText(next);
      onDraftChange?.(next);
      setMentionQuery(null);
      setSendRejected(false);
    },
    voiceBlocked,
  );
  const voiceHint =
    voiceBlocked && !protection
      ? t("voiceCapture.blocked")
      : protection
        ? t("protectedMessage.unsupported")
        : voice.shortcut
          ? [
              t("voiceCapture.hold") + " " + formatShortcut(voice.shortcut),
              voice.audioOnly && t("voiceCapture.only"),
            ]
              .filter(Boolean)
              .join(" · ")
          : undefined;
  const voiceOpen = !!voicePanel && !voice.review;
  const draft = useDraftEditor({
    editor: ref,
    revision: draftRevision,
    text,
    enabled:
      !codeBlock &&
      !protection &&
      !pendingSend &&
      !admissionPending &&
      expiryDurationMs == null &&
      !voiceOpen &&
      !suggestions.length,
    change(next) {
      setSendRejected(false);
      setMentionQuery(null);
      setDraftText(next);
      onDraftChange?.(next);
    },
  });

  const send = () => {
    if (draft.waiting || voice.confirming) return;
    if (sendPendingRef.current || admissionPending) return;
    const epoch = sendEpoch.current;
    const active = () => sendEpoch.current === epoch;
    const pending = (kind: "text" | "files") => {
      sendPendingRef.current = true;
      setPendingSend(kind);
    };
    const release = () => {
      if (!active()) return;
      sendPendingRef.current = false;
      setPendingSend(null);
    };
    if (pendingFiles.length && !voice.review) {
      if (!onPasteFiles) return;
      pending("files");
      const submitFiles = async () => onPasteFiles(pendingFiles);
      void submitFiles()
        .then(
          () => {
            if (!active()) return;
            setPendingFiles((current) =>
              removeHandedOffFiles(current, pendingFiles, pendingFiles.length),
            );
            setSendRejected(false);
          },
          (error: unknown) => {
            if (!active()) return;
            if (error instanceof AttachmentBatchError) {
              setPendingFiles((current) =>
                removeHandedOffFiles(
                  current,
                  pendingFiles,
                  error.handedOffCount,
                ),
              );
            }
            setSendRejected(true);
          },
        )
        .finally(release);
      return;
    }
    const candidate = text.trim();
    if (!candidate || (codeBlock && !codeBlock.code.trim())) return;
    const revision = draftRevision.current;
    const current = () => active() && draftRevision.current === revision;
    const rejected = () => {
      if (current()) setSendRejected(true);
    };
    // Acceptance can clear the draft before the promise resolves.
    const sendingTranscript = voice.review && voice.isTranscript(voice.review);
    const finish = (accepted: boolean) => {
      if (!current()) return;
      if (!accepted) {
        rejected();
        return;
      }
      // Text-only review closes after acceptance. A separate attachment choice or edit stays on its take.
      if (
        voice.review &&
        sendingTranscript &&
        !captions.get(voice.review)?.attached &&
        !hasEditedCaption(voice.review)
      )
        voicePanel?.onCancel();
      setSendRejected(false);
      setProtection(undefined);
      onProtectionChange?.(undefined);
      setDraftText("");
      onDraftChange?.("");
      setMentionQuery(null);
      if (ref.current) ref.current.style.height = "auto";
    };
    const admit = (): void | Promise<void> => {
      try {
        const acceptance = protection
          ? onSend(candidate, protection)
          : onSend(candidate);
        if (typeof acceptance === "boolean") {
          finish(acceptance);
          return;
        }
        pending("text");
        return acceptance.then(finish, rejected);
      } catch {
        rejected();
      }
    };
    const admission = admit();
    if (admission) void admission.finally(release);
  };

  const wasRecording = useRef(false);
  useEffect(() => {
    if (
      wasRecording.current &&
      !voiceOpen &&
      document.activeElement === document.body
    )
      ref.current?.focus();
    wasRecording.current = !!voiceOpen;
  }, [voiceOpen]);

  const onKeyDown = (e: React.KeyboardEvent | KeyboardEvent) => {
    // Enter confirms an IME candidate in many writing systems. Let the input method
    // finish composition before interpreting Enter as a send shortcut. WebKit
    // can emit compositionend first, so its confirming keydown needs the 229 fallback.
    const nativeEvent = "nativeEvent" in e ? e.nativeEvent : e;
    if (nativeEvent.isComposing || nativeEvent.keyCode === 229) return;
    if (codeBlock) return;
    if ((nativeEvent.repeat || voice.confirming) && e.key === "Enter") {
      e.preventDefault();
      return;
    }
    if (voice.start(nativeEvent)) return;
    if (draft.keyDown(e)) return;
    if (voice.undo(nativeEvent)) {
      e.preventDefault();
      return;
    }
    if (suggestions.length > 0 && e.key === "Enter") {
      e.preventDefault();
      applyMention(suggestions[0]);
      return;
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  };

  useEffect(() => {
    // Native capture/window transitions can leave focus on the page background.
    // Keep Enter available for staged screenshots without taking keyboard control
    // from other inputs, buttons or modal dialogs.
    if (
      voiceOpen ||
      !pendingFiles.some((file) => screenshotFiles.current.has(file))
    )
      return;
    const keyboard = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.key !== "Enter" ||
        event.shiftKey ||
        voice.review ||
        event.target !== document.body ||
        document.querySelector(
          '[role="dialog"][aria-modal="true"], dialog[open]',
        )
      )
        return;
      onKeyDown(event);
    };
    document.addEventListener("keydown", keyboard);
    return () => document.removeEventListener("keydown", keyboard);
  });

  // Stage copied files (including screenshots) for the normal Enter/Send shortcut.
  // Desktop clipboards often include the filename as text too; consume that only when
  // actual file bytes are present. Ordinary text paste still uses the browser default.
  const onPaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    if (codeBlock || !onPasteFiles) return;
    const files = clipboardFiles(e.clipboardData);
    if (!files.length) return;
    e.preventDefault();
    draftRevision.current += 1;
    attachmentEditRevision.current++;
    setPendingFiles((current) => [...current, ...files]);
    setSendRejected(false);
  };

  const codeToggleDisabled =
    queuing || admissionPending || pendingFiles.length > 0;
  const toggleCodeMode = () => {
    const next = codeBlock ? codeBlock.code : encodeCodeBlock(text);
    setDraftText(next);
    onDraftChange?.(next);
    setMentionQuery(null);
    setExpressionTab(null);
    setShowTools(false);
    setScreenshotMenuOpen(false);
    setMediaMenu(null);

    setPanelPointerMotion(false);
    if (ref.current) {
      ref.current.style.height = "auto";
      ref.current.focus();
    }
  };

  const onInput = (e: React.FormEvent<HTMLTextAreaElement>) => {
    const el = e.currentTarget;
    setSendRejected(false);
    const next = codeBlock
      ? encodeCodeBlock(el.value, codeBlock.language)
      : el.value;
    setDraftText(next);
    onDraftChange?.(next);
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, codeBlock ? 256 : 160)}px`;
    if (!codeBlock)
      detectMention(el.value, el.selectionStart ?? el.value.length);
  };

  const updateSelectionAction = useCallback(() => {
    const textarea = ref.current;
    const root = composerRef.current;
    if (!textarea || !root || codeBlock) return;
    const start = textarea.selectionStart ?? 0;
    const end = textarea.selectionEnd ?? 0;
    if (start === end) {
      if (!selectionPanelOpen)
        setSelectionAction((value) =>
          value.visible ? { ...value, visible: false } : value,
        );
      return;
    }
    const anchor = textareaSelectionAnchor(textarea, end);
    if (!anchor) return;
    const rootRect = root.getBoundingClientRect();
    const nextText = textarea.value.slice(start, end);
    const right = rootRect.width - 36;
    let x = Math.max(6, Math.min(anchor.x - rootRect.left + 8, right));
    let y = anchor.y - rootRect.top - 30;
    if (y < 4) y = anchor.y - rootRect.top + 24;
    if (!Number.isFinite(x)) x = 6;
    if (!Number.isFinite(y)) y = 4;
    setSelectionAction({
      visible: true,
      x,
      y,
      start,
      end,
      text: nextText,
    });
    if (!selectionPanelOpen) setSelectionDraft(nextText);
  }, [codeBlock, selectionPanelOpen]);

  useEffect(() => {
    const update = () => {
      if (document.activeElement !== ref.current && !selectionPanelOpen) return;
      updateSelectionAction();
    };
    document.addEventListener("selectionchange", update);
    window.addEventListener("resize", update);
    return () => {
      document.removeEventListener("selectionchange", update);
      window.removeEventListener("resize", update);
    };
  }, [selectionPanelOpen, updateSelectionAction]);

  const actionResult = useMemo(
    () => selectionActionPreview(selectionMode, selectionDraft),
    [selectionMode, selectionDraft],
  );
  useEffect(
    () => watchExternalSelectionEnabled(setExternalSelectionEnabled),
    [],
  );

  useEffect(() => {
    if (!externalSelectionEnabled) {
      setExternalSelection(null);
      if (selectionSource === "external") setSelectionPanelOpen(false);
      return;
    }
    let active = true;
    let stop: (() => void) | undefined;
    void startExternalSelectionMonitor(
      (payload) => {
        if (!active) return;
        if (
          payload.active &&
          payload.text &&
          !payload.bundleId.toLowerCase().includes("mesh-talk")
        ) {
          setExternalSelection(payload);
        } else {
          setExternalSelection((value) =>
            selectionSource === "external" ? value : null,
          );
        }
      },
      (payload) => {
        if (!active || !payload.text) return;
        setExternalSelection(payload);
        setSelectionSource("external");
        setSelectionDraft(payload.text);
        setSelectionPanelOpen(true);
      },
    ).then((cleanup) => {
      if (active) stop = cleanup;
      else cleanup();
    });
    return () => {
      active = false;
      stop?.();
    };
  }, [externalSelectionEnabled, selectionSource]);

  const renderExpiryMenu = (close: () => void) => (
    <PopoverContent side="top" align="start">
      <fieldset className="grid" disabled={queuing || admissionPending}>
        <legend className="sr-only">{t("composer.expireAfterSend")}</legend>
        {expiryOptions.map(([duration, key]) => (
          <button
            type="button"
            key={key}
            aria-pressed={expiryDurationMs === duration}
            className="flex items-center justify-between gap-3 rounded-md px-3 py-2 text-left text-sm hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => {
              if (sendPendingRef.current || admissionPending) return;
              onExpiryDurationChange?.(duration);
              close();
              ref.current?.focus();
            }}
          >
            {t(key)}
            {expiryDurationMs === duration && (
              <Check aria-hidden="true" className="h-4 w-4 text-signal" />
            )}
          </button>
        ))}
      </fieldset>
    </PopoverContent>
  );

  const renderProtectionMenu = (close: () => void) => (
    <PopoverContent className="w-56 p-1" side="top" align="end">
      <div role="group" aria-label={t("protectedMessage.label")}>
        {(["normal", "click", "authenticate"] as const).map((mode) => (
          <button
            key={mode}
            type="button"
            aria-pressed={(protection ?? "normal") === mode}
            data-testid={`composer-protection-${mode}`}
            disabled={queuing || admissionPending}
            onClick={() => {
              if (sendPendingRef.current || admissionPending) return;
              setProtection(mode === "normal" ? undefined : mode);
              onProtectionChange?.(mode === "normal" ? undefined : mode);
              close();
              ref.current?.focus();
            }}
            className="flex w-full items-center justify-between rounded-md px-3 py-2 text-left text-sm hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
          >
            {t(
              mode === "normal"
                ? "protectedMessage.normal"
                : mode === "click"
                  ? "protectedMessage.open"
                  : "protectedMessage.modeVerify",
            )}
            {(protection ?? "normal") === mode && (
              <Shield aria-hidden="true" className="h-3.5 w-3.5 text-signal" />
            )}
          </button>
        ))}
      </div>
    </PopoverContent>
  );

  const expiryLabel = expiryOptions.find(
    ([duration]) => duration === expiryDurationMs,
  )?.[1];
  const composer = (
    <div
      hidden={voiceOpen}
      data-testid="composer"
      className="composer-dock border-t bg-[hsl(var(--composer-surface))] px-4 pb-3 pt-3"
    >
      {(protection || (onExpiryDurationChange && expiryDurationMs != null)) && (
        <div className="mx-auto mb-1 flex max-w-[820px] flex-wrap items-center gap-x-3">
          {onExpiryDurationChange && expiryDurationMs != null && (
            <ComposerMenu
              trigger={
                <button
                  type="button"
                  disabled={queuing || admissionPending}
                  className="inline-flex items-center gap-1.5 rounded-md px-1 py-1 text-xs hover:bg-accent"
                >
                  <Timer className="h-3.5 w-3.5" />
                  {t("composer.expireAfterSend")} ·{" "}
                  {expiryLabel
                    ? t(expiryLabel)
                    : `${expiryDurationMs / 1000} s`}
                </button>
              }
            >
              {renderExpiryMenu}
            </ComposerMenu>
          )}
          {protection && (
            <div className="flex items-center gap-1 text-xs">
              <ComposerMenu
                trigger={
                  <button
                    type="button"
                    className="inline-flex items-center gap-1.5 rounded-md px-1 py-1 hover:bg-accent"
                    disabled={queuing || admissionPending}
                  >
                    <Shield className="h-3.5 w-3.5 shrink-0 text-signal" />
                    <span>
                      {t(
                        protection === "click"
                          ? "protectedMessage.open"
                          : "protectedMessage.modeVerify",
                      )}{" "}
                      · {t("protectedMessage.textOnly")}
                    </span>
                  </button>
                }
              >
                {renderProtectionMenu}
              </ComposerMenu>
              <button
                type="button"
                aria-label={t("protectedMessage.normal")}
                disabled={queuing || admissionPending}
                onClick={() => {
                  setProtection(undefined);
                  onProtectionChange?.(undefined);
                  ref.current?.focus();
                }}
                className="rounded p-1 hover:bg-accent"
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          )}
        </div>
      )}
      {replyTo && (
        <div
          data-testid="composer-reply-banner"
          className="mx-auto mb-2 flex max-w-[820px] items-center gap-2 rounded-md bg-muted px-3 py-1.5 text-[13px]"
        >
          <CornerUpLeft className="h-3.5 w-3.5 shrink-0 text-signal" />
          <span className="min-w-0 flex-1">
            <span className="mb-0.5 block text-xs text-muted-foreground">
              {t("composer.replyingTo")}
            </span>
            <ReplyPreview message={replyTo} authorName={replyAuthorName} />
          </span>
          <button
            onClick={onCancelReply}
            type="button"
            aria-label={t("composer.cancelReply")}
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {pendingFiles.length > 0 && (
        <div
          data-testid="composer-pending-files"
          className="mx-auto mb-2 flex max-w-[820px] flex-wrap gap-2"
        >
          {pendingFiles.map((file, index) => (
            <span
              key={`${file.name}-${index}`}
              className="flex max-w-full items-center gap-1 rounded-md bg-muted px-2 py-1 text-xs"
            >
              {file.type.startsWith("image/") ? (
                <ComposerImagePreview file={file} />
              ) : file.type.startsWith("video/") ? (
                <Video
                  className="size-4 shrink-0"
                  aria-hidden="true"
                  data-testid="composer-pending-video"
                />
              ) : (
                <Paperclip className="h-3.5 w-3.5 shrink-0" />
              )}
              <span className="truncate" title={file.name}>
                {file.name}
              </span>
              <button
                type="button"
                disabled={sendingFiles}
                aria-label={`${t("common.dismiss")} ${file.name}`}
                onClick={() => {
                  attachmentEditRevision.current++;
                  setPendingFiles((files) =>
                    files.filter((_, i) => i !== index),
                  );
                }}
                className="rounded p-1 hover:bg-accent"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          ))}
        </div>
      )}

      <div ref={composerRef} className="relative mx-auto max-w-[820px]">
        {stickerNotice && (
          <div
            role="status"
            className="pointer-events-none fixed bottom-24 left-1/2 z-[80] -translate-x-1/2 rounded-lg bg-foreground px-3 py-2 text-sm text-background shadow-lg"
          >
            {stickerNotice}
          </div>
        )}
        {suggestions.length > 0 && (
          <div
            data-testid="mention-popover"
            className="absolute bottom-full left-0 mb-2 w-56 overflow-hidden rounded-lg border bg-popover shadow-elevation"
          >
            {suggestions.map((n) => (
              <button
                key={n}
                data-testid={`mention-option-${n}`}
                onClick={() => applyMention(n)}
                className="block w-full px-3 py-2 text-left text-sm hover:bg-accent"
              >
                <span className="font-medium text-mention">@</span>
                {n}
              </button>
            ))}
          </div>
        )}

        <AnimatePresence custom={panelMotion}>
          {expressionTab && (
            <motion.div
              id="composer-expression-panel"
              data-testid="expression-picker"
              data-composer-popover=""
              custom={panelMotion}
              variants={panelVariants}
              initial="hidden"
              animate="visible"
              exit="hidden"
              style={{ transformOrigin: "left bottom" }}
              className="absolute bottom-full left-0 mb-2 flex max-h-80 w-80 max-w-full flex-col overflow-hidden rounded-lg border bg-popover shadow-elevation"
            >
              <div
                className="flex shrink-0 gap-1 border-b px-2 pt-2"
                role="tablist"
                aria-label={`${t("composer.emoji")} / ${t("composer.stickers")}`}
              >
                <button
                  type="button"
                  role="tab"
                  id="composer-emoji-tab"
                  data-testid="composer-emoji-tab"
                  aria-selected={expressionTab === "emoji"}
                  tabIndex={expressionTab === "emoji" ? 0 : -1}
                  aria-controls="composer-emoji-panel"
                  onClick={() => setExpressionTab("emoji")}
                  onKeyDown={(event) => {
                    if (
                      ["ArrowLeft", "ArrowRight"].includes(event.key) &&
                      onSendSticker
                    ) {
                      event.preventDefault();
                      setExpressionTab("stickers");
                      document.getElementById("composer-sticker-tab")?.focus();
                    }
                  }}
                  className={cn(
                    "flex min-h-9 items-center gap-2 border-b-2 px-3 text-xs font-medium focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    expressionTab === "emoji"
                      ? "border-signal text-foreground"
                      : "border-transparent text-muted-foreground hover:text-foreground",
                  )}
                >
                  <Smile className="h-4 w-4" />
                  {t("composer.emoji")}
                </button>
                {onSendSticker && (
                  <button
                    type="button"
                    role="tab"
                    id="composer-sticker-tab"
                    {...StickerPicker.intent}
                    data-testid="composer-stickers"
                    aria-selected={expressionTab === "stickers"}
                    tabIndex={expressionTab === "stickers" ? 0 : -1}
                    aria-controls="composer-sticker-panel"
                    onClick={() => setExpressionTab("stickers")}
                    onKeyDown={(event) => {
                      if (["ArrowLeft", "ArrowRight"].includes(event.key)) {
                        event.preventDefault();
                        setExpressionTab("emoji");
                        document.getElementById("composer-emoji-tab")?.focus();
                      }
                    }}
                    className={cn(
                      "flex min-h-9 items-center gap-2 border-b-2 px-3 text-xs font-medium focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                      expressionTab === "stickers"
                        ? "border-signal text-foreground"
                        : "border-transparent text-muted-foreground hover:text-foreground",
                    )}
                  >
                    <StickerIcon className="h-4 w-4" />
                    {t("composer.stickers")}
                  </button>
                )}
              </div>
              {expressionTab === "emoji" ? (
                <div
                  id="composer-emoji-panel"
                  role="tabpanel"
                  aria-labelledby="composer-emoji-tab"
                  data-testid="emoji-picker"
                  className="overflow-y-auto p-2"
                >
                  <div className="grid grid-cols-10 gap-0.5">
                    {EMOJIS.map((e) => (
                      <button
                        key={e}
                        type="button"
                        data-testid={`emoji-option-${e}`}
                        onClick={() => insertEmoji(e)}
                        className="rounded-md p-1 text-lg leading-none hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                        aria-label={t("composer.insertEmoji", { emoji: e })}
                      >
                        {e}
                      </button>
                    ))}
                  </div>
                </div>
              ) : onSendSticker ? (
                <StickerPicker
                  selected={stickerPack}
                  onSelect={setStickerPack}
                  disabled={!!protection}
                  onSend={(id, fallback, saved) => {
                    if (saved) onSendSticker(id, fallback, saved);
                    else onSendSticker(id, fallback);
                    ref.current?.focus();
                    setPanelPointerMotion(false);
                    setExpressionTab(null);
                  }}
                />
              ) : null}
            </motion.div>
          )}
        </AnimatePresence>

        {/* Secondary tools open above the input when requested. */}
        <div
          className={cn(
            "mb-2 flex flex-wrap items-center gap-1",
            !showTools && "hidden",
          )}
          role="group"
          id="composer-tools"
          aria-label={t("composer.tools")}
        >
          {onScreenshot && (
            <Popover
              open={screenshotMenuOpen}
              onOpenChange={setScreenshotMenuOpen}
            >
              <PopoverTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  {...ScreenshotEditor.intent}
                  data-testid="composer-screenshot"
                  disabled={!screenshotAvailable}
                  title={
                    screenshotAvailable
                      ? captureHint(
                          t("screenshot.trigger"),
                          screenshotBindings.capture,
                        )
                      : t("screenshot.unavailable")
                  }
                  aria-label={t("screenshot.trigger")}
                  className="h-9 w-9 shrink-0 rounded-md text-muted-foreground"
                >
                  <Scissors className="h-4 w-4" />
                </Button>
              </PopoverTrigger>
              <PopoverContent
                align="start"
                className="w-72 p-1.5"
                data-testid="screenshot-menu"
                data-composer-popover=""
              >
                <Button
                  variant="ghost"
                  data-testid="screenshot-now"
                  title={captureHint(
                    t("screenshot.now"),
                    screenshotBindings.capture,
                  )}
                  aria-keyshortcuts={ariaShortcut(screenshotBindings.capture)}
                  className="h-10 w-full justify-start px-3"
                  onClick={() => {
                    setScreenshotMenuOpen(false);
                    setExpressionTab(null);
                    onScreenshot(false);
                  }}
                >
                  <span>{t("screenshot.now")}</span>
                  {screenshotBindings.capture && (
                    <kbd className="ml-auto text-[11px] text-muted-foreground">
                      {formatShortcut(screenshotBindings.capture)}
                    </kbd>
                  )}
                </Button>
                <Button
                  variant="ghost"
                  data-testid="screenshot-hidden"
                  title={captureHint(
                    t("screenshot.hidden"),
                    screenshotBindings.capture_hidden,
                  )}
                  aria-keyshortcuts={ariaShortcut(
                    screenshotBindings.capture_hidden,
                  )}
                  className="h-10 w-full justify-start px-3"
                  onClick={() => {
                    setScreenshotMenuOpen(false);
                    setExpressionTab(null);
                    onScreenshot(true);
                  }}
                >
                  <span>{t("screenshot.hidden")}</span>
                  {screenshotBindings.capture_hidden && (
                    <kbd className="ml-auto text-[11px] text-muted-foreground">
                      {formatShortcut(screenshotBindings.capture_hidden)}
                    </kbd>
                  )}
                </Button>
              </PopoverContent>
            </Popover>
          )}
          {(onImage || onCamera) && (
            <Popover
              open={mediaMenu === "camera"}
              onOpenChange={(open) => setMediaMenu(open ? "camera" : null)}
            >
              <PopoverTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  {...CameraCaptureDialog.intent}
                  data-testid="composer-camera-menu"
                  className="h-9 w-9 shrink-0 text-muted-foreground"
                  title={t("composer.cameraMenu")}
                  aria-label={t("composer.cameraMenu")}
                >
                  <Camera />
                </Button>
              </PopoverTrigger>
              <PopoverContent
                align="start"
                className="w-64"
                data-composer-popover=""
                aria-label={t("composer.cameraMenu")}
              >
                {onImage && (
                  <Button
                    variant="ghost"
                    data-testid="composer-image"
                    className="h-10 w-full justify-start gap-3 px-3"
                    onClick={() => {
                      setMediaMenu(null);
                      onImage();
                    }}
                  >
                    <ImagePlus />
                    {t(
                      protection
                        ? "cameraCapture.choosePhoto"
                        : "cameraCapture.chooseMedia",
                    )}
                  </Button>
                )}
                {isMacOverlay() && onPhotoLibrary && (
                  <Button
                    variant="ghost"
                    data-testid="composer-photo-library"
                    className="h-10 w-full justify-start gap-3 px-3"
                    onClick={() => {
                      setMediaMenu(null);
                      onPhotoLibrary();
                    }}
                  >
                    <Images />
                    {t("cameraCapture.picker.library")}
                  </Button>
                )}
                {onCamera && (
                  <Button
                    variant="ghost"
                    data-testid="composer-camera"
                    className="h-10 w-full justify-start gap-3 px-3"
                    onClick={() => {
                      setMediaMenu(null);
                      onCamera();
                    }}
                  >
                    <Camera />
                    {t("cameraCapture.open")}
                  </Button>
                )}
              </PopoverContent>
            </Popover>
          )}
          {(onScreenshot || onImage || onCamera) && (
            <div
              className="mx-1 h-5 w-px shrink-0 bg-border"
              aria-hidden="true"
            />
          )}
          {(onAttach || onAttachDirectory) && (
            <Popover
              open={mediaMenu === "files"}
              onOpenChange={(open) => setMediaMenu(open ? "files" : null)}
            >
              <PopoverTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  data-testid="composer-attachments"
                  className="h-9 w-9 shrink-0 text-muted-foreground"
                  title={t("composer.attachments")}
                  aria-label={t("composer.attachments")}
                >
                  <Paperclip />
                </Button>
              </PopoverTrigger>
              <PopoverContent
                align="start"
                side="top"
                className="w-74"
                data-composer-popover=""
                aria-label={t("composer.attachments")}
              >
                <AttachmentChoices
                  key={String(
                    mediaMenu === "files" &&
                      !!allowPlainTransfer &&
                      !protection,
                  )}
                  allowPlain={!!allowPlainTransfer && !protection}
                  blocked={!!protection}
                  direct={
                    mediaMenu === "files" &&
                    directRecipient &&
                    !protection &&
                    expiryDurationMs == null
                      ? directRecipient
                      : undefined
                  }
                  file={onAttach}
                  folder={onAttachDirectory}
                  close={() => setMediaMenu(null)}
                />
              </PopoverContent>
            </Popover>
          )}
          <Button
            variant="ghost"
            size="icon"
            {...(onSendSticker ? StickerPicker.intent : {})}
            data-testid="composer-emoji"
            data-composer-popover=""
            className={cn(
              "ml-1 h-9 w-9 shrink-0 rounded-md border-l text-muted-foreground",
              expressionTab && "bg-accent text-foreground",
            )}
            title={`${t("composer.emoji")} / ${t("composer.stickers")}`}
            aria-label={`${t("composer.emoji")} / ${t("composer.stickers")}`}
            aria-expanded={expressionTab !== null}
            aria-controls="composer-expression-panel"
            onClick={(event) => {
              setPanelPointerMotion(event.detail !== 0);

              if (!expressionTab && event.detail === 0)
                keyboardFocusTarget.current = "#composer-emoji-tab";
              setExpressionTab((tab) => (tab ? null : "emoji"));
            }}
          >
            <Smile className="h-4 w-4" />
          </Button>
          {!codeBlock && (
            <Button
              variant="ghost"
              size="icon"
              type="button"
              data-testid="composer-code"
              title={t("codeBlock.compose")}
              aria-label={t("codeBlock.compose")}
              disabled={codeToggleDisabled}
              onClick={toggleCodeMode}
              className="h-9 w-9 shrink-0 text-muted-foreground"
            >
              <Code2 className="h-4 w-4" aria-hidden="true" />
            </Button>
          )}
          <ComposerMenu
            trigger={
              <Button
                type="button"
                variant="ghost"
                size="icon"
                data-testid="composer-protection"
                aria-label={t("protectedMessage.label")}
                title={t("protectedMessage.label")}
                disabled={queuing || admissionPending}
                className={cn(
                  "h-9 w-9 shrink-0 rounded-md",
                  protection
                    ? "text-signal bg-signal/10"
                    : "text-muted-foreground",
                )}
              >
                <Shield className="h-4 w-4" aria-hidden="true" />
              </Button>
            }
          >
            {renderProtectionMenu}
          </ComposerMenu>
          {onExpiryDurationChange && (
            <ComposerMenu
              trigger={
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  data-testid="composer-expiry"
                  aria-label={t("composer.expireAfterSend")}
                  title={t("composer.expireAfterSend")}
                  disabled={queuing || admissionPending}
                  className="h-9 w-9 shrink-0 text-muted-foreground"
                >
                  <Timer className="h-4 w-4" aria-hidden="true" />
                </Button>
              }
            >
              {renderExpiryMenu}
            </ComposerMenu>
          )}
        </div>

        {draft.feedback}
        {codeBlock && (
          <div className="mb-2 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1 font-medium text-foreground">
              <Code2 className="h-3.5 w-3.5" aria-hidden="true" />
              {t("codeBlock.compose")}
            </span>
            <label className="sr-only" htmlFor="composer-code-language">
              {t("codeBlock.language")}
            </label>
            <select
              id="composer-code-language"
              aria-label={t("codeBlock.language")}
              className="max-w-28 rounded border bg-background p-1 text-xs"
              value={codeBlock.language}
              onChange={(event) => {
                const next = encodeCodeBlock(
                  codeBlock.code,
                  event.target.value,
                );
                setDraftText(next);
                onDraftChange?.(next);
              }}
            >
              <option value="">{t("codeBlock.plainText")}</option>
              {!CODE_LANGUAGES.includes(codeBlock.language) &&
                codeBlock.language && (
                  <option value={codeBlock.language}>
                    {codeBlock.language}
                  </option>
                )}
              {CODE_LANGUAGES.map((language) => (
                <option key={language} value={language}>
                  {language}
                </option>
              ))}
            </select>
            <Button
              variant="ghost"
              size="sm"
              type="button"
              data-testid="composer-code-exit"
              disabled={codeToggleDisabled}
              onClick={toggleCodeMode}
              className="h-8 px-2 text-xs"
            >
              {t("codeBlock.exit")}
            </Button>
            <span>{t("codeBlock.hint")}</span>
          </div>
        )}
        <div
          className={cn(
            "relative flex items-end gap-2 rounded-lg border border-input bg-background p-1.5 motion-safe:transition-[border-color,box-shadow] duration-150 focus-within:border-signal focus-within:ring-1 focus-within:ring-signal/20",
            voice.review && "flex-wrap",
          )}
        >
          {selectionAction.visible && (
            <button
              type="button"
              data-testid="composer-selection-action"
              aria-label="Selection actions"
              className="absolute z-20 flex h-8 w-8 items-center justify-center rounded-full border bg-popover text-foreground shadow-elevation hover:bg-accent"
              style={{
                left: selectionAction.x,
                top: selectionAction.y,
              }}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => {
                setSelectionSource("local");
                setSelectionDraft(selectionAction.text);
                setSelectionPanelOpen((open) => !open);
              }}
            >
              <Languages className="h-4 w-4" />
            </button>
          )}
          {!!externalSelection && !selectionAction.visible && (
            <button
              type="button"
              data-testid="composer-external-selection-action"
              aria-label={t("smartAssistant.ariaAction")}
              className="absolute left-2 top-2 z-20 flex h-8 w-8 items-center justify-center rounded-full border bg-popover text-foreground shadow-elevation hover:bg-accent"
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => {
                setSelectionSource("external");
                setSelectionDraft(externalSelection.text);
                setSelectionPanelOpen(true);
              }}
            >
              <Languages className="h-4 w-4" />
            </button>
          )}
          {selectionPanelOpen &&
            (selectionSource === "external"
              ? !!externalSelection
              : selectionAction.visible) && (
              <div
                data-testid="composer-selection-panel"
                className="absolute z-30 w-[min(30rem,calc(100vw-4rem))] rounded-xl border bg-popover p-2 shadow-elevation"
                style={{
                  left:
                    selectionSource === "external"
                      ? 8
                      : Math.max(6, Math.min(selectionAction.x, 320)),
                  top:
                    selectionSource === "external"
                      ? -224
                      : Math.max(40, selectionAction.y + 34),
                }}
              >
                <div className="mb-2 flex items-center gap-1">
                  {(
                    [
                      ["translate", "Translate"],
                      ["polish", "Polish"],
                      ["fix", "Fix"],
                      ["explain", "Explain"],
                    ] as const
                  ).map(([mode, label]) => (
                    <button
                      key={mode}
                      type="button"
                      className={cn(
                        "rounded-md px-2 py-1 text-xs",
                        selectionMode === mode
                          ? "bg-accent text-foreground"
                          : "text-muted-foreground hover:bg-accent",
                      )}
                      onClick={() => setSelectionMode(mode)}
                    >
                      {label}
                    </button>
                  ))}
                  <button
                    type="button"
                    className="ml-auto rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-accent"
                    onClick={() => setSelectionPanelOpen(false)}
                  >
                    {t("common.close")}
                  </button>
                </div>
                <textarea
                  value={selectionDraft}
                  onChange={(event) => setSelectionDraft(event.target.value)}
                  rows={3}
                  className="mb-2 min-h-14 w-full resize-y rounded-md border bg-background px-2 py-1.5 text-sm outline-none"
                />
                <textarea
                  value={actionResult}
                  readOnly
                  rows={3}
                  className="mb-2 min-h-14 w-full resize-y rounded-md border bg-muted/35 px-2 py-1.5 text-sm outline-none"
                />
                <div className="flex justify-end gap-2">
                  <button
                    type="button"
                    className="rounded-md border px-2.5 py-1.5 text-xs hover:bg-accent"
                    onClick={() => setSelectionPanelOpen(false)}
                  >
                    {t("common.cancel")}
                  </button>
                  <button
                    type="button"
                    className="rounded-md bg-signal px-2.5 py-1.5 text-xs text-primary-foreground disabled:opacity-40"
                    disabled={!actionResult || externalApplyPending}
                    onClick={() => {
                      if (selectionSource === "external") {
                        if (!actionResult) return;
                        setExternalApplyPending(true);
                        void applyExternalSelectionText(actionResult)
                          .then(() => {
                            setSelectionPanelOpen(false);
                            setExternalSelection(null);
                          })
                          .finally(() => setExternalApplyPending(false));
                        return;
                      }
                      const textarea = ref.current;
                      if (!textarea) return;
                      textarea.focus();
                      const max = textarea.value.length;
                      const start = Math.max(
                        0,
                        Math.min(selectionAction.start, max),
                      );
                      const end = Math.max(
                        start,
                        Math.min(selectionAction.end, max),
                      );
                      textarea.setRangeText(actionResult, start, end, "end");
                      const next = textarea.value;
                      const encoded =
                        codeBlock && codeBlock.code === text
                          ? encodeCodeBlock(next, codeBlock.language)
                          : next;
                      setDraftText(encoded);
                      onDraftChange?.(encoded);
                      setSelectionPanelOpen(false);
                      setSelectionAction((value) => ({
                        ...value,
                        visible: false,
                      }));
                      if (!codeBlock)
                        detectMention(next, textarea.selectionEnd ?? end);
                    }}
                  >
                    {externalApplyPending ? "Applying…" : "Apply"}
                  </button>
                </div>
              </div>
            )}
          <Button
            variant="ghost"
            size="icon"
            type="button"
            data-testid="composer-more-tools"
            aria-label={t("redesign.addTools")}
            aria-expanded={showTools}
            aria-controls="composer-tools"
            onClick={(event) => {
              if (!showTools && event.detail === 0) {
                keyboardFocusTarget.current =
                  "#composer-tools button:not(:disabled)";
              }
              if (showTools) {
                setPanelPointerMotion(false);
                setExpressionTab(null);
                setScreenshotMenuOpen(false);
                setMediaMenu(null);
              }
              setShowTools((v) => !v);
            }}
            className="h-9 w-9 shrink-0 rounded-lg text-muted-foreground"
          >
            <Plus
              className={cn(
                "h-4 w-4 motion-safe:transition-transform motion-safe:duration-150",
                showTools && "rotate-45",
              )}
            />
          </Button>
          <textarea
            ref={ref}
            rows={codeBlock ? 6 : 1}
            data-testid="composer-input"
            value={codeBlock ? codeBlock.code : text}
            onChange={onInput}
            onSelect={(event) => {
              draft.selectionChanged(event.currentTarget);
              updateSelectionAction();
            }}
            onMouseUp={updateSelectionAction}
            onKeyUp={updateSelectionAction}
            onBlur={() => {
              draft.blur();
              if (!selectionPanelOpen)
                setSelectionAction((value) =>
                  value.visible ? { ...value, visible: false } : value,
                );
            }}
            onKeyDown={onKeyDown}
            onCompositionStart={() => draft.composition(true)}
            onCompositionEnd={() => draft.composition(false)}
            onPaste={onPaste}
            placeholder={codeBlock ? t("codeBlock.placeholder") : placeholder}
            spellCheck={codeBlock ? false : undefined}
            autoCapitalize={codeBlock ? "off" : undefined}
            autoCorrect={codeBlock ? "off" : undefined}
            wrap={codeBlock ? "off" : "soft"}
            aria-label={placeholder}
            title={codeBlock ? t("codeBlock.hint") : t("redesign.keyboardHint")}
            className={cn(
              "min-w-0 flex-1 resize-none bg-transparent px-1 py-1.5 text-[14px] leading-6 outline-none placeholder:text-muted-foreground",
              voice.review && "basis-40",
              codeBlock ? "max-h-64 font-mono whitespace-pre" : "max-h-40",
            )}
          />
          {onVoice && !voice.review && (
            <Button
              variant="ghost"
              size="icon"
              {...VoiceCaptureDialog.intent}
              data-testid="composer-voice"
              aria-disabled={voiceBlocked}
              className="h-9 w-9 shrink-0 text-muted-foreground aria-disabled:opacity-50"
              aria-label={t("voiceCapture.title")}
              aria-description={voiceHint}
              aria-keyshortcuts={
                voiceBlocked ? undefined : ariaShortcut(voice.shortcut)
              }
              title={[t("voiceCapture.title"), voiceHint]
                .filter(Boolean)
                .join(" · ")}
              onClick={voiceBlocked ? undefined : () => voice.start()}
            >
              <Mic />
            </Button>
          )}
          {draft.button}
          <Button
            size={voice.review ? "sm" : "icon"}
            data-testid="composer-send"
            aria-label={t(
              voice.review ? "voiceCapture.sendText" : "composer.send",
            )}
            title={codeBlock ? t("codeBlock.hint") : t("redesign.keyboardHint")}
            className={cn(
              "h-9 shrink-0 rounded-md bg-signal text-primary-foreground",
              voice.review
                ? "ml-auto h-auto min-h-9 max-w-full whitespace-normal [overflow-wrap:anywhere]"
                : "w-9",
            )}
            disabled={
              voice.confirming ||
              draft.waiting ||
              sendingFiles ||
              queuing ||
              admissionPending ||
              (!(codeBlock ? codeBlock.code.trim() : text.trim()) &&
                (!!voice.review || pendingFiles.length === 0))
            }
            onClick={() => {
              send();
              ref.current?.focus();
            }}
          >
            <SendHorizontal className="h-4 w-4" />
            {voice.review && t("voiceCapture.sendText")}
          </Button>
        </div>
        {sendRejected ? (
          <p
            role="alert"
            className="mt-1.5 min-h-4 text-right text-[11px] text-destructive"
          >
            {t("composer.notQueued")}
          </p>
        ) : queuing || admissionPending ? (
          <p
            role="status"
            className="mt-1.5 min-h-4 text-right text-[11px] text-muted-foreground"
          >
            {t("composer.queuing")}
          </p>
        ) : (
          <div aria-hidden="true" className="mt-1.5 h-4" />
        )}
      </div>
    </div>
  );
  return (
    <>
      {voice.panel && (
        <VoiceCaptureDialog
          {...voice.panel}
          cancelLoad={voice.panel.onCancel}
        />
      )}
      {composer}
    </>
  );
}

// This state belongs to one open picker. Dismissal or cancellation must never
// carry a plaintext choice into a later attachment.
function AttachmentChoices({
  allowPlain,
  direct,
  blocked,
  file,
  folder,
  close,
}: {
  allowPlain: boolean;
  direct?: { owner: string; account: string; name: string };
  blocked: boolean;
  file?: (mode?: AttachmentTransferMode) => void;
  folder?: (mode?: AttachmentTransferMode) => void;
  close: () => void;
}) {
  const { t } = useTranslation();
  const [live, setLive] = useState(false);
  const [encrypted, setEncrypted] = useState(true);
  const [expanded, setExpanded] = useState(false);
  const personal = direct && !allowPlain;
  const target = expanded || personal ? direct : undefined;
  const routes = useDirectDevices(target?.owner, target?.account);
  const available = !!routes.devices?.length;
  const showDirect = !!routes.displayDevices?.length;
  const group = useId();
  const SummaryIcon = expanded
    ? SlidersHorizontal
    : encrypted
      ? Lock
      : LockOpen;
  const summary = [
    t("direct.standardShort"),
    t(encrypted ? "direct.encryptedShort" : "direct.plainShort"),
  ].join(" · ");
  return (
    <>
      {allowPlain && !live && (
        <Button
          type="button"
          variant="ghost"
          data-testid="composer-transfer-settings"
          aria-expanded={expanded}
          aria-label={
            expanded
              ? t("direct.settings")
              : t("direct.settings") + " · " + summary
          }
          className={cn(
            "h-auto min-h-10 w-full justify-start whitespace-normal px-3 text-left leading-snug",
            !encrypted && "text-amber-800 dark:text-amber-300",
          )}
          onClick={() => setExpanded(!expanded)}
        >
          <SummaryIcon aria-hidden />
          <span className="min-w-0 flex-1">
            {expanded ? t("direct.settings") : summary}
          </span>
          <ChevronDown
            aria-hidden
            className={expanded ? "rotate-180" : undefined}
          />
        </Button>
      )}
      {expanded && direct && allowPlain && (
        <fieldset aria-busy={!routes.devices} className="min-w-0 px-3 pb-2">
          <legend className="text-xs font-medium text-muted-foreground">
            {t("composer.transferMode")}
          </legend>
          <div className="relative grid grid-cols-2 gap-1">
            {[false, true].map((fast) => {
              const unavailable = fast && !available;
              return (
                <label
                  key={String(fast)}
                  className={cn(
                    "group flex items-center gap-2 rounded-md py-2 text-[13px] font-medium",
                    unavailable
                      ? "cursor-not-allowed text-muted-foreground"
                      : "cursor-pointer hover:bg-accent/50",
                  )}
                >
                  <input
                    type="radio"
                    name={group}
                    className="size-3.5 shrink-0 accent-signal focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    checked={live === fast}
                    disabled={unavailable}
                    onChange={() => {
                      setLive(fast);
                      setEncrypted(true);
                    }}
                    data-testid={
                      fast ? "composer-mode-direct" : "composer-mode-standard"
                    }
                  />
                  <span
                    className={cn(
                      "min-w-0 [overflow-wrap:anywhere]",
                      unavailable && "opacity-70",
                    )}
                  >
                    {t(fast ? "direct.directShort" : "direct.standardShort")}
                  </span>
                  {unavailable && !live && (
                    <>
                      <span
                        tabIndex={0}
                        data-testid="composer-direct-info"
                        role="img"
                        aria-label={t("direct.directShort")}
                        aria-describedby={group}
                        className="rounded-sm focus-visible:outline-2 focus-visible:outline-ring"
                      >
                        <Info className="size-3.5" aria-hidden />
                      </span>
                      <span
                        id={group}
                        role="tooltip"
                        className="pointer-events-none absolute inset-x-0 top-full z-10 hidden rounded-md bg-foreground px-2 py-1 text-xs text-background group-hover:block group-focus-within:block"
                      >
                        {t(
                          routes.displayDevices
                            ? "direct.offline"
                            : "common.loading",
                        )}
                      </span>
                    </>
                  )}
                </label>
              );
            })}
          </div>
          <p className="text-xs text-muted-foreground">
            {t(live ? "direct.hint" : "direct.standardHint")}
          </p>
        </fieldset>
      )}
      {live && direct ? (
        <>
          {personal && (
            <Button variant="ghost" onClick={() => setLive(false)}>
              ← {t("direct.standard")}
            </Button>
          )}
          <DirectSend {...direct} routes={routes} close={close} />
        </>
      ) : (
        <>
          {allowPlain && (
            <div className="border-b">
              {expanded && (
                <div className="px-3 pb-1">
                  <TransferPresets
                    encrypted={encrypted}
                    change={setEncrypted}
                  />
                </div>
              )}
              {!encrypted && (
                <p
                  role="alert"
                  className="px-3 pb-2 text-xs text-amber-800 dark:text-amber-300"
                >
                  {t("composer.plainHint")}
                </p>
              )}
            </div>
          )}
          {[
            {
              action: file,
              icon: Paperclip,
              label: t("composer.attach"),
              id: "composer-attach",
            },
            {
              action: folder,
              icon: FolderUp,
              label: t("composer.attachDirectory"),
              id: "composer-attach-directory",
            },
          ].map(
            ({ action, icon: Icon, label, id }) =>
              action && (
                <Button
                  key={id}
                  variant="ghost"
                  disabled={blocked}
                  data-testid={id}
                  className="h-10 w-full justify-start gap-3 px-3"
                  onClick={() => {
                    close();
                    if (allowPlain && !encrypted) action("plainTcp");
                    else action();
                  }}
                >
                  <Icon />
                  {label}
                </Button>
              ),
          )}
          {personal && (
            <div className="border-t px-3 py-2 text-xs text-muted-foreground">
              <p>{t("direct.personalHint")}</p>
              {showDirect && (
                <Button
                  disabled={!available}
                  className="mt-1 w-full"
                  variant="ghost"
                  data-testid="composer-mode-direct"
                  onClick={() => setLive(true)}
                >
                  <Zap className="size-4" />
                  {t("direct.sendNow")}
                </Button>
              )}
            </div>
          )}
        </>
      )}
    </>
  );
}
