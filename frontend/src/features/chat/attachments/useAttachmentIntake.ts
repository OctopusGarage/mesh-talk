import type { AcceptCapture } from "../phone/transfer";
import { canPreviewStaticImage } from "@/lib/imageDimensions";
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
  onAccepted?: (batch: boolean) => void;
};
interface AttachmentSendOptions extends ProtectionPolicy {
  captureProtection?: () => ProtectionPolicy;
  expiresAtSend?: () => number | null;
  onHandoff?: () => void;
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
  const picker = useRef<string | null>(null);
  function cancelPicker() {
    const id = picker.current;
    picker.current = null;
    if (id) void chat.cancelMacMedia(id).catch(() => {});
  }
  const capturing = useRef(false);
  const captureGeneration = useRef(0);
  const [dragOver, setDragOver] = useState(false);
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

  const [phone, setPhone] = useState<{
    library: boolean;
    current: Current;
    policy: AttachmentSendOptions;
  } | null>(null);
  const phoneSession = useRef<symbol | null>(null);
  function cancelPhone() {
    phoneSession.current = null;
    setPhone(null);
  }
  const [camera, setCamera] = useState<{
    current: Current;
    policy: AttachmentSendOptions;
  } | null>(null);

  const [voice, setVoice] = useState<{
    current: Current;
    policy: AttachmentSendOptions;
  } | null>(null);

