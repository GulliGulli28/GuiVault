/** Port TypeScript de `crates/guivault-crypto` — la même hiérarchie de clés,
 * les mêmes formats binaires, pour que le navigateur lise et écrive ce que
 * Guiterm produit (et réciproquement). Les vecteurs de `crypto.test.ts` sont
 * générés par le crate Rust : c'est ce qui tient les deux implémentations
 * ensemble.
 *
 * ```text
 * mot de passe maître ─Argon2id(sel)─▶ master key
 *        ├─ HKDF("guivault/v1/enc")  ─▶ stretched key ─enveloppe─▶ user key
 *        └─ HKDF("guivault/v1/auth") ─▶ auth key (envoyée au serveur)
 * user key ─enveloppe─▶ clé privée X25519 ◀─déscelle─ vault key ─enveloppe(AAD)─▶ items
 * ```
 *
 * Formats (octet de version `0x01` en tête) :
 * - enveloppe symétrique : `0x01 ‖ nonce(24) ‖ XChaCha20-Poly1305(…)‖tag`
 * - boîte scellée : `0x01 ‖ pk_éphémère(32) ‖ XSalsa20-Poly1305(…)‖tag`
 *   (crypto_box_seal de libsodium : nonce = BLAKE2b-24(pk_éph ‖ pk_dest)).
 *
 * Tout ici tourne côté client. Le serveur ne reçoit que `auth key` et des
 * enveloppes. */
import { argon2idAsync } from "@noble/hashes/argon2.js";
import { hkdf } from "@noble/hashes/hkdf.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { blake2b } from "@noble/hashes/blake2.js";
import { xchacha20poly1305 } from "@noble/ciphers/chacha.js";
import { xsalsa20poly1305, hsalsa } from "@noble/ciphers/salsa.js";
import { x25519 } from "@noble/curves/ed25519.js";
import { concat, randomBytes, toHex, utf8 } from "./bytes";

export const KEY_LEN = 32;
export const SALT_LEN = 16;
export const NONCE_LEN = 24;
export const TAG_LEN = 16;
const FORMAT_V1 = 0x01;
/** Enveloppe de vault key authentifiée (`wrapVaultKey`). */
const FORMAT_V2 = 0x02;

export class CryptoError extends Error {
  constructor(public readonly kind: "format" | "decrypt" | "kdf", message: string) {
    super(message);
  }
}

export interface KdfParams {
  m_cost: number;
  t_cost: number;
  p_cost: number;
}

/** ~64 MiB, 3 passes : les valeurs de `KdfParams::default()` côté Rust. */
export const DEFAULT_KDF: KdfParams = { m_cost: 65536, t_cost: 3, p_cost: 1 };

/** Les bornes de `KdfParams::is_sane` côté Rust. Ce sont les paramètres que
 * le serveur renvoie au prelogin : un serveur compromis qui répondrait
 * `m_cost = 8, t_cost = 1` obtiendrait une clé d'auth assez bon marché pour
 * casser le mot de passe maître hors ligne. Plancher = minimum de l'OWASP
 * pour Argon2id (19 MiB, 2 passes) ; le plafond évite de figer l'onglet. */
export function kdfParamsSane(p: KdfParams): boolean {
  const within = (v: number, lo: number, hi: number) => Number.isInteger(v) && v >= lo && v <= hi;
  return within(p.m_cost, 19_456, 1_048_576) && within(p.t_cost, 2, 10) && within(p.p_cost, 1, 8);
}

/** Avant tout calcul : rien n'est dérivé, donc rien n'est envoyé. */
function requireSaneKdf(p: KdfParams) {
  if (!kdfParamsSane(p)) {
    throw new CryptoError(
      "kdf",
      `Paramètres de dérivation refusés (Argon2id m=${p.m_cost} Kio, t=${p.t_cost}, p=${p.p_cost}) : hors des bornes acceptées. ` +
        "Le serveur est peut-être compromis ou mal configuré — rien n'a été envoyé.",
    );
  }
}

// ─── Enveloppe symétrique ────────────────────────────────────────────────────

