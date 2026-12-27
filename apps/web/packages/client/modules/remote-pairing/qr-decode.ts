import jsQR from "jsqr";

interface BarcodeDetectorResult {
  rawValue?: string;
}

interface BarcodeDetectorLike {
  detect(source: ImageBitmapSource): Promise<BarcodeDetectorResult[]>;
}

interface BarcodeDetectorConstructor {
  new (options?: { formats?: string[] }): BarcodeDetectorLike;
}

function getBarcodeDetectorCtor(): BarcodeDetectorConstructor | null {
  const globalCtor = (globalThis as { BarcodeDetector?: BarcodeDetectorConstructor })
    .BarcodeDetector;
  return typeof globalCtor === "function" ? globalCtor : null;
}

/**
 * QR scanning works in all modern browsers (Android Chrome via BarcodeDetector,
 * iOS Safari / Firefox via Canvas + jsQR fallback).
 */
export function isQrDetectionSupported(): boolean {
  return typeof document !== "undefined";
}

function decodeCanvasSource(
  source: HTMLVideoElement | HTMLImageElement | ImageBitmap,
  width: number,
  height: number,
): string | null {
  if (!width || !height) return null;
  const maxSide = 1280;
  const scale = Math.min(1, maxSide / Math.max(width, height));
  const targetW = Math.max(1, Math.round(width * scale));
  const targetH = Math.max(1, Math.round(height * scale));
  const canvas = document.createElement("canvas");
  canvas.width = targetW;
  canvas.height = targetH;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.drawImage(source, 0, 0, targetW, targetH);
  const imageData = ctx.getImageData(0, 0, targetW, targetH);
  const decoded = jsQR(imageData.data, targetW, targetH, { inversionAttempts: "attemptBoth" });
  return decoded?.data ?? null;
}

function loadImageFromFile(file: File): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      URL.revokeObjectURL(url);
      resolve(img);
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("Не удалось прочитать изображение"));
    };
    img.src = url;
  });
}

export async function decodeQrFromImageFile(file: File): Promise<string> {
  const Ctor = getBarcodeDetectorCtor();
  if (Ctor && typeof createImageBitmap === "function") {
    try {
      const bitmap = await createImageBitmap(file);
      try {
        const detector = new Ctor({ formats: ["qr_code"] });
        const codes = await detector.detect(bitmap);
        const value = codes.find((item) => item.rawValue)?.rawValue;
        if (value) return value;
      } finally {
        bitmap.close();
      }
    } catch {
      /* fall through to jsQR */
    }
  }
  const img = await loadImageFromFile(file);
  const value = decodeCanvasSource(img, img.naturalWidth, img.naturalHeight);
  if (!value) throw new Error("QR-код на изображении не найден");
  return value;
}

export async function scanQrFromVideo(
  video: HTMLVideoElement,
  signal: AbortSignal,
): Promise<string> {
  const Ctor = getBarcodeDetectorCtor();
  const detector = Ctor ? new Ctor({ formats: ["qr_code"] }) : null;
  while (!signal.aborted) {
    if (video.readyState >= 2 && video.videoWidth > 0 && video.videoHeight > 0) {
      if (detector) {
        try {
          const codes = await detector.detect(video);
          const value = codes.find((item) => item.rawValue)?.rawValue;
          if (value) return value;
        } catch {
          /* fall back to canvas decode below */
        }
      }
      const fallback = decodeCanvasSource(video, video.videoWidth, video.videoHeight);
      if (fallback) return fallback;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error("Сканирование отменено");
}
