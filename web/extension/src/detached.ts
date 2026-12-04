/** Les gestes de passkey hors du popup de la barre d'outils
 * (`docs/DEVERROUILLAGE.md`) : la fenêtre du système (Windows Hello, Touch
 * ID, le QR code d'un téléphone) ou la page relais du serveur (`relay.ts`)
 * prend le focus, et Chrome ferme un popup
 * qui le perd — la passkey partirait avec. Comme Bitwarden, on rejoue le
 * geste dans une petite fenêtre de l'extension, qui, elle, reste ouverte.
 * Ouverte comme une page (onglet, tests), l'extension fait le geste sur
 * place. */

/** Ce que la fenêtre détachée vient faire (`popup.html?action=…`). */
export type DetachedAction = "unlock-passkey" | "enroll-passkey" | "second-factor";

export function detachedAction(): DetachedAction | null {
  const a = new URLSearchParams(location.search).get("action");
  return a === "unlock-passkey" || a === "enroll-passkey" || a === "second-factor" ? a : null;
}

/** Sommes-nous le popup de la barre d'outils ? */
export function inToolbarPopup(): boolean {
  try {
    return chrome.extension.getViews({ type: "popup" }).includes(window);
  } catch {
    return false;
  }
}

/** Ouvre `popup.html` dans sa propre fenêtre pour `action`, puis referme le
 * popup. Même taille que le popup (440 × 600, `main.tsx`), cadre en plus. */
export async function openDetached(action: DetachedAction): Promise<void> {
  await chrome.windows.create({ url: chrome.runtime.getURL(`popup.html?action=${action}`), type: "popup", width: 460, height: 660, focused: true });
  window.close();
}

/** La fenêtre détachée a fait ce pour quoi elle était venue. */
export function closeDetached(): void {
  if (!detachedAction()) return;
  // Une page d'extension se retire par l'API des onglets ; `window.close()`
  // en recours.
  chrome.tabs.getCurrent((tab) => {
    if (tab?.id !== undefined) void chrome.tabs.remove(tab.id).catch(() => window.close());
    else window.close();
  });
}