export function seal(key: Uint8Array, plaintext: Uint8Array, aad: Uint8Array): Uint8Array {
  const nonce = randomBytes(NONCE_LEN);
  const ct = xchacha20poly1305(key, nonce, aad).encrypt(plaintext);
  return concat(new Uint8Array([FORMAT_V1]), nonce, ct);
}

/** Échoue sans distinguer mauvaise clé, mauvais AAD et données altérées. */
export function open(key: Uint8Array, blob: Uint8Array, aad: Uint8Array): Uint8Array {
  if (blob.length < 1 + NONCE_LEN + TAG_LEN || blob[0] !== FORMAT_V1) {
    throw new CryptoError("format", "enveloppe illisible (format ou version inconnus)");
  }
  const nonce = blob.subarray(1, 1 + NONCE_LEN);
  const ct = blob.subarray(1 + NONCE_LEN);
  try {
    return xchacha20poly1305(key, nonce, aad).decrypt(ct);
  } catch {
    throw new CryptoError("decrypt", "déchiffrement refusé : clé ou données incorrectes");
  }
}

// ─── Dérivation depuis le mot de passe maître ───────────────────────────────

export interface MasterKey {
  /** Enveloppe la user key. Ne quitte jamais le client. */
  stretchedKey: Uint8Array;
  /** Preuve de possession présentée au serveur à la place du mot de passe. */
  authKey: Uint8Array;
}

/** Argon2id puis les deux sous-clés HKDF. Asynchrone : Argon2 sur 64 MiB
 * prend une à deux secondes dans un navigateur, et la variante `Async` de
 * noble rend la main régulièrement pour ne pas figer l'interface.
 * `keyFile` : les 32 octets du fichier clé d'un coffre local
 * (`keyFile.ts`) — la stretched key vient alors de la clé maître **et**
 * du fichier (`stretched_key_with_key_file` côté Rust). */
export async function deriveMasterKey(password: string, salt: Uint8Array, params: KdfParams, keyFile?: Uint8Array | null): Promise<MasterKey> {
  requireSaneKdf(params);
  let master: Uint8Array;
  try {
    master = await argon2idAsync(utf8.encode(password), salt, {
      m: params.m_cost,
      t: params.t_cost,
      p: params.p_cost,
      dkLen: KEY_LEN,
    });
  } catch (e) {
    throw new CryptoError("kdf", `dérivation de clé impossible : ${e instanceof Error ? e.message : e}`);
  }
  const expand = (info: string) => hkdf(sha256, master, undefined, utf8.encode(info), KEY_LEN);
  let stretchedKey: Uint8Array;
  if (keyFile) {
    if (keyFile.length !== KEY_LEN) throw new CryptoError("format", "clé de fichier de taille inattendue");
    const ikm = concat(master, keyFile);
    stretchedKey = hkdf(sha256, ikm, undefined, utf8.encode("guivault/v1/enc+key-file"), KEY_LEN);
    ikm.fill(0);
  } else {
    stretchedKey = expand("guivault/v1/enc");
  }
  const out = { stretchedKey, authKey: expand("guivault/v1/auth") };
  master.fill(0);
  return out;
}

// ─── Clés publiques : partage ───────────────────────────────────────────────

export interface KeyPair {
  publicKey: Uint8Array;
  privateKey: Uint8Array;
}

export function generateKeyPair(): KeyPair {
  const privateKey = x25519.utils.randomSecretKey();
  return { publicKey: x25519.getPublicKey(privateKey), privateKey };
}

/** Lecture petit-boutiste, celle que Salsa20 attend quels que soient les mots
 * de la machine (noble fait pareil avec `swap32IfBE`). */
function words(bytes: Uint8Array): Uint32Array {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = new Uint32Array(bytes.length / 4);
  for (let i = 0; i < out.length; i++) out[i] = v.getUint32(i * 4, true);
  return out;
}

function wordsToBytes(w: Uint32Array): Uint8Array {
  const out = new Uint8Array(w.length * 4);
  const v = new DataView(out.buffer);
  for (let i = 0; i < w.length; i++) v.setUint32(i * 4, w[i], true);
  return out;
}

