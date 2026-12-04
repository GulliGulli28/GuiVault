/** Les clés qui rouvrent l'extension verrouillée sans le mot de passe
 * maître (`docs/DEVERROUILLAGE.md`) : la user key scellée sous une clé tirée
 * d'une passkey (PRF de WebAuthn) ou d'un code PIN adossé au serveur. Pur,
 * sans stockage ni réseau.
 *
 * - Passkey : `K = HKDF-SHA256(prf, info = "guivault/v1/extension-unlock")`.
 * - PIN : `Argon2id(PIN, sel)` en 64 octets — les 32 premiers mêlés à la part
 *   du serveur, `K = HKDF-SHA256(p ‖ part, info = "guivault/v1/extension-pin")` ;
 *   les 32 suivants, le **vérificateur** que le serveur compare (il n'en garde
 *   que le SHA-256) avant de rendre sa part.
 * - Scellé : `seal(K, user_key, AAD = contexte ‖ "\0" ‖ user_id)` (XChaCha20-
 *   Poly1305, `crypto.ts`) : une enveloppe ne passe ni pour l'autre méthode,
 *   ni pour un autre compte. */
import { argon2idAsync } from "@noble/hashes/argon2.js";
import { hkdf } from "@noble/hashes/hkdf.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { concat, randomBytes, utf8 } from "./bytes";
import { open, seal } from "./crypto";

export const PASSKEY_CONTEXT = "guivault/v1/extension-unlock";
export const PIN_CONTEXT = "guivault/v1/extension-pin";
export type UnlockContext = typeof PASSKEY_CONTEXT | typeof PIN_CONTEXT;

/** Comme le mot de passe maître par défaut : 64 Mio, 3 passes. */
export const PIN_KDF = { m: 64 * 1024, t: 3, p: 1 } as const;
export const PIN_MIN_LENGTH = 6;
export const PIN_MAX_LENGTH = 32;

/** Au moins six caractères ; des chiffres conviennent, une phrase aussi. */
export function validPin(pin: string): boolean {
  const n = [...pin].length;
  return n >= PIN_MIN_LENGTH && n <= PIN_MAX_LENGTH && pin.trim() === pin;
}

function aad(context: UnlockContext, userId: string): Uint8Array {
  return concat(utf8.encode(context), new Uint8Array([0]), utf8.encode(userId));
}

export function sealUserKey(key: Uint8Array, userKey: Uint8Array, context: UnlockContext, userId: string): Uint8Array {
  return seal(key, userKey, aad(context, userId));
}

/** Lève si la clé, le contexte ou le compte ne vont pas. */
export function openUserKey(key: Uint8Array, sealed: Uint8Array, context: UnlockContext, userId: string): Uint8Array {
  return open(key, sealed, aad(context, userId));
}

export function extensionPasskeyKey(prf: Uint8Array): Uint8Array {
  return hkdf(sha256, prf, undefined, utf8.encode(PASSKEY_CONTEXT), 32);
}

export function newPinSalt(): Uint8Array {
  return randomBytes(16);
}

/** La part qu'on confie au serveur : tirée ici, elle n'ouvre rien seule. */
export function newPinShare(): Uint8Array {
  return randomBytes(32);
}

/** Argon2id du PIN : de quoi fabriquer la clé (avec la part du serveur) et
 * le vérificateur à lui présenter. */
export async function derivePin(pin: string, salt: Uint8Array): Promise<{ secret: Uint8Array; verifier: Uint8Array }> {
  const out = await argon2idAsync(utf8.encode(pin.normalize("NFC")), salt, { ...PIN_KDF, dkLen: 64 });
  const secret = out.slice(0, 32);
  const verifier = out.slice(32);
  out.fill(0);
  return { secret, verifier };
}

/** Le PIN gardé sous la user key, pour le réarmer après une ouverture par
 * mot de passe ou passkey (AAD : `guivault/v1/extension-pin-text\0` ‖ user_id). */
export function sealPinText(userKey: Uint8Array, pin: string, userId: string): Uint8Array {
  return seal(userKey, utf8.encode(pin), concat(utf8.encode("guivault/v1/extension-pin-text"), new Uint8Array([0]), utf8.encode(userId)));
}

export function openPinText(userKey: Uint8Array, sealed: Uint8Array, userId: string): string {
  return utf8.decode(open(userKey, sealed, concat(utf8.encode("guivault/v1/extension-pin-text"), new Uint8Array([0]), utf8.encode(userId))));
}

export function pinKey(secret: Uint8Array, share: Uint8Array): Uint8Array {
  const ikm = concat(secret, share);
  const key = hkdf(sha256, ikm, undefined, utf8.encode(PIN_CONTEXT), 32);
  ikm.fill(0);
  return key;
}
