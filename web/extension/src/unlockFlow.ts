/** Rouvrir l'extension verrouillée (`docs/DEVERROUILLAGE.md`) : le mot de
 * passe maître, une passkey propre à l'extension (PRF de WebAuthn) ou le
 * PIN. Les clés elles-mêmes sont dans `src/lib/unlockKeys.ts`, le stockage
 * dans `store.ts`. */
import { fromBase64, randomBytes, toBase64 } from "../../src/lib/bytes";
import { resumeWithPassword, resumeWithUserKey, type SessionState } from "../../src/lib/session";
import { unlockAccountWithUserKey } from "../../src/lib/crypto";
import { api, ApiError } from "../../src/lib/api";
import { derivePin, extensionPasskeyKey, newPinSalt, newPinShare, openPinText, openUserKey, PASSKEY_CONTEXT, PIN_CONTEXT, PIN_MIN_LENGTH, pinKey, sealPinText, sealUserKey, validPin } from "../../src/lib/unlockKeys";
import { t } from "../../src/lib/i18n";
import { relayPrf } from "./relay";
import { findPasskeyUnlock, loadPin, loadPinSetting, savePasskeyUnlock, savePin, savePinSetting, type LockedSession, type PasskeyUnlock } from "./store";

type Prf = { enabled?: boolean; results?: { first?: BufferSource } };

const bytes = (b: ArrayBuffer | ArrayBufferView): Uint8Array => (b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength));
const buf = (u: Uint8Array): ArrayBuffer => u.slice().buffer;

function prfOutput(cred: PublicKeyCredential): Uint8Array | null {
  const first = (cred.getClientExtensionResults() as { prf?: Prf }).prf?.results?.first;
  return first ? bytes(first as ArrayBuffer).slice() : null;
}

/** WebAuthn répond-il ici ? (Chromium : oui depuis une page d'extension ;
 * Firefox, à voir.) La PRF, elle, ne se sait qu'à l'essai. */
export function extensionPasskeysSupported(): boolean {
  return typeof window !== "undefined" && !!window.PublicKeyCredential && !!navigator.credentials?.create;
}

const NO_PRF = () =>
  t("Cette passkey ne sait pas dériver de clé (extension PRF de WebAuthn). Essayez Windows Hello, le trousseau Apple, Google ou une clé de sécurité récente.");

async function evaluatePrf(credentialId: ArrayBuffer, salt: Uint8Array): Promise<Uint8Array> {
  const got = (await navigator.credentials.get({
    publicKey: {
      challenge: buf(randomBytes(32)),
      allowCredentials: [{ type: "public-key", id: credentialId }],
      userVerification: "required",
      timeout: 120_000,
      extensions: { prf: { eval: { first: buf(salt) } } } as AuthenticationExtensionsClientInputs,
    },
  })) as PublicKeyCredential | null;
  const prf = got ? prfOutput(got) : null;
  if (!prf) throw new Error(NO_PRF());
  return prf;
}

/** Inscrit une passkey pour rouvrir cette extension (session ouverte, mot de
 * passe maître déjà vérifié par l'appelant). L'identifiant de site est celui
 * de l'extension : la passkey ne sert qu'ici, le serveur n'en sait rien. */
export async function enrollPasskey(state: SessionState, serverUrl: string): Promise<PasskeyUnlock> {
  const salt = randomBytes(32);
  const created = (await navigator.credentials.create({
    publicKey: {
      challenge: buf(randomBytes(32)),
      rp: { name: "GuiVault" },
      user: { id: buf(randomBytes(16)), name: state.user.email, displayName: state.user.email },
      pubKeyCredParams: [
        { type: "public-key", alg: -7 },
        { type: "public-key", alg: -8 },
        { type: "public-key", alg: -257 },
      ],
      authenticatorSelection: { residentKey: "discouraged", userVerification: "required" },
      attestation: "none",
      timeout: 120_000,
      extensions: { prf: { eval: { first: buf(salt) } } } as AuthenticationExtensionsClientInputs,
    },
  })) as PublicKeyCredential | null;
  if (!created) throw new Error(t("Création de la passkey annulée."));
  const ext = (created.getClientExtensionResults() as { prf?: Prf }).prf;
  if (!ext?.enabled && !ext?.results?.first) throw new Error(NO_PRF());
  // Certains authentificateurs ne rendent la PRF qu'à l'usage : un second
  // geste, sur cette passkey seulement.
  const prf = prfOutput(created) ?? (await evaluatePrf(created.rawId, salt));
  return saveEnrollment(state, serverUrl, toBase64(bytes(created.rawId)), salt, prf, false);
}