  const screenshotPolicies = useRef(new WeakMap<File, AttachmentSendOptions>());
  const submittedPolicies = useRef(
    new WeakMap<File, { policy: AttachmentSendOptions; current: Current }>(),
  );
  function snapshot(): AttachmentSendOptions {
    const current = options.current;
    return { ...current, ...current.captureProtection?.() };
  }
  function capture(): Current {
    const lease = captureChatOwnership();
    const active = useChat.getState().active;
    const key = active ? convKey(active) : null;
    const epoch = conversationEpoch.current;
    return () =>
      mounted.current &&
      epoch === conversationEpoch.current &&
      lease.current() &&
      writable() &&
      key !== null &&
      useChat.getState().active !== null &&
      convKey(useChat.getState().active!) === key;
  }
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
    remote = false,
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
      if (current()) policy.onHandoff?.();
      return remote || outcome === "accepted";
    }
    const sendFile = useChat.getState().sendFile;
    let sending: Promise<void>;
    if (remote) {
      let admitted = false;
      sending = sendFile(
        path,
        media,
        policy.expiresAtSend?.(),
        localPreview,
        policy.transferMode,
        {
          current,
          admitted: () => {
            admitted = true;
          },
        },
      );
      await sending;
      if (!admitted) throw Error("Not queued");
      if (current()) policy.onHandoff?.();
      return true;
    }
    if (policy.transferMode) {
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
    if (current()) policy.onHandoff?.();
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
    remote = false,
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
          : undefined;
      const sending = handoff(
        path,
        media,
        current,
        policy,
        localPreview,
        remote,
      );
      localPreview = undefined;
      return await sending;
    } catch (error) {
      // Refused before intent transfer: staging still owns this temporary source.
      await chat.deleteTempFile(path).catch(() => {});
      throw error;
    }
  }
  function startPhone(
    library: boolean,
    lease: Current,
    policy: AttachmentSendOptions,
  ) {
    if (!lease() || phoneSession.current) return;
    const id = Symbol();
    phoneSession.current = id;
    setPhone({
      library,
      current: () => id === phoneSession.current && lease(),
      policy,
    });
  }
  async function pick(
    kind: "file" | "directory" | "media",
    transferMode?: AttachmentTransferMode,
  ) {
    const current = capture();
    const policy = { ...snapshot(), transferMode };
    if (!current()) return;
    try {
      if (kind === "media" && isMacOverlay()) {
        const owner = useAuth.getState().user?.id;
        if (!owner || picker.current) return;
        const id = crypto.randomUUID();
        picker.current = id;
        let paths: string[] | null | "phone";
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
            phone: t("cameraCapture.phone.library"),
            camera: t("cameraCapture.open"),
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
        if (paths === "phone") return startPhone(true, current, policy);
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
      const path = await openFileDialog({
        multiple: false,
        ...(kind === "directory" ? { directory: true } : {}),
        ...(kind === "media"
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
        await handoff(path, kind === "media", current, policy);
    } catch (error) {
      report(error, current);
    }
  }
  async function pasteFiles(files: File[]) {
    const current = capture();
    if (!current()) return;
    const policy = snapshot();
    // Capture at first submission. A refused remainder keeps its original policy
    // and conversation owner even if the composer mode changes before retry.
    const submissions = files.map((file) => {
      let submission = submittedPolicies.current.get(file);
      if (!submission) {
        submission = {
          policy: screenshotPolicies.current.get(file) ?? policy,
          current,
        };
        submittedPolicies.current.set(file, submission);
      }
      return { file, ...submission };
    });
    if (
      submissions.some(
        ({ file, policy }) => policy.protection && !isProtectedImage(file.name),
      )
    )
      throw new AttachmentBatchError(
        new Error(t("protectedMessage.unsupported")),
        0,
      );
    let handedOffCount = 0;
    let allAccepted = true;
    for (const { file, policy, current: sourceCurrent } of submissions) {
      if (!current() || !sourceCurrent()) return;
      try {
        if (policy.protection && file.size > IMAGE_INLINE_CAP)
          throw new Error(t("protectedMessage.imageTooLarge"));
        if (file.size > BYTE_LIMIT)
          throw new Error("Copied file exceeds 64 MB; use Attach instead");
        const bytes = new Uint8Array(await file.arrayBuffer());
        if (!current() || !sourceCurrent()) return;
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
        );
        if (accepted === undefined) return;
        handedOffCount++;
        allAccepted &&= accepted;
        submittedPolicies.current.delete(file);
      } catch (error) {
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
        setScreenshot({ bytes, capturedAt, current, policy });
    } catch (error) {
      if (!current() || request !== captureGeneration.current) return;
      const message = errorMessage(error);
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
    blocked: !!screenshot || !!camera || !!phone || capturing.current,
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
    mounted.current = true;
    conversationEpoch.current++;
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
        setScreenshot(null);
        cancelPhone();
        setCamera(null);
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
        setScreenshot(null);
        cancelPhone();
        setCamera(null);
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
      mounted.current = false;
      available = false;
      unsubscribe();
      unsubscribeAuth();
    };
  }, []);
  useEffect(() => {
    let listening = true;
    const current = capture();
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      if (!listening || document.querySelector("[data-nearby-board]")) return;
      const payload = event.payload;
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
      void registered.then((stop) => stop?.());
    };
    // The subscription reads runtime state at each event and captures its own lease.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [t]);

  return {
    voiceOpen: !!voice?.current(),
    openVoice: () => {
      const current = capture();
      const policy = snapshot();
      if (current() && !policy.protection) setVoice({ current, policy });
    },
    cancelVoice: () => setVoice(null),
    sendVoice: async (file: File) => {
      if (!voice?.current()) return false;
      try {
        const bytes = new Uint8Array(await file.arrayBuffer());
        const extension = file.name.split(".").pop()!;
        const accepted = await stage(
          bytes,
          extension,
          file.name,
          false,
          voice.current,
          voice.policy,
        );
        if (!accepted) return false;
        if (voice.current()) setVoice(null);
        return true;
      } catch (error) {
        report(error, voice.current);
        return false;
      }
    },
    phoneOpen: !!phone?.current(),
    phoneVideoAllowed: !!phone && !phone.policy.protection,
    phoneLibrary: !!phone?.library,
    openPhone: (library = false) => startPhone(library, capture(), snapshot()),
    cancelPhone,
    acceptPhone: (async (bytes, format, live) => {
      if (
        !phone?.current() ||
        !live() ||
        (phone.policy.protection && format !== "jpg")
      )
        return false;
      const current = () => phone.current() && live();
      const video = format !== "jpg" && format !== "png";
      try {
        return !!(await stage(
          bytes,
          format,
          (video ? "video-" : "photo-") + Date.now() + "." + format,
          true,
          current,
          phone.policy,
          video
            ? "video/" + format
            : format === "png"
              ? "image/png"
              : "image/jpeg",
          video,
          true,
        ));
      } catch (error) {
        report(error, current);
        return false;
      }
    }) satisfies AcceptCapture,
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
      // Only the composer should retain the bytes after handoff.
      setStagedScreenshot((value) =>
        value?.file === file ? { ...value, file: null } : value,
      );
    },
    stagedScreenshot: stagedScreenshot?.current()
      ? stagedScreenshot.file
      : null,
    screenshotAvailable,
    screenshotBytes: screenshot?.current() ? screenshot.bytes : null,
    attachFile: (mode?: AttachmentTransferMode) => pick("file", mode),
    attachDirectory: (mode?: AttachmentTransferMode) => pick("directory", mode),
    pickMedia: () => pick("media"),
    pasteFiles,
    captureScreenshot,
    sendScreenshot,
    cancelScreenshot: () => {
      captureGeneration.current++;
      setScreenshot(null);
    },
  };
}