const SIGMA = words(utf8.encode("expand 32-byte k"));

/** `crypto_box_beforenm` : HSalsa20(secret X25519, nonce nul). */
function boxKey(privateKey: Uint8Array, publicKey: Uint8Array): Uint8Array {
  const shared = x25519.getSharedSecret(privateKey, publicKey);
  const out = new Uint32Array(8);
  hsalsa(SIGMA, words(shared), words(new Uint8Array(16)), out);
  shared.fill(0);
  return wordsToBytes(out);
}

function sealedBoxNonce(ephemeralPk: Uint8Array, recipientPk: Uint8Array): Uint8Array {
  return blake2b(concat(ephemeralPk, recipientPk), { dkLen: NONCE_LEN });
}

/** Boîte scellée libsodium vers `recipient`, préfixée de l'octet de version. */
export function sealFor(recipientPk: Uint8Array, plaintext: Uint8Array): Uint8Array {
  const eph = generateKeyPair();
  const key = boxKey(eph.privateKey, recipientPk);
  const ct = xsalsa20poly1305(key, sealedBoxNonce(eph.publicKey, recipientPk)).encrypt(plaintext);
  eph.privateKey.fill(0);
  key.fill(0);
  return concat(new Uint8Array([FORMAT_V1]), eph.publicKey, ct);
}

export function unseal(keypair: KeyPair, blob: Uint8Array): Uint8Array {
  if (blob.length < 1 + 32 + TAG_LEN || blob[0] !== FORMAT_V1) {
    throw new CryptoError("format", "boîte scellée illisible (format ou version inconnus)");
  }
  const ephemeralPk = blob.subarray(1, 33);
  const ct = blob.subarray(33);
  const key = boxKey(keypair.privateKey, ephemeralPk);
  try {
    return xsalsa20poly1305(key, sealedBoxNonce(ephemeralPk, keypair.publicKey)).decrypt(ct);
  } catch {
    throw new CryptoError("decrypt", "déchiffrement refusé : clé ou données incorrectes");
  } finally {
    key.fill(0);
  }
}

/** Empreinte lisible d'une clé publique : 16 octets de SHA-256 en groupes de
 * quatre hexadécimaux — celle que Guiterm affiche, à comparer hors bande. */
export function fingerprint(publicKey: Uint8Array): string {
  const h = sha256(publicKey).subarray(0, 16);
  const parts: string[] = [];
  for (let i = 0; i < 16; i += 2) parts.push(toHex(h.subarray(i, i + 2)));
  return parts.join("-");
}

// ─── Compte ─────────────────────────────────────────────────────────────────

const AAD_USER_KEY = utf8.encode("guivault/v1/user-key");
const AAD_PRIVATE_KEY = utf8.encode("guivault/v1/private-key");

export interface AccountMaterial {
  kdf: KdfParams;
  kdfSalt: Uint8Array;
  authKey: Uint8Array;
  protectedUserKey: Uint8Array;
  publicKey: Uint8Array;
  protectedPrivateKey: Uint8Array;
}

/** Le compte déverrouillé : en mémoire seulement, jamais persisté. */
export interface UnlockedAccount {
  userKey: Uint8Array;
  keypair: KeyPair;
}

/** `keyFile` : un coffre local qui s'ouvre avec le mot de passe **et** ce
 * fichier clé. */
export async function createAccount(password: string, keyFile?: Uint8Array | null): Promise<{ material: AccountMaterial; account: UnlockedAccount }> {
  const kdf = DEFAULT_KDF;
  const kdfSalt = randomBytes(SALT_LEN);
  const master = await deriveMasterKey(password, kdfSalt, kdf, keyFile);
  const userKey = randomBytes(KEY_LEN);
  const keypair = generateKeyPair();
  const material: AccountMaterial = {
    kdf,
    kdfSalt,
    authKey: master.authKey,
    protectedUserKey: seal(master.stretchedKey, userKey, AAD_USER_KEY),
    publicKey: keypair.publicKey,
    protectedPrivateKey: seal(userKey, keypair.privateKey, AAD_PRIVATE_KEY),
  };
  master.stretchedKey.fill(0);
  return { material, account: { userKey, keypair } };
}

