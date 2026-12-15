import { forumImageSize } from "./forumImageSize";
export const prefix = "\u001emesh-forum-markdown/1\n";
export const maxImageBytes = 192 * 1024;
export const maxImages = 2;
export interface ForumImage {
  digest: string;
  data: string;
  bytes: number;
}
export function unpackForumBody(
  body: string,
  data: string[] = [],
  markdown = false,
) {
  if (markdown && body.startsWith(prefix)) {
    const lines = body.slice(prefix.length).split("\n");
    const end = lines.indexOf("");
    if (end >= 0 && end <= maxImages) {
      const images: ForumImage[] = [];
      for (let i = 0; i < end; i++) {
        const match = /^([a-f0-9]{64}) ([1-9]\d{0,5})$/.exec(lines[i]);
        if (!match || +match[2] > maxImageBytes) break;
        images.push({
          digest: match[1],
          bytes: +match[2],
          data: data[i] ?? "",
        });
      }
      if (images.length === end)
        return {
          text: lines.slice(end + 1).join("\n"),
          markdown: true,
          images,
        };
    }
  }
  return { text: body, markdown: false, images: [] as ForumImage[] };
}
export function packForumBody(
  text: string,
  markdown: boolean,
  images: ForumImage[],
) {
  const used = images.filter((i) => text.includes(`](mesh-image:${i.digest})`));
  if (!markdown || (!used.length && !/[#*_`[>~-]|^\d+\. /m.test(text)))
    return { body: text, data: [], markdown: false };
  const manifest = used.map((i) => `${i.digest} ${i.bytes}\n`).join("");
  return {
    markdown: true,
    body: prefix + manifest + "\n" + text,
    data: used.map((i) => i.data),
  };
}
export async function prepareForumImage(file: File): Promise<ForumImage> {
  if (!file.size || file.size > 8 * 1024 * 1024)
    throw new Error("Image exceeds 8 MiB");
  const dimensions = forumImageSize(new Uint8Array(await file.arrayBuffer()));
  if (
    !dimensions ||
    dimensions.some((n) => !n || n > 8192) ||
    dimensions[0] * dimensions[1] > 16_777_216
  )
    throw new Error("Invalid or oversized raster image");
  const bitmap = await createImageBitmap(file);
  try {
    const canvas = document.createElement("canvas");
    const scale = Math.min(1, 1024 / Math.max(bitmap.width, bitmap.height));
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    for (let attempt = 0; attempt < 4; attempt++) {
      const context = canvas.getContext("2d");
      if (!context) break;
      context.fillStyle = "white";
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise<Blob | null>((resolve) =>
        canvas.toBlob(resolve, "image/jpeg", 0.78),
      );
      if (blob?.type === "image/jpeg" && blob.size <= maxImageBytes) {
        const raw = await blob.arrayBuffer();
        const digest = Array.from(
          new Uint8Array(await crypto.subtle.digest("SHA-256", raw)),
          (v) => v.toString(16).padStart(2, "0"),
        ).join("");
        const data = await new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => resolve(String(reader.result).split(",")[1]);
          reader.onerror = () => reject(reader.error);
          reader.readAsDataURL(blob);
        });
        return { digest, bytes: blob.size, data };
      }
      canvas.width = Math.max(1, Math.floor(canvas.width * 0.75));
      canvas.height = Math.max(1, Math.floor(canvas.height * 0.75));
    }
    throw new Error("Could not resize image");
  } finally {
    bitmap.close();
  }
}