/** Inscrit une passkey **du compte** (sur le domaine du serveur : un
 * téléphone, que le gestionnaire de passkeys n'accepte que pour un vrai
 * domaine), lue par la page relais du serveur. Même enveloppe, même sel
 * propre à l'extension : la PRF de connexion du compte n'est pas celle-ci. */
export async function enrollAccountPasskey(state: SessionState, serverUrl: string): Promise<PasskeyUnlock> {
  const salt = randomBytes(32);
  const { credentialId, prf } = await relayPrf(serverUrl, "enroll", salt);
  return saveEnrollment(state, serverUrl, credentialId, salt, prf, true);
}

async function saveEnrollment(state: SessionState, serverUrl: string, credentialId: string, salt: Uint8Array, prf: Uint8Array, relay: boolean): Promise<PasskeyUnlock> {
  const key = extensionPasskeyKey(prf);
  prf.fill(0);
  const sealed = sealUserKey(key, state.account.userKey, PASSKEY_CONTEXT, state.user.id);
  key.fill(0);
  const entry: PasskeyUnlock = {
    serverUrl,
    userId: state.user.id,
    credentialId,
    salt: toBase64(salt),
    sealed: toBase64(sealed),
    createdAt: new Date().toISOString(),
    ...(relay ? { relay: true } : {}),
  };
  await savePasskeyUnlock(serverUrl, state.user.id, entry);
  return entry;
}

export async function forgetPasskey(serverUrl: string, userId: string) {
  await savePasskeyUnlock(serverUrl, userId, null);
}

/** Rouvre avec la passkey inscrite. Une user key qui ne va plus (clé du
 * compte changée) efface l'inscription : retour au mot de passe. */
export async function unlockWithPasskey(locked: LockedSession): Promise<SessionState> {
  const entry = await findPasskeyUnlock(locked.serverUrl, locked.user.id);
  if (!entry) throw new Error(t("Aucune passkey pour ce compte dans cette extension."));
  const prf = entry.relay
    ? (await relayPrf(locked.serverUrl, "unlock", fromBase64(entry.salt), entry.credentialId)).prf
    : await evaluatePrf(buf(fromBase64(entry.credentialId)), fromBase64(entry.salt));
  const key = extensionPasskeyKey(prf);
  prf.fill(0);
  let userKey: Uint8Array;
  try {
    userKey = openUserKey(key, fromBase64(entry.sealed), PASSKEY_CONTEXT, locked.user.id);
  } catch {
    await forgetPasskey(locked.serverUrl, locked.user.id);
    throw new Error(t("Cette passkey n'ouvre plus ce compte : utilisez le mot de passe maître, puis inscrivez-la de nouveau."));
  } finally {
    key.fill(0);
  }
  // L'enveloppe de la clé privée vérifie la user key : une clé du compte
  // changée depuis l'inscription ne l'ouvre pas.
  try {
    unlockAccountWithUserKey(userKey, fromBase64(locked.blobs.protected_private_key)).keypair.privateKey.fill(0);
  } catch {
    userKey.fill(0);
    await forgetPasskey(locked.serverUrl, locked.user.id);
    throw new Error(t("Cette passkey n'ouvre plus ce compte : utilisez le mot de passe maître, puis inscrivez-la de nouveau."));
  }
  return resumeWithUserKey(userKey, locked.blobs);
}

export function unlockWithPassword(locked: LockedSession, password: string): Promise<SessionState> {
  return resumeWithPassword(password, locked.blobs);
}

