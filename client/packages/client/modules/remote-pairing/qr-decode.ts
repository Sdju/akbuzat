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

export function isQrDetectionSupported(): boolean {
  return getBarcodeDetectorCtor() !== null;
}

export async function decodeQrFromImageFile(file: File): Promise<string> {
  const Ctor = getBarcodeDetectorCtor();
  if (!Ctor) {
    throw new Error("Браузер не поддерживает BarcodeDetector. Вставьте JSON-приглашение вручную.");
  }
  const bitmap = await createImageBitmap(file);
  try {
    const detector = new Ctor({ formats: ["qr_code"] });
    const codes = await detector.detect(bitmap);
    const value = codes.find((item) => item.rawValue)?.rawValue;
    if (!value) throw new Error("QR-код на изображении не найден");
    return value;
  } finally {
    bitmap.close();
  }
}

export async function scanQrFromVideo(
  video: HTMLVideoElement,
  signal: AbortSignal,
): Promise<string> {
  const Ctor = getBarcodeDetectorCtor();
  if (!Ctor) {
    throw new Error("Камерный сканер BarcodeDetector недоступен в этом браузере");
  }
  const detector = new Ctor({ formats: ["qr_code"] });
  while (!signal.aborted) {
    if (video.readyState >= 2) {
      const codes = await detector.detect(video);
      const value = codes.find((item) => item.rawValue)?.rawValue;
      if (value) return value;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error("Сканирование отменено");
}
