import type { inlineImageFrame } from "@/lib/imageDimensions";
import { createContext } from "react";

/** Existing virtualizer gesture lifetime, used only for provisional media layout. */
export const InlineMediaScrollingContext = createContext(false);

// Only a live URL can skip decoding. The same attachment may reserve its last
// displayed frame even after the byte cache has released the URL.
export type DecodedImage = {
  fileConv: string;
  url: string;
  dimensions: [number, number];
  presentation?: { frame: ReturnType<typeof inlineImageFrame> };
  current: () => boolean;
};

const decodedImages = new Map<string, DecodedImage>();

function imageKey(fileConv: string, selectedUrl?: string) {
  return selectedUrl ? `selected:${selectedUrl}` : `file:${fileConv}`;
}

export function decodedImageFor(fileConv: string, selectedUrl?: string) {
  if (!fileConv && !selectedUrl) return undefined;
  const image = decodedImages.get(imageKey(fileConv, selectedUrl));
  return image?.fileConv === fileConv && image.current() ? image : undefined;
}

export function rememberDecodedImage(
  image: DecodedImage,
  selectedUrl?: string,
) {
  if (!image.fileConv && !selectedUrl) return;
  const key = imageKey(image.fileConv, selectedUrl);
  decodedImages.delete(key);
  if (decodedImages.size >= 64)
    decodedImages.delete(decodedImages.keys().next().value!);
  decodedImages.set(key, image);
}

export function forgetDecodedImage(fileConv: string, url: string) {
  const key = imageKey(fileConv);
  if (decodedImages.get(key)?.url === url) decodedImages.delete(key);
}
