import { withVoiceCaption } from "@/lib/voiceCaption";
import { canPreviewStaticImage, imageDimensions } from "@/lib/imageDimensions";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { TFunction } from "i18next";
import { isMacOverlay } from "@/lib/platform";
import { chat } from "@/lib/api";
import type { AttachmentTransferMode } from "@/lib/types";
import { useAuth } from "@/store/auth";
import { errorMessage } from "@/lib/error";
import {
  IMAGE_EXTENSIONS,
  PROTECTED_IMAGE_EXTENSIONS,
  isProtectedImage,
  IMAGE_INLINE_CAP,
  VIDEO_EXTENSIONS,
  isImage,
  isVideo,
} from "@/lib/mediaTypes";
import { captureChatOwnership, convKey, useChat } from "@/store/chat";

import { canParticipateChannel } from "../channelPermissions";
import { AttachmentBatchError } from "./attachmentBatch";
import { useScreenshotShortcuts } from "../screenshot/useScreenshotShortcuts";

type Current = () => boolean;
const BYTE_LIMIT = 64 * 1024 * 1024;

type ProtectionPolicy = {
  protection?: import("@/lib/types").MessageProtection;
  onStaged?: () => void;
  onAccepted?: (batch: boolean) => void;
};
export interface VoiceTake {
  clip: File;
  previous: File | null;
}
interface AttachmentSendOptions extends ProtectionPolicy {
  captureProtection?: () => ProtectionPolicy;
  expiryDurationMs?: number | null;
  expiresAtSend?: () => number | null;
  transferMode?: AttachmentTransferMode;
}

function writable({ active, channels } = useChat.getState()) {
  if (!active) return false;
  if (active.kind !== "channel") return true;
  return canParticipateChannel(
    channels.find((channel) => channel.channel_id === active.id),
  );
}