/** Un mauvais mot de passe échoue ici (tag AEAD) — le serveur l'aura déjà
 * refusé sur la clé d'auth, sauf s'il ment. */
export function unlockAccount(stretchedKey: Uint8Array, protectedUserKey: Uint8Array, protectedPrivateKey: Uint8Array): UnlockedAccount {
  return unlockAccountWithUserKey(open(stretchedKey, protectedUserKey, AAD_USER_KEY), protectedPrivateKey);
}

/** Le compte à partir de la user key elle-même (connexion par passkey : elle
 * vient de l'enveloppe que la PRF rouvre). */
export function unlockAccountWithUserKey(userKey: Uint8Array, protectedPrivateKey: Uint8Array): UnlockedAccount {
  if (userKey.length !== KEY_LEN) throw new CryptoError("format", "user key de taille inattendue");
  const privateKey = open(userKey, protectedPrivateKey, AAD_PRIVATE_KEY);
  if (privateKey.length !== KEY_LEN) throw new CryptoError("format", "clé privée de taille inattendue");
  return { userKey, keypair: { privateKey, publicKey: x25519.getPublicKey(privateKey) } };
}

export interface RekeyMaterial {
  kdf: KdfParams;
  kdfSalt: Uint8Array;
  authKey: Uint8Array;
  protectedUserKey: Uint8Array;
}

/** Changement de mot de passe (ou de fichier clé, pour un coffre local) :
 * seule la user key est ré-enveloppée. */
export async function rekeyAccount(account: UnlockedAccount, newPassword: string, keyFile?: Uint8Array | null): Promise<RekeyMaterial> {
  const kdf = DEFAULT_KDF;
  const kdfSalt = randomBytes(SALT_LEN);
  const master = await deriveMasterKey(newPassword, kdfSalt, kdf, keyFile);
  const out = { kdf, kdfSalt, authKey: master.authKey, protectedUserKey: seal(master.stretchedKey, account.userKey, AAD_USER_KEY) };
  master.stretchedKey.fill(0);
  return out;
}

// ─── Vaults et items ────────────────────────────────────────────────────────

const VAULT_KEY_CONTEXT = utf8.encode("guivault/v2/vault-key");
/** Même enveloppe, remise à un contact d'urgence (`wrapEmergencyKey`). */
const EMERGENCY_KEY_CONTEXT = utf8.encode("guivault/v2/emergency-key");
/** La clé propre d'un élément à lecture restreinte (`wrapItemKey`). */
const ITEM_KEY_CONTEXT = utf8.encode("guivault/v2/item-key");
/** La même, remise à un contact d'urgence (`wrapEmergencyItemKey`). */
const EMERGENCY_ITEM_KEY_CONTEXT = utf8.encode("guivault/v2/emergency-item-key");

/** X25519 entre sa clé privée et la clé publique de l'autre (le même secret
 * des deux côtés), puis HKDF avec les deux clés publiques — expéditeur puis
 * destinataire. `context` sépare les usages (membre, urgence).
 * `vault_envelope_key` côté Rust. */
function vaultEnvelopeKey(context: Uint8Array, ownPrivate: Uint8Array, otherPublic: Uint8Array, senderPk: Uint8Array, recipientPk: Uint8Array): Uint8Array {
  let shared: Uint8Array;
  try {
    shared = x25519.getSharedSecret(ownPrivate, otherPublic);
  } catch {
    throw new CryptoError("decrypt", "clé publique d'expéditeur invalide");
  }
  // Une clé publique d'ordre faible donne un secret nul, connu de tous.
  if (shared.every((b) => b === 0)) throw new CryptoError("decrypt", "clé publique d'expéditeur invalide");
  const key = hkdf(sha256, shared, undefined, concat(context, senderPk, recipientPk), KEY_LEN);
  shared.fill(0);
  return key;
}

