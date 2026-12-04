/** Le relais WebAuthn du serveur, côté extension (`src/lib/relay.ts`,
 * `docs/DEVERROUILLAGE.md`) : ouvre `<serveur>/#/relay/<demande>` dans une
 * petite fenêtre, y injecte un script qui attend la réponse de la page
 * (`chrome.scripting`, permission d'hôte déjà là), puis ferme la fenêtre.
 * Fermer la fenêtre annule. À appeler hors du popup de la barre d'outils,
 * que la nouvelle fenêtre fermerait (`detached.ts`). */
import { fromBase64, randomBytes, toBase64, toBase64Url } from "../../src/lib/bytes";
import { RELAY_READY, RELAY_RESULT, relayErrorText, relayFragment, type RelayAssertion, type RelayRequest, type RelayResult } from "../../src/lib/relay";
import type { AssertionSigner } from "../../src/lib/securityKey";
import { t } from "../../src/lib/i18n";

/** Injecté dans la page du relais (monde isolé) : se signale, attend la
 * réponse à sa demande. Autonome : sérialisé par `executeScript`. */
function waitForRelay(nonce: string, resultType: string, readyType: string): Promise<unknown> {
  return new Promise((resolve) => {
    window.addEventListener("message", (e: MessageEvent) => {
      if (e.source === window && e.data?.type === resultType && e.data.nonce === nonce) resolve(e.data.result);
    });
    window.postMessage({ type: readyType, nonce }, location.origin);
  });
}

function tabComplete(tabId: number): Promise<void> {
  return new Promise((resolve) => {
    const onUpdated = (id: number, info: { status?: string }) => {
      if (id === tabId && info.status === "complete") {
        chrome.tabs.onUpdated.removeListener(onUpdated);
        resolve();
      }
    };
    chrome.tabs.onUpdated.addListener(onUpdated);
    chrome.tabs.get(tabId).then((tab) => {
      if (tab.status === "complete") {
        chrome.tabs.onUpdated.removeListener(onUpdated);
        resolve();
      }
    }).catch(() => {});
  });
}

export class RelayCancelled extends Error {
  constructor() {
    super(t("Passkey : annulé, ou refusé par le navigateur."));
  }
}

/** Fait faire le geste par la page du serveur. Rend la réponse, ou lève
 * `RelayCancelled` si l'on ferme la fenêtre ou annule. */
export async function relay(serverUrl: string, req: Omit<RelayRequest, "v" | "nonce">): Promise<RelayAssertion> {
  const full: RelayRequest = { v: 1, nonce: toBase64Url(randomBytes(18)), ...req };
  const win = await chrome.windows.create({ url: `${serverUrl.replace(/\/+$/, "")}/${relayFragment(full)}`, type: "popup", width: 480, height: 600, focused: true });
  const winId = win?.id;
  const tabId = win?.tabs?.[0]?.id;
  if (winId === undefined || tabId === undefined) throw new Error(t("Impossible d'ouvrir la fenêtre du serveur."));
  let onRemoved: ((id: number) => void) | undefined;
  const closed = new Promise<never>((_, reject) => {
    onRemoved = (id) => { if (id === winId) reject(new RelayCancelled()); };
    chrome.windows.onRemoved.addListener(onRemoved);
  });
  try {
    // Une page rechargée perd le script : on le remet tant que la fenêtre
    // est ouverte. Une page où l'on ne peut rien injecter (adresse du
    // serveur qui redirige ailleurs…) finit par une erreur.
    let failures = 0;
    for (;;) {
      await Promise.race([tabComplete(tabId), closed]);
      const attempt = chrome.scripting
        .executeScript({ target: { tabId }, func: waitForRelay, args: [full.nonce, RELAY_RESULT, RELAY_READY] })
        .then((r) => r[0]?.result as RelayResult | undefined);
      let result: RelayResult | undefined;
      try {
        result = await Promise.race([attempt, closed]);
      } catch (e) {
        if (e instanceof RelayCancelled) throw e;
        if (++failures >= 5) throw new Error(t("La page du serveur ne répond pas : est-il à jour ?"), { cause: e });
        await Promise.race([new Promise((r) => setTimeout(r, 500)), closed]);
        continue;
      }
      if (!result) continue;
      if (!result.ok) throw result.error === "cancelled" ? new RelayCancelled() : new Error(relayErrorText(result));
      const { ok: _ok, ...assertion } = result;
      return assertion;
    }
  } finally {
    if (onRemoved) chrome.windows.onRemoved.removeListener(onRemoved);
    closed.catch(() => {});
    void chrome.windows.remove(winId).catch(() => {});
  }
}

/** Le second facteur signé par le relais (`signSecondFactor`). */
export const relaySigner = (serverUrl: string): AssertionSigner => async (opts) => {
  const { prf: _prf, ...a } = await relay(serverUrl, { purpose: "second-factor", challenge: opts.challenge, rp_id: opts.rp_id, allow: opts.allow });
  return a;
};

/** La PRF d'une passkey du compte (déverrouillage) : `credentialId` absent,
 * on la choisit dans la liste. */
export async function relayPrf(serverUrl: string, purpose: "unlock" | "enroll", salt: Uint8Array, credentialId?: string): Promise<{ credentialId: string; prf: Uint8Array }> {
  const a = await relay(serverUrl, { purpose, challenge: toBase64(randomBytes(32)), allow: credentialId ? [credentialId] : [], prf_salt: toBase64(salt) });
  if (!a.prf) throw new Error(relayErrorText({ ok: false, error: "no-prf" }));
  return { credentialId: a.credential_id, prf: fromBase64(a.prf) };
}