/** Owns acquisition and staging only; the chat store owns the outgoing intent after handoff. */
export function useAttachmentIntake(
  t: TFunction,
  sendOptions: AttachmentSendOptions = {},
) {
  const options = useRef(sendOptions);
  useLayoutEffect(() => {
    options.current = sendOptions;
  }, [sendOptions]);
  const mounted = useRef(false);
  const conversationEpoch = useRef(0);
  const viewEpoch = useRef(0);
  const picker = useRef<string | null>(null);
  function cancelPicker() {
    const id = picker.current;
    picker.current = null;
    if (id) void chat.cancelMacMedia(id).catch(() => {});
  }
  const capturing = useRef(false);
  const captureGeneration = useRef(0);
  const [dragOver, setDragOver] = useState(false);
  const retryHidden = useRef(false);
  const [permissionNeeded, setPermissionNeeded] = useState(false);
  const [screenshotAvailable, setScreenshotAvailable] = useState(false);
  const [screenshot, setScreenshot] = useState<{
    bytes: Uint8Array;
    capturedAt: number;
    current: Current;
    policy: AttachmentSendOptions;
  } | null>(null);

  const [stagedScreenshot, setStagedScreenshot] = useState<{
    file: File | null;
    current: Current;
  } | null>(null);

  const [camera, setCamera] = useState<{
    current: Current;
    policy: AttachmentSendOptions;
  } | null>(null);

  // Session-only, at most four conversations with two bounded takes each.
  const drafts = useRef(new Map<string, VoiceTake | symbol>());
  const [revision, refreshDrafts] = useState(0);
  const submitting = useRef(new Set<VoiceTake>());
  const conversation = useChat((s) => (s.active ? convKey(s.active) : null));
  const [voice, setVoice] = useState<{
    key: string;
    initial?: VoiceTake;
    claim: () => boolean;
    current: Current;
  } | null>(null);

  const screenshotPolicies = useRef(new WeakMap<File, AttachmentSendOptions>());
  const submittedPolicies = useRef(
    new WeakMap<File, { policy: AttachmentSendOptions; current: Current }>(),
  );
  function snapshot(): AttachmentSendOptions {
    const current = options.current;
    return { ...current, ...current.captureProtection?.() };
  }
  function capture(retained: boolean | "retry" = false): Current {
    const lease = captureChatOwnership();
    const active = useChat.getState().active;
    const key = active ? convKey(active) : null;
    const epoch = conversationEpoch.current;
    const view = viewEpoch.current;
    return () =>
      mounted.current &&
      // Only an explicit retry may cross navigation. Its fresh capture()
      // still fences every asynchronous read and native staging operation.
      (retained === "retry" || epoch === conversationEpoch.current) &&
      (retained || view === viewEpoch.current) &&
      lease.current() &&
      writable() &&
      key !== null &&
      useChat.getState().active !== null &&
      convKey(useChat.getState().active!) === key;
  }
  function openVoice(restore = false) {
    if (!conversation) return;
    const initial = drafts.current.get(conversation);
    if (typeof initial === "symbol") return;
    if ((restore && !initial) || (initial && submitting.current.has(initial)))
      return;
    const current = capture();
    if (!current()) return;
    const policy = snapshot();
    if (policy.protection) return;
    if (!initial && drafts.current.size >= 4) {
      useChat.getState().setError(t("voiceCapture.limit"));
      return;
    }
    // One explicit opening authorizes a single dialog mount. A remount must
    // re-read the retained take, including an encoder still settling.
    let claimed = false;
    let retired = false;
    setVoice({
      key: conversation,
      current: () => !retired && current(),
      initial,
      claim() {
        if (!current() || retired) return false;
        if (!claimed) {
          claimed = true;
          return true;
        }
        retired = true;
        refreshDrafts((n) => n + 1);
        return false;
      },
    });
  }
  useLayoutEffect(() => {
    mounted.current = true;
    viewEpoch.current++;
    // Reconnect settled captures only for the same runtime and conversation.
    setScreenshot((value) => (value?.current() ? value : null));
    setCamera((value) => (value?.current() ? value : null));
    setStagedScreenshot((value) => (value?.current() ? value : null));
    refreshDrafts((n) => n + 1);
    return () => {
      mounted.current = false;
    };
  }, []);
  useLayoutEffect(() => {
    if (!voice?.current()) openVoice(true);
    // Revisit a draft after navigation or a delayed completion.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conversation, revision]);
  function report(error: unknown, current: Current) {
    if (current())
      useChat
        .getState()
        .setError(
          t("composer.couldntOpenFile", { error: errorMessage(error) }),
        );
  }
  async function handoff(
    path: string,
    media: boolean,
    current: Current,
    policy: AttachmentSendOptions,
    localPreview?: Blob,
    staged?: { imageDimensions?: [number, number] },
  ) {
    if (!current()) return;
    if (policy.protection) {
      if (!media || !isProtectedImage(path))
        throw new Error(t("protectedMessage.unsupported"));
      const outcome = await useChat
        .getState()
        .admitImage(path, policy.protection, policy.expiresAtSend?.(), () =>
          policy.onAccepted?.(false),
        );
      if (outcome === "refused")
        throw new Error(t("protectedMessage.imageNotAccepted"));
      return outcome === "accepted";
    }
    const sendFile = useChat.getState().sendFile;
    let sending: Promise<void>;
    if (staged) {
      sending = sendFile(
        path,
        media,
        policy.expiresAtSend?.(),
        localPreview,
        policy.transferMode,
        staged,
      );
    } else if (policy.transferMode) {
      sending = sendFile(
        path,
        media,
        policy.expiresAtSend?.(),
        localPreview,
        policy.transferMode,
      );
    } else if (localPreview) {
      sending = sendFile(path, media, policy.expiresAtSend?.(), localPreview);
    } else if (policy.expiresAtSend) {
      sending = sendFile(path, media, policy.expiresAtSend());
    } else {
      sending = sendFile(path, media);
    }
    localPreview = undefined;
    await sending;
    return true;
  }
  async function stage(
    bytes: Uint8Array,
    ext: string,
    name: string | undefined,
    media: boolean,
    current: Current,
    policy: AttachmentSendOptions,
    mime?: string,
    cameraVideo = false,
    selectedFile?: File,
  ) {
    if (!current()) return;
    if (policy.protection && bytes.byteLength > IMAGE_INLINE_CAP)
      throw new Error(t("protectedMessage.imageTooLarge"));
    if (bytes.byteLength > BYTE_LIMIT)
      throw new Error("Copied file exceeds 64 MB; use Attach instead");
    const path =
      cameraVideo && name
        ? await chat.writeCameraVideo(bytes, name)
        : await chat.writeTempFile(Array.from(bytes), ext, name);
    if (!current()) {
      await chat.deleteTempFile(path).catch(() => {});
      return;
    }
    // The intent retains this path for its own retry lifecycle after handoff.
    try {
      const image =
        media &&
        (mime?.startsWith("image/") || isImage(name ?? `image.${ext}`));
      const previewMime = mime?.startsWith("image/")
        ? mime
        : ext.toLowerCase() === "jpg" || ext.toLowerCase() === "jpeg"
          ? "image/jpeg"
          : `image/${ext.toLowerCase()}`;
      let localPreview =
        !policy.protection &&
        image &&
        bytes.byteLength <= 3 * 1024 ** 2 &&
        canPreviewStaticImage(bytes, previewMime)
          ? new Blob([new Uint8Array(bytes)], { type: previewMime })
          : !policy.protection &&
              media &&
              selectedFile &&
              isVideo(selectedFile.name) &&
              selectedFile.type.startsWith("video/")
            ? selectedFile
            : undefined;
      const dimensions =
        image && localPreview ? imageDimensions(bytes, previewMime) : undefined;
      const sending = handoff(
        path,
        media,
        current,
        policy,
        localPreview,
        selectedFile
          ? {
              imageDimensions: dimensions
                ? [dimensions.width, dimensions.height]
                : undefined,
            }
          : undefined,
      );
      localPreview = undefined;
      return await sending;
    } catch (error) {
      // Refused before intent transfer: staging still owns this temporary source.
      await chat.deleteTempFile(path).catch(() => {});
      throw error;
    }
  }
  async function pick(
    kind: "file" | "directory" | "media" | "library",
    transferMode?: AttachmentTransferMode,
  ) {
    const current = capture();
    const policy = { ...snapshot(), transferMode };
    if (!current()) return;
    try {
      if (kind === "library" && isMacOverlay()) {
        const owner = useAuth.getState().user?.id;
        if (!owner || picker.current) return;
        const id = crypto.randomUUID();
        picker.current = id;
        let paths: string[] | null;
        try {
          const root = document.documentElement;
          const theme = getComputedStyle(root);
          paths = await chat.pickMacMedia(owner, id, !!policy.protection, {
            options: t(
              policy.protection
                ? "cameraCapture.picker.photoFormat"
                : "cameraCapture.picker.options",
            ),
            compatible: t(
              policy.protection
                ? "cameraCapture.picker.convertPhoto"
                : "cameraCapture.picker.compatible",
            ),
            appearance: root.classList.contains("dark") ? "dark" : "light",
            surface: theme.getPropertyValue("--popover").trim(),
            accent: theme.getPropertyValue("--primary").trim(),
            ink: theme.getPropertyValue("--primary-foreground").trim(),
            title: t(
              policy.protection
                ? "cameraCapture.choosePhoto"
                : "cameraCapture.chooseMedia",
            ),
            cancel: t("common.cancel"),
            send: t("composer.send"),
            remove: t("common.remove"),
            ...Object.fromEntries(
              [
                "library",
                "recent",
                "single",
                "clearHint",
                "loading",
                "restricted",
                "empty",
                "cloud",
                "local",
                "motion",
                "all",
                "photos",
                "videos",
                "importing",
              ].map((k) => [k, t(`cameraCapture.picker.${k}`)]),
            ),
          });
        } catch {
          throw new Error(t("cameraCapture.picker.failed"));
        } finally {
          if (picker.current === id) picker.current = null;
        }
        // null chooses the ordinary local dialog. An empty batch is cancellation.
        if (paths !== null) {
          let next = 0;
          try {
            while (next < paths.length && current()) {
              await handoff(paths[next], true, current, policy);
              next++;
            }
          } finally {
            await Promise.allSettled(
              paths.slice(next).map((path) => chat.deleteTempFile(path)),
            );
          }
          return;
        }
        if (!current()) return;
      }
      const media = kind === "media" || kind === "library";
      const path = await openFileDialog({
        multiple: false,
        ...(kind === "directory" ? { directory: true } : {}),
        ...(media
          ? {
              filters: [
                {
                  name: "Images & Video",
                  extensions: policy.protection
                    ? PROTECTED_IMAGE_EXTENSIONS
                    : [...IMAGE_EXTENSIONS, ...VIDEO_EXTENSIONS],
                },
              ],
            }
          : {}),
      });
      if (current() && typeof path === "string")
        await handoff(path, media, current, policy);
    } catch (error) {
      report(error, current);
    }
  }
  async function pasteFiles(files: File[]) {
    const current = capture();
    const interrupted = (count: number) =>
      new AttachmentBatchError(
        new Error("Attachment intake interrupted"),
        count,
      );
    if (!current()) throw interrupted(0);
    const policy = snapshot();
    // Capture at first submission. A refused remainder keeps its original policy
    // and conversation owner even if the composer mode changes before retry.
    const submissions = files.map((file) => {
      let submission = submittedPolicies.current.get(file);
      if (!submission) {
        submission = {
          policy: screenshotPolicies.current.get(file) ?? policy,
          current: capture("retry"),
        };
      }
      return { file, ...submission };
    });
    // Reject incompatible batches before binding a new paste to a policy.
    // Previously attempted files and captures retain their original authority.
    for (const [index, { file, policy }] of submissions.entries()) {
      const reason =
        policy.protection && !isProtectedImage(file.name)
          ? "protectedMessage.unsupported"
          : policy.protection && file.size > IMAGE_INLINE_CAP
            ? "protectedMessage.imageTooLarge"
            : file.size > BYTE_LIMIT
              ? "composer.pasteTooLarge"
              : null;
      if (reason) {
        const error = new Error(t(reason));
        report(error, current);
        throw new AttachmentBatchError(error, 0, reason, index);
      }
    }
    // The same File may occur more than once. Only its final pending
    // occurrence owns retirement of the retry policy.
    for (const submission of submissions)
      submittedPolicies.current.set(submission.file, submission);
    let handedOffCount = 0;
    let allAccepted = true;
    for (const submission of submissions) {
      const { file, policy, current: sourceCurrent } = submission;
      if (!current() || !sourceCurrent()) throw interrupted(handedOffCount);
      try {
        const bytes = new Uint8Array(await file.arrayBuffer());
        if (!current() || !sourceCurrent()) throw interrupted(handedOffCount);
        const ext =
          file.name.split(".").pop() || file.type.split("/")[1] || "bin";
        const accepted = await stage(
          bytes,
          ext,
          file.name || undefined,
          file.type.startsWith("image/") ||
            isImage(file.name) ||
            isVideo(file.name),
          () => current() && sourceCurrent(),
          policy,
          file.type,
          screenshotPolicies.current.has(file) &&
            file.type.startsWith("video/"),
          file,
        );
        if (accepted === undefined) throw interrupted(handedOffCount);
        handedOffCount++;
        allAccepted &&= accepted;
        if (submittedPolicies.current.get(file) === submission)
          submittedPolicies.current.delete(file);
      } catch (error) {
        if (error instanceof AttachmentBatchError) throw error;
        report(error, current);
        throw new AttachmentBatchError(error, handedOffCount);
      }
    }
    if (allAccepted)
      for (const policy of new Set(submissions.map((entry) => entry.policy)))
        policy.onAccepted?.(true);
  }
  async function captureScreenshot(hideWindow: boolean) {
    const current = capture();
    if (!current() || capturing.current || screenshot) return;
    const policy = snapshot();
    const capturedAt = Date.now();
    const request = ++captureGeneration.current;
    capturing.current = true;
    try {
      const bytes = await chat.captureScreen(hideWindow);
      if (
        current() &&
        request === captureGeneration.current &&
        bytes.length > 0
      )
        setScreenshot({ bytes, capturedAt, current: capture(true), policy });
    } catch (error) {
      if (!current() || request !== captureGeneration.current) return;
      const message = errorMessage(error);
      if (message.includes("screen-recording-permission") && isMacOverlay()) {
        retryHidden.current = hideWindow;
        setPermissionNeeded(true);
        return;
      }
      useChat
        .getState()
        .setError(
          message.includes("screen-recording-permission")
            ? t("screenshot.permission")
            : t("screenshot.failed", { error: message }),
        );
    } finally {
      capturing.current = false;
    }
  }
  useScreenshotShortcuts({
    available: screenshotAvailable,
    blocked: permissionNeeded || !!screenshot || !!camera || capturing.current,
    writable: writable(),
    capture: captureScreenshot,
  });
  async function sendScreenshot(bytes: Uint8Array) {
    const origin = screenshot;
    if (!origin?.current()) return;
    captureGeneration.current++;
    const file = new File(
      [new Uint8Array(bytes)],
      `screenshot-${origin.capturedAt}.png`,
      {
        type: "image/png",
      },
    );
    screenshotPolicies.current.set(file, origin.policy);
    setStagedScreenshot({ file, current: origin.current });
    setScreenshot((value) => (value === origin ? null : value));
  }

  useEffect(() => {
    const unsubscribe = useChat.subscribe((state, previous) => {
      const key = state.active ? convKey(state.active) : null;
      const previousKey = previous.active ? convKey(previous.active) : null;
      if (
        key !== previousKey ||
        state.runEpoch !== previous.runEpoch ||
        state.identityEpoch !== previous.identityEpoch ||
        (writable(previous) && !writable(state))
      ) {
        cancelPicker();
        conversationEpoch.current++;
        setPermissionNeeded(false);
        setScreenshot(null);
        setCamera(null);
        if (
          state.runEpoch !== previous.runEpoch ||
          state.identityEpoch !== previous.identityEpoch
        )
          drafts.current.clear();
        else if (key && !writable(state)) drafts.current.delete(key);
        setVoice(null);
        setStagedScreenshot(null);
        setDragOver(false);
      }
    });
    const unsubscribeAuth = useAuth.subscribe((state, previous) => {
      if (
        state.generation !== previous.generation ||
        state.user?.id !== previous.user?.id
      ) {
        cancelPicker();
        conversationEpoch.current++;
        setPermissionNeeded(false);
        setScreenshot(null);
        setCamera(null);
        drafts.current.clear();
        setVoice(null);
        setStagedScreenshot(null);
      }
    });
    let available = true;
    void chat.screenshotAvailable().then(
      (value) => {
        if (available) setScreenshotAvailable(value);
      },
      () => {
        if (available) setScreenshotAvailable(false);
      },
    );
    return () => {
      cancelPicker();
      available = false;
      unsubscribe();
      unsubscribeAuth();
    };
  }, []);
  useEffect(() => {
    let listening = true;
    const current = capture();
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      if (!listening) return;
      const payload = event.payload;

      if (
        document.querySelector(
          "[data-nearby-board]:not([data-workspace] [data-nearby-board])",
        )
      )
        return;
      if (payload.type === "over" || payload.type === "drop") {
        if (
          !payload.position ||
          !Number.isFinite(payload.position.x) ||
          !Number.isFinite(payload.position.y)
        ) {
          setDragOver(false);
          return;
        }
        const canvas = document.querySelector(
          "[data-chat-pane] .conversation-canvas",
        );
        const rect = canvas?.getBoundingClientRect();
        const x = payload.position.x / window.devicePixelRatio;
        const y = payload.position.y / window.devicePixelRatio;
        if (
          !rect ||
          !canvas?.contains(document.elementFromPoint(x, y)) ||
          x < rect.left ||
          x >= rect.right ||
          y < rect.top ||
          y >= rect.bottom
        ) {
          setDragOver(false);
          return;
        }
      }
      if (payload.type === "over") setDragOver(writable());
      else if (payload.type === "leave") setDragOver(false);
      else if (payload.type === "drop") {
        setDragOver(false);
        const current = capture();
        const policy = snapshot();
        void (async () => {
          if (
            policy.protection &&
            payload.paths.some((path) => !isProtectedImage(path))
          ) {
            report(new Error(t("protectedMessage.unsupported")), current);
            return;
          }
          let complete = true;
          for (const path of payload.paths) {
            if (!current()) return;
            try {
              const accepted = await handoff(
                path,
                isImage(path) || isVideo(path),
                current,
                policy,
              );
              complete &&= accepted === true;
            } catch (error) {
              complete = false;
              report(error, current);
            }
          }
          if (complete) policy.onAccepted?.(false);
        })();
      }
    });
    const registered = unlisten.then(
      (stop) => {
        if (!listening) {
          stop();
          return;
        }
        return stop;
      },
      (error) => {
        if (listening) report(error, current);
      },
    );
    return () => {
      listening = false;
      setDragOver(false);
      void registered.then((stop) => stop?.());
    };
    // The subscription reads runtime state at each event and captures its own lease.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [t]);

  return {
    voiceOpen: !!voice?.current(),
    voiceCurrent: () => !!voice?.current(),
    claimVoice: voice?.claim,
    voiceTake: voice?.initial,
    reserveVoiceDraft: () => {
      if (!voice?.current()) return;
      const { key } = voice;
      const prior = drafts.current.get(key);
      if (typeof prior === "symbol") return;
      // Reserve a slot from microphone start through encoder completion. Clearing the
      // slot on account or policy changes invalidates this completion.
      const ticket = Symbol();
      const owner = captureChatOwnership();
      drafts.current.set(key, ticket);
      return (file: File | null) => {
        // A hidden chat retains its draft map. Only the reserving runtime may settle it.
        if (drafts.current.get(key) !== ticket) return;
        if (!owner.current()) {
          drafts.current.delete(key);
          return;
        }
        if (file)
          drafts.current.set(key, {
            clip: file,
            previous: prior?.clip ?? null,
          });
        else if (prior) drafts.current.set(key, prior);
        else drafts.current.delete(key);
        if (!voice.current()) refreshDrafts((n) => n + 1);
      };
    },
    retainVoice: (clip: File, previous: File | null) => {
      if (voice?.current()) drafts.current.set(voice.key, { clip, previous });
    },
    openVoice: () => openVoice(),
    cancelVoice: () => {
      if (voice?.current()) {
        drafts.current.delete(voice.key);
        setVoice(null);
      }
    },
    sendVoice: async (file: File, caption?: string) => {
      if (!voice?.current()) return false;
      const take = drafts.current.get(voice.key);
      if (typeof take === "symbol") return false;
      if (
        take &&
        (take.clip !== file || take.previous || submitting.current.has(take))
      )
        return false;
      // Match the expiration shown at explicit send, before reading the file.
      const policy = snapshot();
      if (policy.protection) return false;
      if (take) submitting.current.add(take);
      try {
        const audio = new Uint8Array(await file.arrayBuffer());
        const bytes =
          caption === undefined
            ? audio
            : withVoiceCaption(file, audio, caption);
        const extension = file.name.split(".").pop()!;
        const accepted = await stage(
          bytes,
          extension,
          file.name,
          true,
          voice.current,
          policy,
        );
        if (!accepted) return false;
        if (take && drafts.current.get(voice.key) === take)
          drafts.current.delete(voice.key);
        if (voice.current()) setVoice(null);
        return true;
      } catch (error) {
        report(error, voice.current);
        return false;
      } finally {
        if (take) submitting.current.delete(take);
        const active = useChat.getState().active;
        if (
          mounted.current &&
          take &&
          !voice.current() &&
          active &&
          convKey(active) === voice.key &&
          drafts.current.get(voice.key) === take
        ) {
          useChat.getState().setError(t("voiceCapture.sendFailed"));
          refreshDrafts((n) => n + 1);
        }
      }
    },
    cameraOpen: !!camera?.current(),
    cameraVideoAllowed: !!camera && !camera.policy.protection,
    openCamera: () => {
      const current = capture();
      if (current()) setCamera({ current, policy: snapshot() });
    },
    cancelCamera: () => setCamera(null),
    confirmCamera: (file: File) => {
      if (
        !camera?.current() ||
        (camera.policy.protection && !isProtectedImage(file.name))
      )
        return;
      screenshotPolicies.current.set(file, camera.policy);
      setStagedScreenshot({ file, current: camera.current });
      setCamera(null);
    },
    dragOver,
    captureActive: !!stagedScreenshot?.current(),
    consumeCapture: (file: File) => {
      screenshotPolicies.current.get(file)?.onStaged?.();
      // Only the composer should retain the bytes after handoff.
      setStagedScreenshot((value) =>
        value?.file === file ? { ...value, file: null } : value,
      );
    },
    stagedScreenshot: stagedScreenshot?.current()
      ? stagedScreenshot.file
      : null,
    screenshotAvailable,
    permissionNeeded,
    dismissPermission: () => setPermissionNeeded(false),
    retryScreenshot: () => {
      setPermissionNeeded(false);
      void captureScreenshot(retryHidden.current);
    },
    screenshotBytes: screenshot?.current() ? screenshot.bytes : null,
    attachFile: (mode?: AttachmentTransferMode) => pick("file", mode),
    attachDirectory: (mode?: AttachmentTransferMode) => pick("directory", mode),
    pickMedia: () => pick("media"),
    pickPhotoLibrary: () => pick("library"),
    retainedPolicy(file: File) {
      const policy =
        submittedPolicies.current.get(file)?.policy ??
        screenshotPolicies.current.get(file);
      return (
        policy && {
          protection: policy.protection,
          expiryDurationMs: policy.expiryDurationMs ?? null,
        }
      );
    },
    pasteFiles,
    captureScreenshot,
    sendScreenshot,
    cancelScreenshot: () => {
      captureGeneration.current++;
      setScreenshot(null);
    },
  };
}