function vaultEnvelopeAad(context: Uint8Array, vaultId: string): Uint8Array {
  return concat(context, new Uint8Array([0]), utf8.encode(vaultId));
}

function wrapFormat2(context: Uint8Array, sender: KeyPair, recipientPk: Uint8Array, vaultId: string, vaultKey: Uint8Array): Uint8Array {
  const key = vaultEnvelopeKey(context, sender.privateKey, recipientPk, sender.publicKey, recipientPk);
  try {
    return concat(new Uint8Array([FORMAT_V2]), sender.publicKey, seal(key, vaultKey, vaultEnvelopeAad(context, vaultId)));
  } finally {
    key.fill(0);
  }
}

function unwrapFormat2(context: Uint8Array, account: UnlockedAccount, vaultId: string, wrapped: Uint8Array): UnwrappedVaultKey {
  if (wrapped[0] !== FORMAT_V2 || wrapped.length <= 33) throw new CryptoError("format", "enveloppe de vault key illisible (format ou version inconnus)");
  const sender = wrapped.slice(1, 33);
  const k = vaultEnvelopeKey(context, account.keypair.privateKey, sender, sender, account.keypair.publicKey);
  let key: Uint8Array;
  try {
    key = open(k, wrapped.subarray(33), vaultEnvelopeAad(context, vaultId));
  } finally {
    k.fill(0);
  }
  if (key.length !== KEY_LEN) throw new CryptoError("format", "vault key de taille inattendue");
  return { key, sender };
}

/** Enveloppe une vault key pour un membre, format 2 :
 * `0x02 ‖ clé publique de l'expéditeur (32) ‖ enveloppe symétrique` — seul
 * le détenteur de la clé privée de l'expéditeur a pu la produire, et elle ne
 * vaut que pour ce vault (AAD). Le format 1, une boîte scellée anonyme, se
 * lit encore mais ne s'écrit plus : n'importe qui connaissant la clé
 * publique du destinataire — le serveur compris — pouvait en fabriquer une. */
export function wrapVaultKey(sender: KeyPair, recipientPk: Uint8Array, vaultId: string, vaultKey: Uint8Array): Uint8Array {
  return wrapFormat2(VAULT_KEY_CONTEXT, sender, recipientPk, vaultId, vaultKey);
}

/** Une vault key ouverte, et la clé publique de qui l'a enveloppée — `null`
 * pour le format 1 (anonyme). */
export interface UnwrappedVaultKey {
  key: Uint8Array;
  sender: Uint8Array | null;
}

export function unwrapVaultKey(account: UnlockedAccount, vaultId: string, wrapped: Uint8Array): UnwrappedVaultKey {
  if (wrapped[0] !== FORMAT_V1) return unwrapFormat2(VAULT_KEY_CONTEXT, account, vaultId, wrapped);
  const key = unseal(account.keypair, wrapped);
  if (key.length !== KEY_LEN) throw new CryptoError("format", "vault key de taille inattendue");
  return { key, sender: null };
}

/** La vault key remise à un contact d'urgence : même format 2, sous le
 * contexte `"guivault/v2/emergency-key"` — le serveur ne peut pas la faire
 * passer pour une enveloppe de membre (ce qui ouvrirait le vault sans
 * attendre). `wrap_emergency_key` côté Rust. */
export function wrapEmergencyKey(sender: KeyPair, recipientPk: Uint8Array, vaultId: string, vaultKey: Uint8Array): Uint8Array {
  return wrapFormat2(EMERGENCY_KEY_CONTEXT, sender, recipientPk, vaultId, vaultKey);
}

export function unwrapEmergencyKey(account: UnlockedAccount, vaultId: string, wrapped: Uint8Array): UnwrappedVaultKey {
  return unwrapFormat2(EMERGENCY_KEY_CONTEXT, account, vaultId, wrapped);
}

/** La clé propre d'un élément à lecture restreinte (`docs/DROITS.md`),
 * enveloppée pour un lecteur : même format 2, sous le contexte
 * `"guivault/v2/item-key"`, liée au vault **et** à l'élément.
 * `wrap_item_key` côté Rust. */
