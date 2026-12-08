// Getting a chosen picture small enough for the engine pipe. The engine
// checks, decodes and stores it (Rust, Windows' own decoders); this only
// shrinks it in the browser so it fits in one message.

import { PAUSE_IMAGE_MAX_BYTES } from "@shared/protocol";

/** The engine shows the picture at most this big. */
export const PICTURE_MAX_WIDTH = 1920;
export const PICTURE_MAX_HEIGHT = 1080;
/** Files bigger than this aren't even opened. */
export const PICTURE_FILE_LIMIT = 40 * 1024 * 1024;
export const PICTURE_ACCEPT = "image/png,image/jpeg,image/gif,image/bmp";

/** `w` x `h` shrunk (never grown) to fit `maxW` x `maxH`, same shape. */
export function fitWithin(w: number, h: number, maxW: number, maxH: number): { w: number; h: number } {
  const sw = Math.max(1, Math.round(w));
  const sh = Math.max(1, Math.round(h));
  if (sw <= maxW && sh <= maxH) return { w: sw, h: sh };
  const scale = Math.min(maxW / sw, maxH / sh);
  return {
    w: Math.min(maxW, Math.max(1, Math.round(sw * scale))),
    h: Math.min(maxH, Math.max(1, Math.round(sh * scale))),
  };
}

/**
 * The encodings to try, in order, until one fits: PNG at full size, then
 * JPEG at falling quality, then the same at smaller sizes.
 */
export function encodingPlan(w: number, h: number): { w: number; h: number; type: "image/png" | "image/jpeg"; quality?: number }[] {
  const plan: { w: number; h: number; type: "image/png" | "image/jpeg"; quality?: number }[] = [];
  let size = fitWithin(w, h, PICTURE_MAX_WIDTH, PICTURE_MAX_HEIGHT);
  plan.push({ ...size, type: "image/png" });
  for (let step = 0; step < 4; step++) {
    for (const quality of [0.92, 0.85, 0.75]) plan.push({ ...size, type: "image/jpeg", quality });
    size = { w: Math.max(1, Math.round(size.w * 0.75)), h: Math.max(1, Math.round(size.h * 0.75)) };
  }
  return plan;
}

export class PictureError extends Error {}

function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(",") + 1));
    };
    reader.onerror = () => reject(new PictureError("Couldn't read that picture."));
    reader.readAsDataURL(blob);
  });
}

function toBlob(canvas: HTMLCanvasElement, type: string, quality?: number): Promise<Blob | null> {
  return new Promise((resolve) => canvas.toBlob(resolve, type, quality));
}

/** A picture file as base64, shrunk to fit the engine's limits. Browser only. */
export async function preparePicture(file: File): Promise<string> {
  if (file.size > PICTURE_FILE_LIMIT) throw new PictureError("That file is too big. Pick a picture under 40 MB.");
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    throw new PictureError("That file isn't a picture Veil can use. Try a PNG or JPEG.");
  }
  try {
    const canvas = document.createElement("canvas");
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new PictureError("Couldn't prepare that picture.");
    for (const step of encodingPlan(bitmap.width, bitmap.height)) {
      canvas.width = step.w;
      canvas.height = step.h;
      // The pause screen is black: transparent parts are black there too.
      ctx.fillStyle = "#000";
      ctx.fillRect(0, 0, step.w, step.h);
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(bitmap, 0, 0, step.w, step.h);
      const blob = await toBlob(canvas, step.type, step.quality);
      if (blob && blob.size <= PAUSE_IMAGE_MAX_BYTES) return blobToBase64(blob);
    }
    throw new PictureError("Couldn't make that picture small enough. Try a simpler one.");
  } finally {
    bitmap.close();
  }
}

/** What the pause screen says (mirrors the engine's `pause_card_text`). */
export function pauseCardText(text: string, detail: string, hasPicture: boolean): { title: string; detail: string } {
  const title = text.trim();
  const d = detail.trim();
  return { title: !title && !d && !hasPicture ? "Be right back" : title, detail: d };
}
