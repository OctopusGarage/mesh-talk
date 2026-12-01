import { invoke } from "@tauri-apps/api/core";
import { chat } from "@/lib/api/chat";
import { captureChatOwnership, useChat } from "@/store/chat";
import { beginSendIntent } from "@/store/outgoingIntent";
import {
  WHITEBOARD_WIDTH,
  WHITEBOARD_HEIGHT,
} from "@/store/callWhiteboardDrawing";

const MAX_BYTES = 6 * 1024 * 1024;

function assertPng(blob: Blob) {
  if (blob.type !== "image/png" || blob.size === 0 || blob.size > MAX_BYTES)
    throw new Error("Invalid whiteboard PNG");
}

/** Freeze the committed SVG at activation, including its explicit paper background. */
export async function renderWhiteboardSnapshot(
  svg: SVGSVGElement,
): Promise<Blob> {
  const artwork = svg.cloneNode(true) as SVGSVGElement;
  artwork.setAttribute("width", String(WHITEBOARD_WIDTH));
  artwork.setAttribute("height", String(WHITEBOARD_HEIGHT));
  const source = new Blob([new XMLSerializer().serializeToString(artwork)], {
    type: "image/svg+xml;charset=utf-8",
  });
  const url = URL.createObjectURL(source);
  const canvas = document.createElement("canvas");
  try {
    const artworkImage = new Image();
    artworkImage.src = url;
    await artworkImage.decode();
    canvas.width = WHITEBOARD_WIDTH;
    canvas.height = WHITEBOARD_HEIGHT;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Canvas unavailable");
    context.drawImage(artworkImage, 0, 0, WHITEBOARD_WIDTH, WHITEBOARD_HEIGHT);
    const png = await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob(
        (blob) =>
          blob ? resolve(blob) : reject(new Error("PNG encoding failed")),
        "image/png",
      ),
    );
    assertPng(png);
    return png;
  } finally {
    canvas.width = canvas.height = 0;
    URL.revokeObjectURL(url);
  }
}

export async function saveWhiteboardSnapshot(
  blob: Blob,
  current: () => boolean,
): Promise<string | null> {
  const lease = captureChatOwnership();
  const active = () => current() && lease.current();
  if (!active()) return null;
  assertPng(blob);
  const bytes = new Uint8Array(await blob.arrayBuffer());
  if (!active()) return null;
  return invoke<string>("save_whiteboard_snapshot", {
    owner: lease.owner,
    bytes: Array.from(bytes),
  });
}

export async function sendWhiteboardSnapshot(
  blob: Blob,
  peerAccountId: string,
  current: () => boolean,
): Promise<boolean> {
  const lease = captureChatOwnership();
  const active = () => current() && lease.current();
  if (!active()) return false;
  if (!peerAccountId) throw new Error("Call recipient unavailable");
  assertPng(blob);
  const bytes = new Uint8Array(await blob.arrayBuffer());
  if (!active()) return false;
  const path = await chat.writeTempFile(
    Array.from(bytes),
    "png",
    "whiteboard.png",
  );
  let accepted = false;
  try {
    if (!active()) return false;
    const send = beginSendIntent(
      useChat.setState,
      useChat.getState,
      { kind: "account", id: peerAccountId, name: peerAccountId },
      { kind: "file", path, media: true },
      // The open preview owns retry after a refused send.
      { waitForHydration: false, retainFailure: false, localPreview: blob },
    );
    accepted = send ? await send : false;
    if (!accepted && active())
      throw new Error("Whiteboard image was not accepted");
    return accepted;
  } finally {
    // Native acceptance consumes the source; refusal or cancellation leaves it with the preview.
    if (!accepted) await chat.deleteTempFile(path).catch(() => {});
  }
}