export function wrapItemKey(sender: KeyPair, recipientPk: Uint8Array, vaultId: string, itemId: string, itemKey: Uint8Array): Uint8Array {
  return wrapFormat2(ITEM_KEY_CONTEXT, sender, recipientPk, `${vaultId}\0${itemId}`, itemKey);
}

export function unwrapItemKey(account: UnlockedAccount, vaultId: string, itemId: string, wrapped: Uint8Array): UnwrappedVaultKey {
  return unwrapFormat2(ITEM_KEY_CONTEXT, account, `${vaultId}\0${itemId}`, wrapped);
}

/** La clé propre d'un élément restreint, remise à un contact d'urgence du
 * propriétaire : contexte `"guivault/v2/emergency-item-key"`, ni enveloppe
 * de lecteur ni enveloppe d'un autre élément. `wrap_emergency_item_key`
 * côté Rust. */
export function wrapEmergencyItemKey(sender: KeyPair, recipientPk: Uint8Array, vaultId: string, itemId: string, itemKey: Uint8Array): Uint8Array {
  return wrapFormat2(EMERGENCY_ITEM_KEY_CONTEXT, sender, recipientPk, `${vaultId}\0${itemId}`, itemKey);
}

export function unwrapEmergencyItemKey(account: UnlockedAccount, vaultId: string, itemId: string, wrapped: Uint8Array): UnwrappedVaultKey {
  return unwrapFormat2(EMERGENCY_ITEM_KEY_CONTEXT, account, `${vaultId}\0${itemId}`, wrapped);
}

/** `"guivault/v1/item\0" ‖ vault_id ‖ "\0" ‖ item_id ‖ "\0" ‖ item_type` : le
 * serveur ne peut ni déplacer un item ni changer son type sans que ça se
 * voie. */
export function itemAad(vaultId: string, itemId: string, itemType: string): Uint8Array {
  return utf8.encode(`guivault/v1/item\0${vaultId}\0${itemId}\0${itemType}`);
}

export function sealItem(vaultKey: Uint8Array, vaultId: string, itemId: string, itemType: string, plaintext: Uint8Array): Uint8Array {
  return seal(vaultKey, plaintext, itemAad(vaultId, itemId, itemType));
}

export function openItem(vaultKey: Uint8Array, vaultId: string, itemId: string, itemType: string, blob: Uint8Array): Uint8Array {
  return open(vaultKey, blob, itemAad(vaultId, itemId, itemType));
}

export function sealVaultName(vaultKey: Uint8Array, vaultId: string, name: string): Uint8Array {
  return seal(vaultKey, utf8.encode(name), itemAad(vaultId, "", "vault-name"));
}

/** Le nom d'un groupe du vault (`GROUP_NAME_TYPE` côté Rust) : scellé
 * comme un item d'id celui du groupe et de type `vault-group`, refusé comme
 * type d'item. */
export const GROUP_NAME_TYPE = "vault-group";

export function sealGroupName(vaultKey: Uint8Array, vaultId: string, groupId: string, name: string): Uint8Array {
  return seal(vaultKey, utf8.encode(name), itemAad(vaultId, groupId, GROUP_NAME_TYPE));
}

export function openGroupName(vaultKey: Uint8Array, vaultId: string, groupId: string, blob: Uint8Array): string {
  return utf8.decode(open(vaultKey, blob, itemAad(vaultId, groupId, GROUP_NAME_TYPE)));
}

export function openVaultName(vaultKey: Uint8Array, vaultId: string, blob: Uint8Array): string {
  return utf8.decode(open(vaultKey, blob, itemAad(vaultId, "", "vault-name")));
}

/** Les réglages synchronisés (JSON) : sous la user key, que seul le compte
 * ouvre — `seal_user_settings` côté Rust. */
const AAD_USER_SETTINGS = utf8.encode("guivault/v1/user-settings");

export function sealUserSettings(userKey: Uint8Array, json: string): Uint8Array {
  return seal(userKey, utf8.encode(json), AAD_USER_SETTINGS);
}

