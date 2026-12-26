import { playActionSound } from "./ringtones";
import { messageFavorites } from "./api/messageFavorites";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { confirm, open, save } from "@tauri-apps/plugin-dialog";
import { chat } from "./api";
import { defaultSavePath, effectiveDownloadDir } from "./download";
import { isDirectoryAttachment } from "./directoryAttachment";
import i18n from "i18next";
import { nativeDownloads } from "./downloadProjection";
import {
  checkSavedDestination,
  rememberSavedDownload,
  savedDownloadPath,
} from "./savedDownloads";
import {
  refreshFileAvailability,
  useFileAvailability,
} from "@/store/fileAvailability";
import { decodeStickerMedia } from "./stickerMedia";

interface Attachment {
  fileConv: string;
  name: string;
  mime?: string;
  media?: boolean;
  size?: number;
}

/** Replace common clipboard/capture names only when suggesting an export path. */
export function suggestedImageName(file: {
  name: string;
  mime?: string;
}): string {
  const generic =
    /^(?:image|screenshot|photo)\.(png|jpe?g|gif|webp|avif|heic|heif|bmp|tiff?)$/i.exec(
      file.name,
    );
  if (!generic || (file.mime && !file.mime.startsWith("image/")))
    return file.name;
  const timestamp = new Date()
    .toISOString()
    .replace("T", "_")
    .replace(/[:.]/g, "-");
  return `MeshTalk-${timestamp}-${crypto.randomUUID().slice(0, 8)}.${generic[1]}`;
}

/** Export a recognized sticker as an image with a legal, human-readable basename. */
function exportName(file: Attachment): string {
  const sticker = decodeStickerMedia({
    ...file,
    media: file.media ?? false,
    size: file.size ?? 0,
  });
  if (!sticker) return suggestedImageName(file);
  let label =
    (sticker.label ?? "sticker")
      .replace(/[<>:"/\\|?*]/gu, "_")
      .replace(/^[. ]+|[. ]+$/gu, "") || "sticker";
  if (
    /^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[0-9¹²³]|LPT[0-9¹²³])(?:\.|$)/iu.test(
      label,
    )
  )
    label = `_${label}`;
  return `${label}.${file.name.split(".").pop()}`;
}

/** One save continuation for every attachment surface. A lease belongs to the
 * initiating chat session; readiness must still hold after any native dialog. */
export async function saveAttachment(
  file: Attachment,
  lease: { current: () => boolean; owner?: string | null },
  options: {
    mode: "as" | "default";
    destination?: string;
    openVideo?: boolean;
    source?: "favorite";
  },
): Promise<string | null> {
  const favorite = options.source === "favorite";
  let retainedReady = false;
  const refresh = async () => {
    if (!lease.current()) return;
    if (favorite)
      retainedReady =
        !!lease.owner &&
        (await messageFavorites.fileAvailable(lease.owner, file.fileConv));
    else await refreshFileAvailability([file.fileConv]);
  };
  const current = () =>
    lease.current() &&
    (favorite
      ? retainedReady
      : !!useFileAvailability.getState().statuses[file.fileConv]?.ready);
  if (favorite) await refresh();
  if (!current()) return null;
  const directory = isDirectoryAttachment(file.mime ?? "");
  let destination = options.destination;
  let toDirectory = directory;
  if (destination === undefined) {
    if (options.mode === "default") {
      const dir = await effectiveDownloadDir();
      if (!current()) return null;
      if (dir) {
        destination = dir;
        toDirectory = true;
      }
    }
    if (destination === undefined) {
      const defaultPath = await defaultSavePath(exportName(file));
      if (!current()) return null;
      const selected = directory
        ? await open({ directory: true, defaultPath })
        : await save({ defaultPath });
      if (typeof selected !== "string") return null;
      destination = selected;
    }
  }
  if (!current()) return null;
  await refresh();
  if (!current()) return null;
  const path = favorite
    ? await messageFavorites.saveFile(
        lease.owner!,
        file.fileConv,
        destination,
        toDirectory,
      )
    : toDirectory
      ? await chat.saveFileToDir(
          file.fileConv,
          destination,
          lease.owner ?? undefined,
        )
      : (await (options.openVideo
          ? chat.saveAndOpenVideo(file.fileConv, destination)
          : chat.saveFile(file.fileConv, destination)),
        destination);
  if (!lease.current()) return null;
  await rememberSavedDownload(file.fileConv, path);
  if (!lease.current()) return null;
  if (!options.openVideo) playActionSound("ready");
  return path;
}

/** Resolve the destination at activation, since the rendered path can outlive its owner. */
const revealing = new Set<string>();
export async function revealSavedAttachment(
  file: Attachment,
  lease: { current: () => boolean; owner?: string | null },
  reportError: (error: unknown) => void,
): Promise<void> {
  const id = file.fileConv;
  if (!lease.current() || revealing.has(id)) return;
  const path = savedDownloadPath(id);
  if (!path) return;
  revealing.add(id);
  try {
    if (!nativeDownloads()) return await revealItemInDir(path);
    const state = await checkSavedDestination(id, path, false);
    if (!lease.current() || state === "changed") return;
    if (state === "present") {
      try {
        return await revealItemInDir(path);
      } catch (error) {
        if (
          !lease.current() ||
          (await checkSavedDestination(id, path, false)) !== "missing"
        )
          throw error;
      }
    }
    if (
      !lease.current() ||
      !(await confirm(i18n.t("files.missingCopy"), {
        title: file.name,
        okLabel: i18n.t("files.getCopy"),
        cancelLabel: i18n.t("common.cancel"),
      })) ||
      !lease.current()
    )
      return;
    const result = await checkSavedDestination(id, path, true);
    if (!lease.current() || result === "changed") return;
    if (result === "present") return await revealItemInDir(path);
    await refreshFileAvailability([id]);
    if (!lease.current() || savedDownloadPath(id)) return;
    const status = useFileAvailability.getState().statuses[id];
    if (status?.ready) await saveAttachment(file, lease, { mode: "as" });
    else if (!status?.consent)
      reportError(new Error(i18n.t("files.unavailable")));
  } catch (error) {
    if (lease.current()) reportError(error);
  } finally {
    revealing.delete(id);
  }
}
