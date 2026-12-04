/** Le relais WebAuthn de l'extension (`docs/DEVERROUILLAGE.md`, « Relais du
 * serveur ») : une page du serveur, `#/relay/<demande>`, fait le geste de
 * passkey **sur le domaine du serveur** — ce que les pages de l'extension
 * (`chrome-extension://…`) ne peuvent pas — et rend la réponse à
 * l'extension, qui l'a ouverte. Deux usages : signer le défi du second
 * facteur (comptes qui exigent leur clé de sécurité) et lire la PRF d'une
 * passkey du compte (un téléphone, que le gestionnaire de passkeys
 * n'accepte que pour un vrai domaine) pour déverrouiller l'extension.
 *
 * La réponse ne sort que par `window.postMessage` vers la page elle-même :
 * seul un script de la même fenêtre la lit — celui que l'extension y injecte
 * (`extension/src/relay.ts`). Une page tierce qui ouvrirait le relais n'en
 * reçoit rien. */
import { fromBase64, fromBase64Url, toBase64, toBase64Url } from "./bytes";
import { t } from "./i18n";

export const RELAY_RESULT = "guivault-relay-result";
export const RELAY_READY = "guivault-relay-ready";

export type RelayPurpose = "second-factor" | "unlock" | "enroll";

/** Ce que l'extension demande. Octets en base64. */
export interface RelayRequest {
  v: 1;
  purpose: RelayPurpose;
  /** Choisi par l'extension, rendu avec la réponse : un script qui attend
   * une autre demande ne la prend pas. */
  nonce: string;
  challenge: string;
  /** Absent : le domaine de la page. */
  rp_id?: string;
  /** Vide : passkeys découvrables (on choisit dans la liste). */
  allow: string[];
  /** Présent : la PRF de la passkey sur ce sel est rendue. */
  prf_salt?: string;
}

export interface RelayAssertion {
  credential_id: string;
  client_data_json: string;
  authenticator_data: string;
  signature: string;
  prf?: string;
}

export type RelayResult = ({ ok: true } & RelayAssertion) | { ok: false; error: "cancelled" | "no-prf" | "failed"; message?: string };

export function relayFragment(req: RelayRequest): string {
  return `#/relay/${toBase64Url(new TextEncoder().encode(JSON.stringify(req)))}`;
}

const B64 = /^[A-Za-z0-9+/]*={0,2}$/;
const isB64 = (s: unknown): s is string => typeof s === "string" && s.length <= 4096 && B64.test(s);

/** La demande d'un fragment, ou `null` si elle n'est pas bien formée. */
export function parseRelayRequest(encoded: string): RelayRequest | null {
  let raw: unknown;
  try {
    raw = JSON.parse(new TextDecoder().decode(fromBase64Url(encoded)));
  } catch {
    return null;
  }
  const r = raw as Partial<RelayRequest>;
  if (!r || r.v !== 1) return null;
  if (r.purpose !== "second-factor" && r.purpose !== "unlock" && r.purpose !== "enroll") return null;
  if (typeof r.nonce !== "string" || !/^[A-Za-z0-9_-]{16,64}$/.test(r.nonce)) return null;
  if (!isB64(r.challenge) || fromBase64(r.challenge).length < 16) return null;
  if (r.rp_id !== undefined && (typeof r.rp_id !== "string" || !/^[a-z0-9.-]{1,253}$/i.test(r.rp_id))) return null;
  if (!Array.isArray(r.allow) || r.allow.length > 64 || !r.allow.every(isB64)) return null;
  if (r.prf_salt !== undefined && (!isB64(r.prf_salt) || fromBase64(r.prf_salt).length !== 32)) return null;
  // Le second facteur ne demande pas de PRF, le déverrouillage en demande une.
  if ((r.purpose === "second-factor") === (r.prf_salt !== undefined)) return null;
  return { v: 1, purpose: r.purpose, nonce: r.nonce, challenge: r.challenge, rp_id: r.rp_id, allow: r.allow, prf_salt: r.prf_salt };
}

const buf = (b64: string): ArrayBuffer => fromBase64(b64).slice().buffer;
const bytes = (b: ArrayBuffer | ArrayBufferView): Uint8Array => (b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength));

/** Le geste lui-même, dans la page du serveur. */
export async function relayAssert(req: RelayRequest): Promise<RelayResult> {
  let got: PublicKeyCredential | null;
  try {
    got = (await navigator.credentials.get({
      publicKey: {
        challenge: buf(req.challenge),
        ...(req.rp_id ? { rpId: req.rp_id } : {}),
        allowCredentials: req.allow.map((id) => ({ type: "public-key" as const, id: buf(id) })),
        userVerification: "required",
        timeout: 120_000,
        ...(req.prf_salt ? { extensions: { prf: { eval: { first: buf(req.prf_salt) } } } as AuthenticationExtensionsClientInputs } : {}),
      },
    })) as PublicKeyCredential | null;
  } catch (e) {
    if (e instanceof DOMException && e.name === "NotAllowedError") return { ok: false, error: "cancelled" };
    return { ok: false, error: "failed", message: e instanceof Error ? e.message : String(e) };
  }
  if (!got) return { ok: false, error: "cancelled" };
  const response = got.response as AuthenticatorAssertionResponse;
  let prf: string | undefined;
  if (req.prf_salt) {
    const first = (got.getClientExtensionResults() as { prf?: { results?: { first?: BufferSource } } }).prf?.results?.first;
    if (!first) return { ok: false, error: "no-prf" };
    prf = toBase64(bytes(first as ArrayBuffer));
  }
  return {
    ok: true,
    credential_id: toBase64(bytes(got.rawId)),
    client_data_json: toBase64(bytes(response.clientDataJSON)),
    authenticator_data: toBase64(bytes(response.authenticatorData)),
    signature: toBase64(bytes(response.signature)),
    ...(prf ? { prf } : {}),
  };
}

/** Rend la réponse au script de l'extension : tout de suite, et de nouveau
 * quand il se signale (il a pu être injecté après). Rend la fonction qui
 * arrête d'écouter. */
export function deliverRelayResult(nonce: string, result: RelayResult): () => void {
  const post = () => window.postMessage({ type: RELAY_RESULT, nonce, result }, location.origin);
  const onMessage = (e: MessageEvent) => {
    if (e.source === window && e.data?.type === RELAY_READY && e.data.nonce === nonce) post();
  };
  window.addEventListener("message", onMessage);
  post();
  return () => window.removeEventListener("message", onMessage);
}

/** Le message d'erreur d'une réponse refusée, pour l'extension. */
export function relayErrorText(r: Extract<RelayResult, { ok: false }>): string {
  if (r.error === "cancelled") return t("Passkey : annulé, ou refusé par le navigateur.");
  if (r.error === "no-prf") return t("Cette passkey ne sait pas dériver de clé (extension PRF de WebAuthn). Essayez Windows Hello, le trousseau Apple, Google ou une clé de sécurité récente.");
  return r.message ? t("Passkey : {0}", r.message) : t("Passkey : échec.");
}