export function openUserSettings(userKey: Uint8Array, blob: Uint8Array): string {
  return utf8.decode(open(userKey, blob, AAD_USER_SETTINGS));
}

// ─── Partage éphémère (liens) ───────────────────────────────────────────────

/** Octets de secret d'un lien : dans le fragment de l'URL (`#…`), que le
 * navigateur n'envoie jamais au serveur. */
export const SEND_SECRET_LEN = 16;

/** `enc` chiffre le contenu ; `access` se présente au serveur pour obtenir
 * le chiffré — il n'en garde que le SHA-256 (`sendAccessHash`). */
export interface SendKeys {
  enc: Uint8Array;
  access: Uint8Array;
}

/** Le mot de passe facultatif d'un lien : Argon2id (mêmes bornes que le mot
 * de passe maître : les paramètres viennent du serveur) sur le sel du lien,
 * puis HKDF — `send_password_key` côté Rust. */
export async function sendPasswordKey(password: string, salt: Uint8Array, params: KdfParams): Promise<Uint8Array> {
  requireSaneKdf(params);
  let master: Uint8Array;
  try {
    master = await argon2idAsync(utf8.encode(password), salt, { m: params.m_cost, t: params.t_cost, p: params.p_cost, dkLen: KEY_LEN });
  } catch (e) {
    throw new CryptoError("kdf", `dérivation de clé impossible : ${e instanceof Error ? e.message : e}`);
  }
  const key = hkdf(sha256, master, undefined, utf8.encode("guivault/v1/send/password"), KEY_LEN);
  master.fill(0);
  return key;
}

/** Le mot de passe entre dans les deux clés : le lien seul n'ouvre rien. */
export function sendKeys(secret: Uint8Array, passwordKey?: Uint8Array): SendKeys {
  if (secret.length < SEND_SECRET_LEN) throw new CryptoError("format", "secret de lien trop court");
  const ikm = passwordKey ? concat(secret, passwordKey) : secret.slice();
  const out = {
    enc: hkdf(sha256, ikm, undefined, utf8.encode("guivault/v1/send/enc"), KEY_LEN),
    access: hkdf(sha256, ikm, undefined, utf8.encode("guivault/v1/send/access"), KEY_LEN),
  };
  ikm.fill(0);
  return out;
}

/** Ce que le serveur garde de la clé d'accès (`token_hash`). */
export function sendAccessHash(keys: SendKeys): Uint8Array {
  return sha256(keys.access);
}

const sendAad = (context: string, sendId: string) => utf8.encode(`${context}\0${sendId}`);

export function sealSend(keys: SendKeys, sendId: string, plaintext: Uint8Array): Uint8Array {
  return seal(keys.enc, plaintext, sendAad("guivault/v1/send", sendId));
}

export function openSend(keys: SendKeys, sendId: string, blob: Uint8Array): Uint8Array {
  return open(keys.enc, blob, sendAad("guivault/v1/send", sendId));
}

/** Ce que l'auteur garde pour lui (nom, secret du lien) : sous sa user key. */
export function sealSendOwner(userKey: Uint8Array, sendId: string, json: string): Uint8Array {
  return seal(userKey, utf8.encode(json), sendAad("guivault/v1/send-owner", sendId));
}

export function openSendOwner(userKey: Uint8Array, sendId: string, blob: Uint8Array): string {
  return utf8.decode(open(userKey, blob, sendAad("guivault/v1/send-owner", sendId)));
}

// ─── Connexion par passkey (`guivault_crypto`, `docs/PASSKEYS.md`) ──────────

/** Le sel donné à la PRF de WebAuthn : fixe. */
export function passkeyPrfSalt(): Uint8Array {
  return sha256(utf8.encode("guivault/v1/passkey-prf"));
}

/** La clé tirée de la sortie PRF de la passkey. */
export function passkeyKey(prfOutput: Uint8Array): Uint8Array {
  if (prfOutput.length < KEY_LEN) throw new CryptoError("format", "sortie PRF trop courte");
  return hkdf(sha256, prfOutput, undefined, utf8.encode("guivault/v1/passkey-key"), KEY_LEN);
}

