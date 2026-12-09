/** Scanner un QR code avec la caméra (`lib/qr.ts`) : l'image de la caméra
 * arrière, lue quelques fois par seconde jusqu'au premier QR code
 * qu'`accept` prend. Rien n'est enregistré : les images restent dans la
 * page, la caméra s'éteint à la fermeture. */
import { useEffect, useRef, useState } from "react";
import { decodeQrSource } from "../lib/qr";
import { Modal } from "./ui";
import { t } from "../lib/i18n";

const EVERY_MS = 200;

export function QrScanner({ title, accept, rejected, onResult, onClose }: {
  title: string;
  /** Le QR code lu convient-il ? Sinon on continue, avec `rejected`. */
  accept: (text: string) => boolean;
  rejected: string;
  onResult: (text: string) => void;
  /** Stable (`useCallback`) : `Modal` rend le focus quand il change. */
  onClose: () => void;
}) {
  const video = useRef<HTMLVideoElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [wrong, setWrong] = useState(false);
  const done = useRef(onResult);
  done.current = onResult;
  const check = useRef(accept);
  check.current = accept;

  useEffect(() => {
    let stream: MediaStream | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopped = false;
    const scan = async () => {
      const v = video.current;
      if (stopped || !v) return;
      if (v.readyState >= v.HAVE_CURRENT_DATA) {
        const text = await decodeQrSource(v, v.videoWidth, v.videoHeight, [800]).catch(() => null);
        if (stopped) return;
        if (text && check.current(text)) {
          stopped = true;
          done.current(text);
          return;
        }
        if (text) setWrong(true);
      }
      timer = setTimeout(() => void scan(), EVERY_MS);
    };
    navigator.mediaDevices
      .getUserMedia({ video: { facingMode: { ideal: "environment" }, width: { ideal: 1280 }, height: { ideal: 720 } }, audio: false })
      .then(async (s) => {
        stream = s;
        if (stopped || !video.current) return;
        video.current.srcObject = s;
        await video.current.play().catch(() => {});
        void scan();
      })
      .catch((e: unknown) => {
        const name = e instanceof DOMException ? e.name : "";
        setError(
          name === "NotAllowedError" || name === "SecurityError" ? t("Accès à la caméra refusé : autorisez-le, puis réessayez.")
            : name === "NotFoundError" || name === "OverconstrainedError" ? t("Aucune caméra trouvée.")
              : name === "NotReadableError" ? t("La caméra est prise par une autre application.")
                : t("La caméra ne s'est pas ouverte."),
        );
      });
    return () => {
      stopped = true;
      clearTimeout(timer);
      stream?.getTracks().forEach((track) => track.stop());
    };
  }, []);

  return (
    <Modal title={title} onClose={onClose}>
      <div className="space-y-3">
        {error ? (
          <p className="callout callout-danger">{error}</p>
        ) : (
          <div className="relative overflow-hidden rounded-lg bg-black">
            <video ref={video} muted playsInline aria-label={t("Image de la caméra")} className="block aspect-[4/3] w-full object-cover" />
            <div aria-hidden className="pointer-events-none absolute left-1/2 top-1/2 aspect-square h-[66%] -translate-x-1/2 -translate-y-1/2 rounded-lg border-2 border-white/70" />
          </div>
        )}
        {!error && <p className="help-text">{wrong ? rejected : t("Visez le QR code : il est lu tout seul.")}</p>}
        <div className="flex justify-end">
          <button type="button" onClick={onClose} className="btn btn-ghost">{t("Annuler")}</button>
        </div>
      </div>
    </Modal>
  );
}