// ─── PIN (adossé au serveur) ────────────────────────────────────────────────

/** Arme le PIN pour la session ouverte : nouveau sel, nouvelle part confiée
 * au serveur (elle remplace l'ancienne), user key scellée en mémoire. */
async function armPin(state: SessionState, pin: string): Promise<void> {
  const salt = newPinSalt();
  const { secret, verifier } = await derivePin(pin, salt);
  const share = newPinShare();
  try {
    await api.setSessionPin(toBase64(verifier), toBase64(share));
    const key = pinKey(secret, share);
    const sealed = sealUserKey(key, state.account.userKey, PIN_CONTEXT, state.user.id);
    key.fill(0);
    await savePin({ userId: state.user.id, salt: toBase64(salt), sealed: toBase64(sealed) });
  } finally {
    secret.fill(0);
    share.fill(0);
    verifier.fill(0);
  }
}

/** Définit le PIN de ce compte dans cette extension (mot de passe maître
 * vérifié par l'appelant) : armé tout de suite, et gardé scellé sous la user
 * key pour être réarmé après chaque ouverture par mot de passe ou passkey. */
export async function setPin(state: SessionState, serverUrl: string, pin: string): Promise<void> {
  if (!validPin(pin)) throw new Error(t("Au moins {0} caractères.", PIN_MIN_LENGTH));
  await armPin(state, pin);
  await savePinSetting(serverUrl, state.user.id, { serverUrl, userId: state.user.id, sealedPin: toBase64(sealPinText(state.account.userKey, pin, state.user.id)) });
}

export async function removePin(state: SessionState, serverUrl: string): Promise<void> {
  await api.clearSessionPin().catch(() => {});
  await savePin(null);
  await savePinSetting(serverUrl, state.user.id, null);
}

/** Après une ouverture sans le PIN (connexion, mot de passe, passkey) : si ce
 * compte a un PIN et que cette session ne l'a pas encore, on le réarme. */
export async function rearmPin(state: SessionState, serverUrl: string): Promise<void> {
  const setting = await loadPinSetting(serverUrl, state.user.id);
  if (!setting) return;
  const current = await loadPin();
  if (current?.userId === state.user.id) return;
  let pin: string;
  try {
    pin = openPinText(state.account.userKey, fromBase64(setting.sealedPin), state.user.id);
  } catch {
    // Scellé sous une autre user key (clé du compte changée) : à redéfinir.
    await savePinSetting(serverUrl, state.user.id, null);
    return;
  }
  await armPin(state, pin);
}

export async function hasPin(locked: LockedSession): Promise<boolean> {
  return (await loadPin())?.userId === locked.user.id;
}

/** Rouvre avec le PIN : le serveur rend sa part contre le vérificateur, et
 * l'efface au 5ᵉ mauvais essai — le PIN de cette session est alors perdu,
 * le mot de passe maître le réarmera. */
export async function unlockWithPin(locked: LockedSession, pin: string): Promise<SessionState> {
  const seal = await loadPin();
  if (!seal || seal.userId !== locked.user.id) throw new Error(t("Pas de PIN pour cette session : utilisez le mot de passe maître."));
  const { secret, verifier } = await derivePin(pin, fromBase64(seal.salt));
  let share: Uint8Array;
  try {
    share = fromBase64((await api.unlockSessionPin(toBase64(verifier))).share);
  } catch (e) {
    secret.fill(0);
    if (e instanceof ApiError && (e.code === "pin_locked" || e.code === "no_pin")) await savePin(null);
    throw e;
  } finally {
    verifier.fill(0);
  }
  const key = pinKey(secret, share);
  secret.fill(0);
  share.fill(0);
  let userKey: Uint8Array;
  try {
    userKey = openUserKey(key, fromBase64(seal.sealed), PIN_CONTEXT, locked.user.id);
  } catch {
    await savePin(null);
    throw new Error(t("Ce PIN n'ouvre plus ce compte : utilisez le mot de passe maître."));
  } finally {
    key.fill(0);
  }
  return resumeWithUserKey(userKey, locked.blobs);
}