const passkeyAad = (credentialId: Uint8Array) => concat(utf8.encode("guivault/v1/passkey-user-key\0"), credentialId);

export function sealPasskeyUserKey(key: Uint8Array, credentialId: Uint8Array, userKey: Uint8Array): Uint8Array {
  return seal(key, userKey, passkeyAad(credentialId));
}

export function openPasskeyUserKey(key: Uint8Array, credentialId: Uint8Array, blob: Uint8Array): Uint8Array {
  return open(key, blob, passkeyAad(credentialId));
}

/** Un morceau du fichier d'un lien (`kind: "file"`), sous la clé du lien, lié
 * à sa place comme ceux des pièces jointes (`seal_send_chunk`). */
const sendChunkAad = (sendId: string, index: number, last: boolean) => utf8.encode(`guivault/v1/send-file\0${sendId}\0${index}\0${last ? 1 : 0}`);

export function sealSendChunk(keys: SendKeys, sendId: string, index: number, last: boolean, plaintext: Uint8Array): Uint8Array {
  return seal(keys.enc, plaintext, sendChunkAad(sendId, index, last));
}

export function openSendChunk(keys: SendKeys, sendId: string, index: number, last: boolean, blob: Uint8Array): Uint8Array {
  return open(keys.enc, blob, sendChunkAad(sendId, index, last));
}

// ─── Pièces jointes (`guivault_crypto::attachment`) ─────────────────────────
//
// Une clé par pièce jointe, gardée dans l'item qui la porte ; le fichier en
// morceaux de `ATTACHMENT_CHUNK` octets, chacun lié à la pièce jointe, à sa
// place et au fait d'être le dernier (ni réordonnés, ni tronqués).

export const ATTACHMENT_CHUNK = 1024 * 1024;
export const ATTACHMENT_CHUNK_OVERHEAD = 1 + NONCE_LEN + TAG_LEN;

export function attachmentChunkCount(size: number): number {
  return Math.max(1, Math.ceil(size / ATTACHMENT_CHUNK));
}

/** Ce que le serveur voit et compte : la taille chiffrée totale. */
export function attachmentSealedSize(size: number): number {
  return size + attachmentChunkCount(size) * ATTACHMENT_CHUNK_OVERHEAD;
}

const attachmentAad = (id: string, index: number, last: boolean) => utf8.encode(`guivault/v1/attachment\0${id}\0${index}\0${last ? 1 : 0}`);

export function sealAttachmentChunk(key: Uint8Array, attachmentId: string, index: number, last: boolean, plaintext: Uint8Array): Uint8Array {
  return seal(key, plaintext, attachmentAad(attachmentId, index, last));
}

export function openAttachmentChunk(key: Uint8Array, attachmentId: string, index: number, last: boolean, blob: Uint8Array): Uint8Array {
  return open(key, blob, attachmentAad(attachmentId, index, last));
}

// ─── Exports chiffrés ───────────────────────────────────────────────────────

export const AAD_EXPORT = utf8.encode("guivault/v1/export");

/** Clé d'un export protégé par mot de passe : Argon2id puis HKDF sous un
 * libellé propre, pour qu'un export et un compte ayant le même mot de
 * passe n'aient pas la même clé. */
export async function deriveExportKey(password: string, salt: Uint8Array, params: KdfParams): Promise<Uint8Array> {
  // Les paramètres viennent du fichier importé : mêmes bornes.
  requireSaneKdf(params);
  let master: Uint8Array;
  try {
    master = await argon2idAsync(utf8.encode(password), salt, { m: params.m_cost, t: params.t_cost, p: params.p_cost, dkLen: KEY_LEN });
  } catch (e) {
    throw new CryptoError("kdf", `dérivation de clé impossible : ${e instanceof Error ? e.message : e}`);
  }
  const key = hkdf(sha256, master, undefined, AAD_EXPORT, KEY_LEN);
  master.fill(0);
  return key;
}
