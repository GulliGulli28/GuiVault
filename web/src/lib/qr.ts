/** Lire un QR code d'inscription TOTP (le texte est une URI `otpauth://`)
 * dans une image — fichier, collage, photo — ou dans l'image de la caméra
 * (`components/QrScanner.tsx`).
 *
 * jsQR rate les photos en pleine résolution : à 12 Mpx, le bord flou d'un
 * module s'étale sur des dizaines de pixels, plus que ses blocs de
 * binarisation. On lit donc l'image réduite, à quelques tailles. Le
 * `BarcodeDetector` du navigateur passe d'abord, là où il existe (Chrome
 * sous Android et macOS). */
import jsQR from "jsqr";

/** Les plus grands côtés essayés, dans l'ordre : l'image telle quelle si
 * elle est petite (capture d'écran), réduite sinon — 1000 px lit presque
 * toutes les photos ; plus grand pour un petit QR code dans une grande
 * photo, plus petit pour un QR code très flou. */
export function qrSizes(width: number, height: number): number[] {
  const side = Math.max(width, height);
  const reduced = [1000, 1600, 2400, 640].filter((s) => s < side);
  return side <= 2400 ? [side, ...reduced] : reduced;
}

interface Detector {
  detect(source: ImageBitmapSource): Promise<{ rawValue: string }[]>;
}
interface DetectorClass {
  new (options: { formats: string[] }): Detector;
  getSupportedFormats(): Promise<string[]>;
}

let detector: Promise<Detector | null> | null = null;

function nativeDetector(): Promise<Detector | null> {
  detector ??= (async () => {
    const Native = (globalThis as { BarcodeDetector?: DetectorClass }).BarcodeDetector;
    if (!Native) return null;
    try {
      return (await Native.getSupportedFormats()).includes("qr_code") ? new Native({ formats: ["qr_code"] }) : null;
    } catch {
      return null;
    }
  })();
  return detector;
}

export async function decodeQrImage(file: Blob): Promise<string | null> {
  const bitmap = await createImageBitmap(file);
  try {
    return await decodeQrSource(bitmap, bitmap.width, bitmap.height);
  } finally {
    bitmap.close();
  }
}

/** Une image déjà là : bitmap, ou la `<video>` de la caméra (une seule
 * taille par image, pour suivre le rythme). `null` : pas de QR code lu. */
export async function decodeQrSource(source: CanvasImageSource, width: number, height: number, sizes = qrSizes(width, height)): Promise<string | null> {
  if (!width || !height) return null;
  const native = await nativeDetector();
  if (native) {
    try {
      const found = await native.detect(source as ImageBitmapSource);
      if (found[0]?.rawValue) return found[0].rawValue;
    } catch {
      // jsQR ensuite.
    }
  }
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  for (const max of sizes) {
    const scale = Math.min(1, max / Math.max(width, height));
    canvas.width = Math.max(1, Math.round(width * scale));
    canvas.height = Math.max(1, Math.round(height * scale));
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(source, 0, 0, canvas.width, canvas.height);
    const data = ctx.getImageData(0, 0, canvas.width, canvas.height);
    const found = jsQR(data.data, data.width, data.height);
    if (found?.data) return found.data;
  }
  return null;
}

/** La caméra peut-elle s'ouvrir ici ? Pas dans l'extension : le popup se
 * ferme avant que le navigateur demande la permission. */
export function canScanQr(): boolean {
  return typeof navigator !== "undefined"
    && !!navigator.mediaDevices?.getUserMedia
    && window.isSecureContext
    && !/^(chrome|moz|safari-web)-extension:$/.test(location.protocol);
}
