/** La session déverrouillée : le compte, les vaults avec leur clé en clair,
 * et les opérations qui combinent l'API et la cryptographie (l'équivalent de
 * `account.rs` + `sharing.rs` + la partie chiffrement de `sync.rs` dans
 * Guiterm). Tout vit en mémoire : recharger la page, c'est se reconnecter. */
import { signSecondFactor, type AssertionSigner } from "./securityKey";
import { api, ApiError, currentTokens, setTokens, setTransport, supports } from "./api";
import { fromBase64, toBase64, utf8, uuid, randomBytes } from "./bytes";
import * as c from "./crypto";
import { fingerprint as fingerprintOf, type UnlockedAccount } from "./crypto";
import { pinKdf, requireKdfNotDowngraded } from "./kdfPins";
import { localAccount, localChangePassword, localCreate, localOpen, localTransport, type LocalHost } from "./localHost";
import { fingerprintTrust, requirePinned } from "./pins";
import { acceptRollback as acceptRollbackRevision, observeRevisions, type VaultRollback } from "./vaultRevisions";
import { canWrite, type EmergencyGrant, type EmergencyOverview, type Invitation, type Item, type ItemReader, type ItemsPage, type LoginResponse, type ManifestWrite, type Payload, type Role, type UserProfile, type Vault, type VaultManifest, type VaultMember } from "./types";
import { itemDigest, manifestOf, nextManifest, openManifest, sealManifest, verifyManifest, type Manifest, type ManifestProblem } from "./manifest";
import { acceptCounter, observeCounter, seenCounter } from "./manifestCounters";
import { t } from "./i18n";

/** Qui a remis la clé de ce vault à ce compte : soi-même (vault créé ou
 * clé renouvelée ici), la détentrice d'une clé publique (enveloppe de format
 * 2 : `fingerprint` à comparer aux membres et aux empreintes épinglées), ou
 * on ne sait pas (format 1, boîte scellée anonyme — le serveur a pu la
 * fabriquer). */
export type KeyFrom = { kind: "self" } | { kind: "member"; fingerprint: string } | { kind: "anonymous" };

export interface VaultView {
  id: string;
  kind: Vault["kind"];
  role: Role;
  name: string;
  key: Uint8Array;
  keyFrom: KeyFrom;
  revision: number;
  updatedAt: string;
  /** Marqué « sûr en voyage » : il reste sur les appareils en mode voyage. */
  travelSafe?: boolean;
  /** Vault remis par un accès d'urgence (lecture seule) : la désignation, et
   * qui l'a confié. Absent pour un vault dont on est membre. */
  emergency?: { grantId: string; grantor: string; grantorFingerprint: string };
  /** Le compte qui ouvre les clés des éléments à lecture restreinte
   * (`docs/DROITS.md`) ; jamais gardé à plat (`persist.ts` le repose). */
  account?: UnlockedAccount;
}

export interface SessionState {
  user: UserProfile;
  account: UnlockedAccount;
  fingerprint: string;
  vaults: VaultView[];
  invitations: Invitation[];
  /** Les accès d'urgence, dans les deux sens ; `null` : serveur qui ne les
   * connaît pas (ou session hors ligne). */
  emergency: EmergencyOverview | null;
  /** Les vaults qu'un accès d'urgence accordé nous remet, en lecture. */
  emergencyVaults: VaultView[];
  /** Vaults dont le serveur annonce une révision plus basse que celle déjà
   * vue d'ici (`vaultRevisions.ts`) — à montrer tant qu'on n'en a pas pris
   * acte. */
  rollbacks: VaultRollback[];
  /** Le compte tel que le serveur le garde — enveloppé, illisible sans le
   * mot de passe maître : de quoi rouvrir une copie hors ligne
   * (`offline.ts`). Reçu à la connexion ; absent d'une session reprise
   * d'avant qu'on le garde. */
  blobs?: AccountBlobs;
  /** Session ouverte depuis la copie hors ligne : lecture seule, rien vers
   * le serveur. */
  offline?: { savedAt: string };
  /** Session ouverte sur un coffre local de l'app (`localHost.ts`) : pas de
   * serveur, `api` parle au dossier. */
  local?: { path: string };
  /** Mode voyage : le serveur ne sert que les vaults sûrs en voyage. */
  travelMode?: boolean;
}

/** `prelogin` + `LoginResponse`, en base64 comme l'API. */
export interface AccountBlobs {
  kdf: c.KdfParams;
  kdf_salt: string;
  protected_user_key: string;
  protected_private_key: string;
  /** Coffre local à fichier clé : la user key ne s'ouvre qu'avec lui. */
  key_file?: boolean;
}

/** Un item déchiffré — ou pas : un item illisible (clé d'un autre âge,
 * blob altéré) est montré comme tel plutôt que de faire disparaître toute la
 * liste. */
/** `createdAt` : absent d'un cache rangé avant qu'on le garde (extension). */
export type DecodedItem =
  | { id: string; revision: number; updatedAt: string; createdAt?: string; ok: true; payload: Payload; restricted?: boolean; itemKey?: string }
  | { id: string; revision: number; updatedAt: string; createdAt?: string; ok: false; itemType: string; error: string; restricted?: boolean };

// ─── Clés des éléments à lecture restreinte (`docs/DROITS.md`) ─────────────

/** `vault/item` → la clé propre de l'élément, ou `null` : restreint, et on
 * n'en est pas lecteur. Absent : scellé sous la clé du vault. Rempli par
 * `decodeItem`, lu par chaque écriture — un élément restreint ne doit
 * jamais être re-scellé sous la clé du vault, que tous ouvrent. */
const itemKeys = new Map<string, Uint8Array | null>();

/** À quelle révision de l'élément on l'a appris : restreindre un élément,
 * ou le rendre à tous, fait monter sa révision. */
const keyRevisions = new Map<string, number>();

function setItemKey(slot: string, key: Uint8Array | null | undefined, revision: number) {
  keyRevisions.set(slot, revision);
  if (key === undefined) itemKeys.delete(slot);
  else itemKeys.set(slot, key);
}

/** Reposer les clés d'éléments déchiffrés ailleurs (le cache de
 * l'extension : le service worker ne les a pas lus lui-même). Un cache en
 * retard ne reprend pas la main sur une version lue ici. */
export function rememberItemKeys(vaultId: string, items: readonly DecodedItem[]) {
  for (const i of items) {
    const slot = `${vaultId}/${i.id}`;
    if (i.revision <= (keyRevisions.get(slot) ?? -1)) continue;
    setItemKey(slot, !i.restricted ? undefined : i.ok && i.itemKey ? unb64(i.itemKey) : null, i.revision);
  }
}

/** Ce qu'un élément écrit d'ici doit garder dans un cache (`DecodedItem`) :
 * la réponse du serveur à une écriture ne suffit pas, un serveur d'avant n'y
 * disait pas qu'un élément est restreint. */
export function restrictionOf(vaultId: string, itemId: string): { restricted?: true; itemKey?: string } {
  const k = itemKeys.get(`${vaultId}/${itemId}`);
  return k ? { restricted: true, itemKey: b64(k) } : {};
}

/** La clé sous laquelle sceller cet élément. */
export function sealingKey(vault: VaultView, itemId: string): Uint8Array {
  const k = itemKeys.get(`${vault.id}/${itemId}`);
  if (k === undefined) return vault.key;
  if (k === null) throw new Error(t("Élément à lecture restreinte : vous n'en êtes pas lecteur."));
  return k;
}

const b64 = toBase64;
const unb64 = fromBase64;

/** « GuiVault Web » ou « Extension GuiVault » : ce que la liste des sessions
 * montre. */
let deviceLabel = "GuiVault Web";

export function setDeviceLabel(label: string) {
  deviceLabel = label;
}

export function deviceName(): string {
  const ua = navigator.userAgent;
  const browser = /Firefox\//.test(ua) ? t("Firefox") : /Edg\//.test(ua) ? t("Edge") : /Chrome\//.test(ua) ? t("Chrome") : /Safari\//.test(ua) ? t("Safari") : "navigateur";
  const os = /Windows/.test(ua) ? t("Windows") : /Mac OS/.test(ua) ? "macOS" : /Linux/.test(ua) ? t("Linux") : /Android/.test(ua) ? t("Android") : /iPhone|iPad/.test(ua) ? "iOS" : "";
  return `${deviceLabel} (${browser}${os ? `, ${os}` : ""})`;
}

// ─── Connexion ──────────────────────────────────────────────────────────────

function unlock(login: LoginResponse, stretchedKey: Uint8Array): { user: UserProfile; account: UnlockedAccount } {
  const account = c.unlockAccount(stretchedKey, unb64(login.protected_user_key), unb64(login.protected_private_key));
  stretchedKey.fill(0);
  return { user: login.user, account };
}

export async function openSession(user: UserProfile, account: UnlockedAccount, blobs?: AccountBlobs): Promise<SessionState> {
  const state: SessionState = { user, account, fingerprint: fingerprintOf(account.keypair.publicKey), vaults: [], invitations: [], emergency: null, emergencyVaults: [], rollbacks: [], blobs };
  await refresh(state);
  return state;
}

export type LoginOutcome =
  | { kind: "ok"; session: SessionState }
  | {
      kind: "totp";
      verify: (code: string) => Promise<SessionState>;
      /** Le compte a une clé de sécurité : la signer remplace le code. */
      webauthn: boolean;
      /** Le compte exige sa clé : le code de l'application est refusé, seul
       * un code de récupération la remplace. */
      keyRequired: boolean;
      /** Sans signataire : le navigateur. L'extension passe le relais. */
      withKey: (signer?: AssertionSigner) => Promise<SessionState>;
      /** De quoi finir ailleurs (la fenêtre détachée de l'extension) :
       * contient la clé étirée du mot de passe, à ne garder qu'en mémoire. */
      pending: () => PendingLogin;
    };

/** Une connexion arrêtée au second facteur (`resumeLogin`). */
export interface PendingLogin {
  email: string;
  kdf: c.KdfParams;
  kdf_salt: string;
  totp_token: string;
  stretched_key: string;
  webauthn: boolean;
  key_required: boolean;
}

export async function login(email: string, password: string): Promise<LoginOutcome> {
  const normalized = email.trim().toLowerCase();
  const pre = await api.prelogin(normalized);
  requireKdfNotDowngraded(normalized, pre.kdf);
  const master = await c.deriveMasterKey(password, unb64(pre.kdf_salt), pre.kdf);
  const res = await api.login(normalized, b64(master.authKey), deviceName());
  master.authKey.fill(0);
  if (res.kind === "ok") return { kind: "ok", session: await finishLogin(normalized, pre.kdf, pre.kdf_salt, master.stretchedKey, res.login) };
  return resumeLogin({
    email: normalized,
    kdf: pre.kdf,
    kdf_salt: pre.kdf_salt,
    totp_token: res.challenge.totp_token,
    stretched_key: b64(master.stretchedKey),
    webauthn: !!res.challenge.webauthn,
    key_required: !!res.challenge.security_key_required,
  });
}

async function finishLogin(email: string, kdf: c.KdfParams, kdfSalt: string, stretchedKey: Uint8Array, login: LoginResponse): Promise<SessionState> {
  setTokens(login);
  const { user, account } = unlock(login, stretchedKey);
  // La user key s'est ouverte : ces paramètres sont les vrais.
  pinKdf(email, kdf);
  return openSession(user, account, { kdf, kdf_salt: kdfSalt, protected_user_key: login.protected_user_key, protected_private_key: login.protected_private_key });
}

/** Le second facteur d'une connexion commencée (ici, ou dans une autre
 * page de l'extension). */
export function resumeLogin(p: PendingLogin): Extract<LoginOutcome, { kind: "totp" }> {
  const finish = (login: LoginResponse) => finishLogin(p.email, p.kdf, p.kdf_salt, unb64(p.stretched_key), login);
  return {
    kind: "totp",
    verify: async (code) => finish(await api.totpVerify(p.totp_token, code.replace(/\s+/g, ""))),
    webauthn: p.webauthn,
    keyRequired: p.key_required,
    withKey: async (signer) => finish(await signSecondFactor(p.totp_token, signer)),
    pending: () => p,
  };
}

export async function register(email: string, password: string): Promise<SessionState> {
  const normalized = email.trim().toLowerCase();
  const { material, account } = await c.createAccount(password);
  const vaultId = uuid();
  const vaultKey = randomBytes(c.KEY_LEN);
  const login = await api.register({
    email: normalized,
    kdf: material.kdf,
    kdf_salt: b64(material.kdfSalt),
    auth_key: b64(material.authKey),
    protected_user_key: b64(material.protectedUserKey),
    public_key: b64(material.publicKey),
    protected_private_key: b64(material.protectedPrivateKey),
    personal_vault: {
      id: vaultId,
      name_enc: b64(c.sealVaultName(vaultKey, vaultId, t("Personnel"))),
      wrapped_vault_key: b64(c.wrapVaultKey(account.keypair, material.publicKey, vaultId, vaultKey)),
    },
    device_name: deviceName(),
  });
  setTokens(login);
  pinKdf(normalized, material.kdf);
  return openSession(login.user, account, {
    kdf: material.kdf,
    kdf_salt: b64(material.kdfSalt),
    protected_user_key: b64(material.protectedUserKey),
    protected_private_key: b64(material.protectedPrivateKey),
  });
}

export async function logout() {
  if (localHost) return closeLocal();
  try {
    await api.logout();
  } finally {
    setTokens(null);
  }
}

/** Efface les clés en mémoire. Le ramasse-miettes ne promet rien, mais un
 * tableau mis à zéro ne livre plus rien à qui lirait la mémoire après. */
export function wipe(state: SessionState) {
  state.account.userKey.fill(0);
  state.account.keypair.privateKey.fill(0);
  for (const v of state.vaults) v.key.fill(0);
  for (const v of state.emergencyVaults) v.key.fill(0);
  state.vaults = [];
  state.emergencyVaults = [];
  offlineItems = null;
  for (const k of itemKeys.values()) k?.fill(0);
  itemKeys.clear();
  keyRevisions.clear();
}

/** Supprime le compte : la clé d'auth prouve le mot de passe maître (même
 * dérivation, mêmes gardes que la connexion). Le nettoyage local (copie hors
 * ligne, paramètres épinglés) est à la charge de l'appelant. */
export async function deleteAccount(state: SessionState, password: string, totpCode?: string) {
  const pre = await api.prelogin(state.user.email);
  requireKdfNotDowngraded(state.user.email, pre.kdf);
  const master = await c.deriveMasterKey(password, unb64(pre.kdf_salt), pre.kdf);
  master.stretchedKey.fill(0);
  try {
    await api.deleteAccount(b64(master.authKey), totpCode?.replace(/\s+/g, "") || undefined);
  } finally {
    master.authKey.fill(0);
  }
  setTokens(null);
}

export async function changePassword(state: SessionState, current: string, next: string) {
  if (state.local && localHost) return changeLocalPassword(localHost, state, current, next);
  // La clé d'auth courante prouve qu'on connaît l'ancien mot de passe ; le
  // serveur la vérifie avant de remplacer quoi que ce soit.
  const pre = await api.prelogin(state.user.email);
  requireKdfNotDowngraded(state.user.email, pre.kdf);
  const old = await c.deriveMasterKey(current, unb64(pre.kdf_salt), pre.kdf);
  const rekey = await c.rekeyAccount(state.account, next);
  await api.changePassword({
    current_auth_key: b64(old.authKey),
    kdf: rekey.kdf,
    kdf_salt: b64(rekey.kdfSalt),
    auth_key: b64(rekey.authKey),
    protected_user_key: b64(rekey.protectedUserKey),
  });
  pinKdf(state.user.email, rekey.kdf);
  if (state.blobs) state.blobs = { ...state.blobs, kdf: rekey.kdf, kdf_salt: b64(rekey.kdfSalt), protected_user_key: b64(rekey.protectedUserKey) };
}

// ─── Coffre local (app) ─────────────────────────────────────────────────────

/** L'hôte du coffre local ouvert, s'il y en a un. */
let localHost: LocalHost | null = null;

/** Les 32 octets du fichier clé du coffre local ouvert, s'il en a un et
 * qu'il a été ouvert avec : gardés le temps de la session (jamais
 * persistés), pour vérifier le mot de passe (`reprompt.ts`) et le changer
 * sans redemander le fichier. La user key, elle aussi en mémoire, en dit
 * déjà plus. */
let localKeyFile: Uint8Array | null = null;

export function openLocalKeyFile(): Uint8Array | null {
  return localKeyFile;
}

/** Ce coffre s'ouvre avec le mot de passe **et** son fichier clé, qui n'a
 * pas été donné : l'interface montre alors où le choisir. */
export class KeyFileNeeded extends Error {
  constructor() {
    super(t("Ce coffre s'ouvre avec le mot de passe et son fichier clé."));
  }
}

/** Le mot de passe (et le fichier clé s'il en faut un) ouvrent-ils ce
 * compte enveloppé ? Le fichier se vérifie d'abord : sans lui, inutile de
 * dériver. */
async function unlockLocalAccount(password: string, a: AccountBlobs, keyFile: Uint8Array | null | undefined, wrong: string): Promise<UnlockedAccount> {
  if (a.key_file && !keyFile) throw new KeyFileNeeded();
  if (!a.key_file && keyFile) throw new Error(t("Ce coffre n'a pas de fichier clé : retirez-le."));
  const master = await c.deriveMasterKey(password, unb64(a.kdf_salt), a.kdf, keyFile);
  master.authKey.fill(0);
  try {
    return c.unlockAccount(master.stretchedKey, unb64(a.protected_user_key), unb64(a.protected_private_key));
  } catch {
    throw new Error(keyFile ? t("Mot de passe ou fichier clé incorrect.") : wrong);
  } finally {
    master.stretchedKey.fill(0);
  }
}

function blobsOf(a: AccountBlobs): AccountBlobs {
  return { kdf: a.kdf, kdf_salt: a.kdf_salt, protected_user_key: a.protected_user_key, protected_private_key: a.protected_private_key, ...(a.key_file ? { key_file: true } : {}) };
}

/** Crée un coffre local dans `path` et l'ouvre : le même compte qu'à
 * l'inscription (`createAccount`) moins la clé d'auth, et un vault
 * personnel — tout chiffré ici, l'hôte ne garde que des blobs.
 * `keyFile` : les 32 octets d'un fichier clé (`keyFileKey`), à donner
 * ensuite à chaque ouverture avec le mot de passe. */
export async function createLocal(host: LocalHost, path: string, password: string, keyFile?: Uint8Array | null): Promise<SessionState> {
  const { material, account } = await c.createAccount(password, keyFile);
  material.authKey.fill(0);
  const vaultId = uuid();
  const vaultKey = randomBytes(c.KEY_LEN);
  const blobs: AccountBlobs = {
    kdf: material.kdf,
    kdf_salt: b64(material.kdfSalt),
    protected_user_key: b64(material.protectedUserKey),
    protected_private_key: b64(material.protectedPrivateKey),
    ...(keyFile ? { key_file: true } : {}),
  };
  await localCreate(host, path, {
    account: { ...blobs, public_key: b64(material.publicKey) },
    personal: {
      id: vaultId,
      name_enc: b64(c.sealVaultName(vaultKey, vaultId, t("Personnel"))),
      wrapped_vault_key: b64(c.wrapVaultKey(account.keypair, material.publicKey, vaultId, vaultKey)),
    },
  });
  vaultKey.fill(0);
  return startLocal(host, path, account, blobs, keyFile);
}

/** Ouvre le coffre local de `path` avec le mot de passe maître : la même
 * dérivation que la connexion (plancher Argon2id compris), sur le compte
 * enveloppé que garde le dossier. */
export async function openLocal(host: LocalHost, path: string, password: string, keyFile?: Uint8Array | null): Promise<SessionState> {
  await localOpen(host, path);
  try {
    const a = await localAccount(host);
    const account = await unlockLocalAccount(password, a, keyFile, t("Mot de passe maître incorrect."));
    return await startLocal(host, path, account, blobsOf(a), keyFile);
  } catch (e) {
    await host.close().catch(() => {});
    throw e;
  }
}

/** Ouvre le coffre local de `path` avec sa user key elle-même — rendue par
 * la biométrie de l'app (`biometric.ts`). L'enveloppe de la clé privée la
 * vérifie : une clé qui ne va pas à ce coffre ne l'ouvre pas. */
export async function openLocalWithUserKey(host: LocalHost, path: string, userKey: Uint8Array): Promise<SessionState> {
  await localOpen(host, path);
  try {
    const a = await localAccount(host);
    let account: UnlockedAccount;
    try {
      account = c.unlockAccountWithUserKey(userKey, unb64(a.protected_private_key));
    } catch {
      throw new Error(t("Cette clé n'ouvre plus ce coffre : utilisez le mot de passe maître."));
    }
    return await startLocal(host, path, account, blobsOf(a));
  } catch (e) {
    await host.close().catch(() => {});
    throw e;
  }
}

/** Rouvre un compte du serveur verrouillé — les jetons sont encore là — avec
 * sa user key (biométrie de l'app) : pas de nouvelle connexion, la session
 * du serveur continue. */
export async function resumeWithUserKey(userKey: Uint8Array, blobs: AccountBlobs): Promise<SessionState> {
  if (!currentTokens()) throw new Error(t("La session du serveur est fermée : utilisez le mot de passe maître."));
  const user = await api.me();
  let account: UnlockedAccount;
  try {
    account = c.unlockAccountWithUserKey(userKey, unb64(blobs.protected_private_key));
  } catch {
    throw new Error(t("Cette clé n'ouvre plus ce compte : utilisez le mot de passe maître."));
  }
  return openSession(user, account, blobs);
}

/** Rouvre un compte du serveur verrouillé avec le mot de passe maître : la
 * dérivation se fait ici, sur le compte enveloppé gardé au verrouillage
 * (paramètres d'une connexion réussie), sans nouvelle connexion ni second
 * facteur — la session du serveur continue (extension, `docs/DEVERROUILLAGE.md`). */
export async function resumeWithPassword(password: string, blobs: AccountBlobs): Promise<SessionState> {
  const master = await c.deriveMasterKey(password, unb64(blobs.kdf_salt), blobs.kdf);
  master.authKey.fill(0);
  let account: UnlockedAccount;
  try {
    account = c.unlockAccount(master.stretchedKey, unb64(blobs.protected_user_key), unb64(blobs.protected_private_key));
  } catch {
    throw new Error(t("Mot de passe maître incorrect."));
  } finally {
    master.stretchedKey.fill(0);
  }
  // La user key devient celle de la session (même tableau) ; cette copie de
  // la clé privée, elle, ne sert plus.
  account.keypair.privateKey.fill(0);
  return resumeWithUserKey(account.userKey, blobs);
}

/** Ce qui vient d'être verrouillé (pas fermé) : l'accueil de l'app y revient
 * tout droit, prêt à le rouvrir. Un coffre local, ou un compte du serveur
 * (ses jetons restent, `App.lockNow`). */
export type LockedTarget = { kind: "local"; path: string } | { kind: "server"; userId: string; email: string };
let locked: LockedTarget | null = null;

export function rememberLocked(state: SessionState | null): void {
  locked = !state || state.offline ? null : state.local ? { kind: "local", path: state.local.path } : { kind: "server", userId: state.user.id, email: state.user.email };
}

export function lockedTarget(): LockedTarget | null {
  return locked;
}

async function startLocal(host: LocalHost, path: string, account: UnlockedAccount, blobs: AccountBlobs, keyFile?: Uint8Array | null): Promise<SessionState> {
  setTransport(localTransport(host));
  localHost = host;
  try {
    const state = await openSession(await api.me(), account, blobs);
    state.local = { path };
    localKeyFile = keyFile ? keyFile.slice() : null;
    return state;
  } catch (e) {
    await closeLocal().catch(() => {});
    throw e;
  }
}

/** Ferme le coffre local et rend `api` au serveur. */
export async function closeLocal(): Promise<void> {
  const host = localHost;
  localHost = null;
  localKeyFile?.fill(0);
  localKeyFile = null;
  setTransport(null);
  await host?.close();
}

/** Le fichier clé, s'il y en a un, reste le même. */
async function changeLocalPassword(host: LocalHost, state: SessionState, current: string, next: string) {
  const a = await localAccount(host);
  if (a.key_file && !localKeyFile) throw new Error(t("Rouvrez le coffre avec son fichier clé (pas par biométrie) pour changer le mot de passe."));
  await rekeyLocal(host, state, a, current, next, localKeyFile);
}

/** Ajoute, change ou retire (`null`) le fichier clé du coffre local ouvert :
 * le mot de passe ne change pas, la user key est ré-enveloppée.
 * `currentKeyFile` : le fichier actuel, si la session ne l'a pas (ouverte
 * par biométrie). */
export async function setLocalKeyFile(state: SessionState, password: string, keyFile: Uint8Array | null, currentKeyFile?: Uint8Array | null): Promise<void> {
  if (!state.local || !localHost) throw new Error(t("Seul un coffre local a un fichier clé."));
  const a = await localAccount(localHost);
  await rekeyLocal(localHost, state, a, password, password, keyFile, localKeyFile ?? currentKeyFile);
  localKeyFile?.fill(0);
  localKeyFile = keyFile ? keyFile.slice() : null;
}

/** Comme face au serveur, l'ancien mot de passe est exigé — ici vérifié en
 * rouvrant la user key, faute de serveur à qui le prouver. */
async function rekeyLocal(host: LocalHost, state: SessionState, a: AccountBlobs, current: string, next: string, keyFile: Uint8Array | null, currentKeyFile: Uint8Array | null = keyFile) {
  const old = await unlockLocalAccount(current, a, currentKeyFile, t("Mot de passe actuel incorrect."));
  old.userKey.fill(0);
  old.keypair.privateKey.fill(0);
  const rekey = await c.rekeyAccount(state.account, next, keyFile);
  rekey.authKey.fill(0);
  const req = { kdf: rekey.kdf, kdf_salt: b64(rekey.kdfSalt), protected_user_key: b64(rekey.protectedUserKey), key_file: !!keyFile };
  await localChangePassword(host, req);
  if (state.blobs) {
    const { key_file: _, ...rest } = state.blobs;
    state.blobs = { ...rest, kdf: req.kdf, kdf_salt: req.kdf_salt, protected_user_key: req.protected_user_key, ...(keyFile ? { key_file: true } : {}) };
  }
}

// ─── Vaults ─────────────────────────────────────────────────────────────────

function keyFromSender(state: SessionState, sender: Uint8Array | null): KeyFrom {
  if (!sender) return { kind: "anonymous" };
  const fingerprint = fingerprintOf(sender);
  return fingerprint === state.fingerprint ? { kind: "self" } : { kind: "member", fingerprint };
}

function decodeVaults(state: SessionState, raw: Vault[]): { vaults: VaultView[]; warnings: string[] } {
  const warnings: string[] = [];
  const vaults: VaultView[] = [];
  for (const v of raw) {
    try {
      vaults.push(decodeVault(state, v));
    } catch (e) {
      warnings.push(`Vault ${v.id} illisible : ${e instanceof Error ? e.message : e}`);
    }
  }
  // Personnel d'abord, puis par nom.
  vaults.sort((a, b) => (a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === "personal" ? -1 : 1));
  return { vaults, warnings };
}

function decodeVault(state: SessionState, v: Vault): VaultView {
  const { key, sender } = c.unwrapVaultKey(state.account, v.id, unb64(v.wrapped_vault_key));
  let name: string;
  try {
    name = c.openVaultName(key, v.id, unb64(v.name_enc));
  } catch {
    name = v.kind === "personal" ? t("Personnel") : t("(nom illisible)");
  }
  return { id: v.id, kind: v.kind, role: v.role, name, key, keyFrom: keyFromSender(state, sender), revision: v.revision, updatedAt: v.updated_at, travelSafe: !!v.travel_safe, account: state.account };
}

/** Recharge vaults et invitations depuis `/sync`. Un vault dont la clé ne
 * s'ouvre pas est écarté avec un avertissement : ça ne doit pas arriver,
 * mais un compte entier ne doit pas se retrouver bloqué par un seul vault. */
export async function refresh(state: SessionState): Promise<string[]> {
  const res = await api.sync();
  const { vaults, warnings } = decodeVaults(state, res.vaults);
  state.user = res.user;
  state.vaults = vaults;
  state.invitations = res.invitations.filter((i) => i.status === "pending");
  state.travelMode = !!res.travel_mode;
  state.rollbacks = observeRevisions(res.user.id, vaults);
  warnings.push(...(await refreshEmergency(state)));
  return warnings;
}

/** Les accès d'urgence, et les vaults de ceux qui sont accordés. Une
 * enveloppe n'est ouverte que si elle vient bien de qui nous a désigné — la
 * clé publique épinglée ici quand on a accepté —, sinon le serveur pourrait
 * nous glisser un vault à lui sous le nom d'un proche. */
async function refreshEmergency(state: SessionState): Promise<string[]> {
  // Un coffre local n'a pas d'accès d'urgence.
  if (!supports("emergency")) {
    state.emergency = null;
    return [];
  }
  let overview: EmergencyOverview;
  try {
    overview = await api.emergency();
  } catch (e) {
    // Serveur d'avant l'accès d'urgence.
    if (e instanceof ApiError && e.status === 404) {
      state.emergency = null;
      return [];
    }
    // Un raté ici ne doit pas faire échouer toute la synchronisation : on
    // garde ce qu'on avait.
    return [t("Accès d'urgence : {0}", e instanceof Error ? e.message : String(e))];
  }
  const warnings: string[] = [];
  const vaults: VaultView[] = [];
  for (const g of overview.granted_to_me.filter((g) => g.status === "granted")) {
    if (fingerprintTrust(g.grantor.email, g.grantor.fingerprint).kind !== "pinned") continue;
    let remote;
    try {
      remote = await api.emergencyVaults(g.id);
    } catch (e) {
      warnings.push(`Accès d'urgence de ${g.grantor.email} : ${e instanceof Error ? e.message : e}`);
      continue;
    }
    for (const v of remote) {
      try {
        const { key, sender } = c.unwrapEmergencyKey(state.account, v.id, unb64(v.wrapped_vault_key));
        if (!sender || fingerprintOf(sender) !== g.grantor.fingerprint) {
          key.fill(0);
          warnings.push(`Accès d'urgence de ${g.grantor.email} : un vault ne vient pas de cette personne — écarté.`);
          continue;
        }
        let name: string;
        try {
          name = c.openVaultName(key, v.id, unb64(v.name_enc));
        } catch {
          name = v.kind === "personal" ? t("Personnel") : t("(nom illisible)");
        }
        vaults.push({ id: v.id, kind: v.kind, role: "reader", name, key, keyFrom: { kind: "member", fingerprint: g.grantor.fingerprint }, revision: v.revision, updatedAt: v.updated_at, emergency: { grantId: g.id, grantor: g.grantor.email, grantorFingerprint: g.grantor.fingerprint }, account: state.account });
      } catch (e) {
        warnings.push(`Accès d'urgence de ${g.grantor.email} : vault ${v.id} illisible (${e instanceof Error ? e.message : e}).`);
      }
    }
  }
  for (const v of state.emergencyVaults) v.key.fill(0);
  state.emergency = overview;
  state.emergencyVaults = vaults;
  if (overview.granted_by_me.length) await repairEmergencyItemKeys(state).catch(() => undefined);
  return warnings;
}

/** Un vault de la session, qu'on en soit membre ou qu'un accès d'urgence le
 * remette. */
export function findVault(state: SessionState, id: string): VaultView | undefined {
  return state.vaults.find((v) => v.id === id) ?? state.emergencyVaults.find((v) => v.id === id);
}

/** Ce que dit l'enveloppe jointe à une invitation, **avant** de l'accepter :
 * qui remet la clé (`KeyFrom`), `unreadable` si elle ne s'ouvre pas — elle
 * n'est pas pour ce compte, ou pas pour ce vault : ne pas accepter —, `null`
 * sans enveloppe (invitation émise avant l'inscription, serveur ancien). */
export type InvitationKey = KeyFrom | { kind: "unreadable" } | null;

export function invitationKeyFrom(state: SessionState, inv: Invitation): InvitationKey {
  if (!inv.wrapped_vault_key) return null;
  try {
    const { key, sender } = c.unwrapVaultKey(state.account, inv.vault_id, unb64(inv.wrapped_vault_key));
    key.fill(0);
    return keyFromSender(state, sender);
  } catch {
    return { kind: "unreadable" };
  }
}

/** Prendre acte d'un retour en arrière : la révision annoncée par le serveur
 * devient la référence, l'alerte disparaît. */
export function acceptRollback(state: SessionState, vaultId: string) {
  const r = state.rollbacks.find((x) => x.vaultId === vaultId);
  if (!r) return;
  acceptRollbackRevision(state.user.id, vaultId, r.seen);
  state.rollbacks = state.rollbacks.filter((x) => x.vaultId !== vaultId);
}

export function vaultOf(state: SessionState, id: string): VaultView {
  const v = state.vaults.find((v) => v.id === id);
  if (!v) throw new Error(t("Vault inconnu"));
  return v;
}

export async function createVault(state: SessionState, name: string): Promise<VaultView> {
  const id = uuid();
  const key = randomBytes(c.KEY_LEN);
  const v = await api.createVault({
    id,
    name_enc: b64(c.sealVaultName(key, id, name)),
    wrapped_vault_key: b64(c.wrapVaultKey(state.account.keypair, state.account.keypair.publicKey, id, key)),
  });
  return decodeVault(state, v);
}

export async function renameVault(vault: VaultView, name: string) {
  await api.renameVault(vault.id, b64(c.sealVaultName(vault.key, vault.id, name)));
}

// ─── Items ──────────────────────────────────────────────────────────────────

/** L'identité d'un payload : l'id de l'entité qu'il contient. Doit être
 * celui de l'item, Guiterm ignore un item dont les deux divergent. */
export function payloadId(p: Payload): string {
  switch (p.kind) {
    case "host": return p.host.id;
    case "group": return p.group.id;
    case "snippet": return p.snippet.id;
    case "key": return p.key.id;
    case "sql-connection": return p.connection.id;
    case "icon": return p.icon.id;
    case "login": return p.login.id;
    case "note": return p.note.id;
    case "card": return p.card.id;
    case "identity": return p.identity.id;
    case "aws": return p.aws.id;
    case "api-key": return p.apiKey.id;
    case "runbook": return p.runbook.id;
    case "account": return p.account.id;
  }
}

export function payloadName(p: Payload): string {
  switch (p.kind) {
    case "host": return p.host.label;
    case "group": return p.group.name;
    case "snippet": return p.snippet.name;
    case "key": return p.key.name;
    case "sql-connection": return p.connection.label;
    case "icon": return p.icon.name;
    case "login": return p.login.name;
    case "note": return p.note.name;
    case "card": return p.card.name;
    case "identity": return p.identity.name;
    case "aws": return p.aws.name;
    case "api-key": return p.apiKey.name;
    case "runbook": return p.runbook.name;
    case "account": return p.account.name;
  }
}

/** L'entité d'un payload, quel que soit son type : pour lire `id`,
 * `groupId`, `favorite` sans dix `switch`. */
export function payloadEntity(p: Payload): Record<string, unknown> & { id: string } {
  switch (p.kind) {
    case "host": return p.host;
    case "group": return p.group;
    case "snippet": return p.snippet;
    case "key": return p.key;
    case "sql-connection": return p.connection;
    case "icon": return p.icon;
    case "login": return p.login;
    case "note": return p.note;
    case "card": return p.card;
    case "identity": return p.identity;
    case "aws": return p.aws;
    case "api-key": return p.apiKey;
    case "runbook": return p.runbook;
    case "account": return p.account;
  }
}

/** La clé d'un élément restreint d'un vault remis par un accès d'urgence :
 * enveloppée par qui nous a désigné, et par personne d'autre. */
function emergencyItemKey(vault: VaultView, account: UnlockedAccount, grantorFingerprint: string, itemId: string, wrapped: string): Uint8Array | null {
  const { key, sender } = c.unwrapEmergencyItemKey(account, vault.id, itemId, unb64(wrapped));
  if (!sender || fingerprintOf(sender) !== grantorFingerprint) {
    key.fill(0);
    return null;
  }
  return key;
}

/** `cachedKey` : une version précédente, qui s'ouvre avec la clé déjà
 * connue de l'élément ; la liste, elle, suit ce que dit le serveur (sans
 * enveloppe, on n'est plus lecteur). */
export function decodeItem(vault: VaultView, item: Item, cachedKey = false): DecodedItem {
  const base = { id: item.id, revision: item.revision, updatedAt: item.updated_at, createdAt: item.created_at };
  const slot = `${vault.id}/${item.id}`;
  let key = vault.key;
  let extra: { restricted?: boolean; itemKey?: string } = {};
  if (item.restricted) {
    let own: Uint8Array | null = cachedKey ? itemKeys.get(slot) ?? null : null;
    if (item.item_key && vault.account) {
      try {
        own = vault.emergency ? emergencyItemKey(vault, vault.account, vault.emergency.grantorFingerprint, item.id, item.item_key) : c.unwrapItemKey(vault.account, vault.id, item.id, unb64(item.item_key)).key;
      } catch {
        own = null;
      }
    }
    if (!cachedKey) setItemKey(slot, own, item.revision);
    if (!own) return { ...base, ok: false, itemType: item.item_type, error: t("Élément à lecture restreinte : vous n'en êtes pas lecteur."), restricted: true };
    key = own;
    extra = { restricted: true, itemKey: b64(own) };
  } else if (!item.deleted && !cachedKey) {
    setItemKey(slot, undefined, item.revision);
  }
  try {
    const plain = c.openItem(key, vault.id, item.id, item.item_type, unb64(item.ciphertext));
    const payload = JSON.parse(utf8.decode(plain)) as Payload;
    if (typeof payload !== "object" || payload === null || payload.kind !== item.item_type) {
      return { ...base, ok: false, itemType: item.item_type, error: t("contenu incohérent avec son type") };
    }
    if (payloadId(payload) !== item.id) {
      return { ...base, ok: false, itemType: item.item_type, error: t("contenu incohérent avec son identité") };
    }
    return { ...base, ok: true, payload, ...extra };
  } catch (e) {
    return { ...base, ok: false, itemType: item.item_type, error: e instanceof Error ? e.message : String(e) };
  }
}

// ─── Hors ligne ─────────────────────────────────────────────────────────────

/** Ouverte depuis la copie hors ligne, la session lit ses items là, pas sur
 * le serveur. */
let offlineItems: ((vaultId: string) => { items: Item[]; revision: number } | null) | null = null;

/** Ouvre une copie hors ligne (`offline.ts`) avec le mot de passe maître :
 * la même dérivation que la connexion, sur les paramètres et le compte
 * enveloppé qu'elle a gardés — sans le serveur, en lecture seule. */
export async function openOffline(
  copy: { user: UserProfile; blobs: AccountBlobs; vaults: Vault[]; items: Record<string, { revision: number; items: Item[] }>; savedAt: string },
  password: string,
): Promise<{ session: SessionState; warnings: string[] }> {
  const master = await c.deriveMasterKey(password, unb64(copy.blobs.kdf_salt), copy.blobs.kdf);
  master.authKey.fill(0);
  let account: UnlockedAccount;
  try {
    account = c.unlockAccount(master.stretchedKey, unb64(copy.blobs.protected_user_key), unb64(copy.blobs.protected_private_key));
  } catch {
    throw new Error(t("Mot de passe maître incorrect."));
  } finally {
    master.stretchedKey.fill(0);
  }
  const state: SessionState = {
    user: copy.user,
    account,
    fingerprint: fingerprintOf(account.keypair.publicKey),
    vaults: [],
    invitations: [],
    emergency: null,
    emergencyVaults: [],
    rollbacks: [],
    blobs: copy.blobs,
    offline: { savedAt: copy.savedAt },
  };
  const { vaults, warnings } = decodeVaults(state, copy.vaults);
  // Lecture seule : rien ne part vers le serveur, toutes les pages le
  // voient à travers le rôle.
  state.vaults = vaults.map((v) => ({ ...v, role: "reader" }));
  offlineItems = (id) => copy.items[id] ?? null;
  return { session: state, warnings };
}

/** Les items d'un vault, vérifiés contre son manifeste (`manifest.ts`) :
 * `problems` dit ce que le serveur sert de travers — un élément rejoué,
 * retenu, ressuscité, un manifeste qui recule. Le vault reste lisible, mais
 * on n'y écrit plus d'ici tant qu'on n'en a pas pris acte
 * (`acceptIntegrity`). Un vault sans manifeste en reçoit un, si l'on peut
 * y écrire. */
export async function loadItems(vault: VaultView): Promise<{ items: DecodedItem[]; revision: number; problems: ManifestProblem[] }> {
  if (offlineItems) {
    const stored = offlineItems(vault.id) ?? { items: [], revision: vault.revision };
    return { items: stored.items.filter((i) => !i.deleted).map((i) => decodeItem(vault, i)), revision: stored.revision, problems: [] };
  }
  const page = vault.emergency ? await api.emergencyItems(vault.emergency.grantId, vault.id) : await api.items(vault.id);
  const live = page.items.filter((i) => !i.deleted);
  const problems = checkManifest(vault, page, live);
  if (AUTO_ENABLE_MANIFEST && !page.manifest && problems.length === 0 && canWrite(vault.role) && !vault.emergency) void enableManifest(vault, page, live);
  return { items: live.map((i) => decodeItem(vault, i)), revision: page.revision, problems };
}

// ─── Manifeste ──────────────────────────────────────────────────────────────

/** Donner un manifeste aux vaults qui n'en ont pas (à la lecture, à la
 * rotation de clé). Ouvert depuis Guiterm 4.2.0, qui l'entretient : le
 * serveur refuse ensuite toute écriture sans manifeste sur ce vault
 * (`409 manifest_required`), un Guiterm plus ancien n'y écrit plus (il le
 * lit toujours). Historique du déploiement : `docs/MANIFESTE.md`. */
const AUTO_ENABLE_MANIFEST = true;

/** Par vault : le dernier manifeste lu ou écrit d'ici, et sa révision — la
 * base de la prochaine écriture. */
const manifests = new Map<string, { revision: number; manifest: Manifest }>();
/** Les vaults où la dernière vérification a trouvé un écart : on n'y écrit
 * plus d'ici. */
const integrity = new Map<string, ManifestProblem[]>();
const enabling = new Set<string>();

/** Ce que la dernière lecture de ce vault a trouvé de travers. */
export function vaultIntegrity(vaultId: string): ManifestProblem[] {
  return integrity.get(vaultId) ?? [];
}

export class IntegrityError extends Error {
  constructor(name: string) {
    super(t("« {0} » ne correspond pas à son manifeste : rien n'y est écrit d'ici tant que vous n'en avez pas pris acte (page du vault).", name));
  }
}

function checkManifest(vault: VaultView, page: ItemsPage, live: Item[]): ManifestProblem[] {
  const served = page.manifest ? { revision: page.manifest.revision, ciphertext: unb64(page.manifest.ciphertext) } : null;
  const { manifest, problems } = verifyManifest(
    vault.key,
    vault.id,
    served,
    live.map((i) => ({ id: i.id, ciphertext: unb64(i.ciphertext) })),
    seenCounter(vault.id),
  );
  if (manifest && served && manifest.counter === served.revision) {
    observeCounter(vault.id, manifest.counter);
    manifests.set(vault.id, { revision: served.revision, manifest });
  } else {
    manifests.delete(vault.id);
  }
  if (problems.length) integrity.set(vault.id, problems);
  else integrity.delete(vault.id);
  return problems;
}

/** Le premier manifeste d'un vault, d'après ce que le serveur vient de
 * servir — sur cette révision exacte : si le vault a bougé entre-temps, le
 * serveur refuse, et la prochaine lecture recommencera. */
async function enableManifest(vault: VaultView, page: ItemsPage, live: Item[]) {
  if (enabling.has(vault.id)) return;
  enabling.add(vault.id);
  try {
    const m = manifestOf(1, live.map((i) => ({ id: i.id, ciphertext: unb64(i.ciphertext) })));
    const res = await api.putManifest(vault.id, { ciphertext: b64(sealManifest(vault.key, vault.id, m)), base_revision: 0, vault_revision: page.revision });
    manifests.set(vault.id, { revision: res.revision, manifest: m });
    observeCounter(vault.id, res.revision);
  } catch {
    // Un autre client l'a fait, ou le vault a bougé : la prochaine lecture
    // vérifiera (ou recommencera).
  } finally {
    enabling.delete(vault.id);
  }
}

/** Un manifeste reçu hors d'une lecture complète (conflit, écriture depuis
 * un contexte qui n'a rien lu) : il doit s'ouvrir, dire sa révision, et ne
 * pas reculer — sinon on n'écrit pas par-dessus. */
function manifestState(vault: VaultView, m: VaultManifest | null): { revision: number; manifest: Manifest } | null {
  if (!m) return null;
  let manifest: Manifest;
  try {
    manifest = openManifest(vault.key, vault.id, unb64(m.ciphertext));
  } catch {
    integrity.set(vault.id, [{ kind: "unreadable" }]);
    throw new IntegrityError(vault.name);
  }
  const seen = seenCounter(vault.id);
  if (manifest.counter !== m.revision || (seen !== null && manifest.counter < seen)) {
    integrity.set(vault.id, [manifest.counter !== m.revision ? { kind: "mismatch", counter: manifest.counter, revision: m.revision } : { kind: "rollback", counter: manifest.counter, seen: seen! }]);
    throw new IntegrityError(vault.name);
  }
  observeCounter(vault.id, manifest.counter);
  return { revision: m.revision, manifest };
}

/** Une écriture et le manifeste qui l'accompagne : `change` y reporte ce
 * qu'elle fait, `send` l'envoie. Si quelqu'un a écrit entre-temps
 * (`manifest_conflict`), on repart du manifeste courant — il vient d'un
 * membre, le serveur ne sait pas le fabriquer. Sur un vault sans manifeste,
 * on écrit comme avant ; s'il en a reçu un entre-temps, on le reprend. */
async function withManifest<T>(vault: VaultView, change: (m: Manifest) => void, send: (manifest?: ManifestWrite) => Promise<T>): Promise<T> {
  if (integrity.get(vault.id)?.length) throw new IntegrityError(vault.name);
  let state = manifests.get(vault.id) ?? manifestState(vault, await api.manifest(vault.id));
  for (let attempt = 0; ; attempt++) {
    if (!state) {
      try {
        return await send(undefined);
      } catch (e) {
        if (attempt < 3 && e instanceof ApiError && e.code === "manifest_required") {
          state = manifestState(vault, await api.manifest(vault.id));
          continue;
        }
        throw e;
      }
    }
    const next = nextManifest(state.manifest, state.revision);
    change(next);
    try {
      const out = await send({ ciphertext: b64(sealManifest(vault.key, vault.id, next)), base_revision: state.revision });
      manifests.set(vault.id, { revision: next.counter, manifest: next });
      observeCounter(vault.id, next.counter);
      return out;
    } catch (e) {
      if (attempt < 3 && e instanceof ApiError && e.code === "manifest_conflict") {
        state = manifestState(vault, (e.extra.current as VaultManifest | null) ?? null);
        continue;
      }
      throw e;
    }
  }
}

/** Prendre acte d'un écart : ce que sert le serveur devient la référence.
 * Qui peut écrire réécrit le manifeste d'après les items servis (un
 * serveur restauré depuis une sauvegarde, un écart connu) ; un lecteur ne
 * fait qu'accepter le compteur — l'écart reviendra tant qu'un membre qui
 * écrit ne l'a pas réglé. */
export async function acceptIntegrity(vault: VaultView): Promise<void> {
  const page = await api.items(vault.id);
  const live = page.items.filter((i) => !i.deleted);
  if (page.manifest && canWrite(vault.role) && !vault.emergency) {
    const m = manifestOf(page.manifest.revision + 1, live.map((i) => ({ id: i.id, ciphertext: unb64(i.ciphertext) })));
    const res = await api.putManifest(vault.id, { ciphertext: b64(sealManifest(vault.key, vault.id, m)), base_revision: page.manifest.revision, vault_revision: page.revision });
    acceptCounter(vault.id, res.revision);
    manifests.set(vault.id, { revision: res.revision, manifest: m });
  } else {
    acceptCounter(vault.id, page.manifest?.revision ?? null);
    manifests.delete(vault.id);
  }
  integrity.delete(vault.id);
}

/** L'écriture d'un élément refusée parce qu'il a changé entre-temps
 * (`409 revision_mismatch`). `current` : sa version sur le serveur, telle que
 * le refus la joint — chiffrée, `null` s'il n'y est pas ; supprimé, il est
 * là avec `deleted`. De quoi proposer une fusion (`lib/merge.ts`). */
export class RevisionConflict extends Error {
  constructor(public readonly current: Item | null) {
    super(t("Cet élément a été modifié entre-temps par quelqu'un d'autre : rechargez-le avant de réessayer."));
  }
}

/** Écrit un payload. `baseRevision` = verrou optimiste : `undefined` pour
 * une création, la révision lue pour une modification. */
export async function putPayload(vault: VaultView, payload: Payload, baseRevision?: number): Promise<Item> {
  const id = payloadId(payload);
  const plain = utf8.encode(JSON.stringify(payload));
  // La clé propre d'un élément restreint, sinon celle du vault.
  const ciphertext = c.sealItem(sealingKey(vault, id), vault.id, id, payload.kind, plain);
  try {
    return await withManifest(
      vault,
      (m) => { m.items[id] = itemDigest(ciphertext); },
      (manifest) => api.putItem(vault.id, id, { item_type: payload.kind, ciphertext: b64(ciphertext), base_revision: baseRevision, manifest }),
    );
  } catch (e) {
    if (e instanceof ApiError && e.code === "revision_mismatch") throw new RevisionConflict((e.extra.current as Item | null) ?? null);
    throw e;
  }
}

/** Une petite modification d'un item (épingler, ranger dans un dossier,
 * retirer un code 2FA, joindre un fichier) : s'il a changé entre-temps, elle
 * est rejouée sur la version du serveur — elle ne touche qu'un champ, pas
 * besoin de fusion (`MergeDialog`, pour les formulaires). `edit` rend la
 * version modifiée, ou `null` s'il n'y a rien à y faire. Rend ce qui a été
 * écrit (`null` : rien). Supprimé entre-temps : l'erreur d'origine. */
export async function changeItem(vault: VaultView, item: { revision: number; payload: Payload }, edit: (p: Payload) => Payload | null): Promise<Payload | null> {
  const first = edit(item.payload);
  if (!first) return null;
  try {
    await putPayload(vault, first, item.revision);
    return first;
  } catch (e) {
    const cur = e instanceof RevisionConflict ? e.current : null;
    const theirs = cur && !cur.deleted ? decodeItem(vault, cur) : null;
    if (!theirs?.ok) throw e;
    const again = edit(theirs.payload);
    if (!again) return null;
    await putPayload(vault, again, theirs.revision);
    return again;
  }
}

/** Copie une entité dans un autre vault : même id (une entité ne vit que
 * dans un vault, Guiterm supprime la copie en trop), re-chiffrée sous
 * l'autre clé. */
export async function moveItem(from: VaultView, to: VaultView, item: DecodedItem & { ok: true }) {
  await putPayload(to, item.payload);
  // Ses pièces jointes le suivent (sans re-chiffrement : leur clé est dans
  // l'item), avant qu'il parte d'ici.
  for (const a of (payloadEntity(item.payload).attachments as { id: string }[] | undefined) ?? []) {
    try {
      await api.moveAttachment(from.id, a.id, { vault_id: to.id, item_id: item.id });
    } catch (e) {
      // Déjà partie (effacée, ou déplacée par une tentative précédente).
      if (!(e instanceof ApiError && e.status === 404)) throw e;
    }
  }
  // Pas une suppression : l'item ne va pas dans la corbeille d'ici.
  await deleteItem(from, item.id, { moved: true });
}

/** Supprime un item (pierre tombale, et sa dernière version à la corbeille
 * sauf `moved`), le manifeste avec. */
export async function deleteItem(vault: VaultView, id: string, opts: { moved?: boolean } = {}): Promise<void> {
  await withManifest(
    vault,
    (m) => { delete m.items[id]; },
    (manifest) => api.deleteItem(vault.id, id, { moved: opts.moved, manifest }),
  );
  // Parti ailleurs, il n'est plus restreint ici (le serveur l'oublie aussi) :
  // ramené, il se scelle sous la clé du vault.
  if (opts.moved) itemKeys.delete(`${vault.id}/${id}`);
}

// ─── Historique et corbeille ────────────────────────────────────────────────

/** Déchiffre une version précédente (historique ou corbeille) — même clé et
 * même AAD que l'item : `decodeItem` s'y applique tel quel. */
export function decodeVersion(vault: VaultView, v: { item_id: string; item_type: string; revision: number; ciphertext: string; restricted?: boolean; item_key?: string }, at: string): DecodedItem {
  // La version d'un élément restreint s'ouvre avec sa clé : déjà connue, ou
  // donnée avec elle par la corbeille (l'élément n'est plus dans le vault).
  const restricted = v.restricted || itemKeys.has(`${vault.id}/${v.item_id}`);
  return decodeItem(vault, { id: v.item_id, vault_id: vault.id, item_type: v.item_type, revision: v.revision, ciphertext: v.ciphertext, deleted: false, created_at: at, updated_at: at, restricted, item_key: v.item_key }, true);
}

/** Restaure une version : la renvoyer telle quelle. `baseRevision` : la
 * révision courante de l'item, `undefined` s'il est dans la corbeille (il
 * est alors recréé). */
export async function restoreVersion(vault: VaultView, v: { item_id: string; item_type: string; ciphertext: string }, baseRevision: number | undefined): Promise<Item> {
  const ciphertext = unb64(v.ciphertext);
  try {
    return await withManifest(
      vault,
      (m) => { m.items[v.item_id] = itemDigest(ciphertext); },
      (manifest) => api.putItem(vault.id, v.item_id, { item_type: v.item_type, ciphertext: v.ciphertext, base_revision: baseRevision, manifest }),
    );
  } catch (e) {
    if (e instanceof ApiError && e.code === "revision_mismatch") throw new RevisionConflict((e.extra.current as Item | null) ?? null);
    throw e;
  }
}

// ─── Partage ────────────────────────────────────────────────────────────────

function publicKeyOf(email: string, publicKeyB64: string, expectedFingerprint: string): Uint8Array {
  const pk = unb64(publicKeyB64);
  if (fingerprintOf(pk) !== expectedFingerprint) {
    throw new Error(t("la clé publique de {0} ne correspond pas à l'empreinte vérifiée — partage refusé", email));
  }
  return pk;
}

/** Invite `email`. S'il a un compte, son empreinte doit avoir été épinglée
 * et la clé du vault part tout de suite ; sinon l'invitation part sans clé,
 * à compléter après son inscription. */
export async function invite(state: SessionState, vault: VaultView, email: string, role: Role): Promise<Invitation> {
  const normalized = email.trim().toLowerCase();
  const u = await api.lookup(normalized);
  let wrapped: string | undefined;
  if (u) {
    requirePinned(u.email, u.fingerprint);
    wrapped = b64(c.wrapVaultKey(state.account.keypair, publicKeyOf(u.email, u.public_key, u.fingerprint), vault.id, vault.key));
  }
  return api.invite(vault.id, { email: normalized, role, wrapped_vault_key: wrapped });
}

export async function completeInvitation(state: SessionState, vault: VaultView, inv: Invitation): Promise<Invitation> {
  if (!inv.invitee_public_key || !inv.invitee_fingerprint) throw new Error(t("L'invité n'a pas encore de clé publique."));
  requirePinned(inv.invitee_email, inv.invitee_fingerprint);
  const pk = publicKeyOf(inv.invitee_email, inv.invitee_public_key, inv.invitee_fingerprint);
  return api.completeInvitation(inv.id, b64(c.wrapVaultKey(state.account.keypair, pk, vault.id, vault.key)));
}

// ─── Groupes du vault (`docs/DROITS.md`) ───────────────────────────────────

export interface VaultGroupView {
  id: string;
  /** `null` : à renommer (perdu par une rotation, ou illisible). */
  name: string | null;
  members: string[];
}

export async function loadGroups(vault: VaultView): Promise<VaultGroupView[]> {
  const rows = await api.vaultGroups(vault.id);
  const nameOf = (g: (typeof rows)[number]): string | null => {
    try {
      return g.name_enc ? c.openGroupName(vault.key, vault.id, g.id, unb64(g.name_enc)) || null : null;
    } catch {
      return null;
    }
  };
  return rows.map((g) => ({ id: g.id, name: nameOf(g), members: g.members }));
}

export async function saveGroup(vault: VaultView, group: { id: string; name: string; members: string[] }): Promise<void> {
  await api.putVaultGroup(vault.id, group.id, { name_enc: b64(c.sealGroupName(vault.key, vault.id, group.id, group.name)), members: group.members });
}

export async function deleteGroup(vault: VaultView, id: string): Promise<void> {
  await api.deleteVaultGroup(vault.id, id);
}

// ─── Lecture restreinte (`docs/DROITS.md`, étape 3) ─────────────────────────

/** Les lecteurs effectifs d'un élément restreint : admins et propriétaire,
 * membres listés, membres des groupes listés (aucun si non restreint). */
export function effectiveReaders(readers: ItemReader[], members: VaultMember[], groups: VaultGroupView[]): Set<string> {
  if (!readers.length) return new Set();
  const out = new Set(members.filter((m) => m.role === "admin" || m.role === "owner").map((m) => m.user_id));
  for (const r of readers) {
    if (r.user_id) out.add(r.user_id);
    if (r.group_id) for (const u of groups.find((g) => g.id === r.group_id)?.members ?? []) out.add(u);
  }
  return out;
}

/** Restreindre la lecture d'un élément à `readers`, la changer, renouveler
 * sa clé, ou la rendre à tous (`readers` vide). L'élément et **toutes** ses
 * versions sont re-scellés sous une clé neuve (ou celle du vault), la clé
 * enveloppée pour chaque lecteur effectif — dont l'empreinte doit être
 * vérifiée, sinon le serveur pourrait glisser une clé à lui. Un seul envoi :
 * le serveur change tout ensemble ou rien. */
export async function setItemReaders(state: SessionState, vault: VaultView, item: DecodedItem & { ok: true }, readers: ItemReader[], members: VaultMember[], groups: VaultGroupView[]): Promise<void> {
  const effective = effectiveReaders(readers, members, groups);
  const recipients = [...effective].map((id) => {
    const m = members.find((x) => x.user_id === id);
    if (!m) throw new Error(t("Lecteur inconnu dans ce vault."));
    if (m.user_id !== state.user.id) requirePinned(m.email, m.fingerprint);
    return m;
  });
  const oldKey = sealingKey(vault, item.id);
  const newKey = readers.length ? randomBytes(c.KEY_LEN) : vault.key;
  const kind = item.payload.kind;
  const ciphertext = c.sealItem(newKey, vault.id, item.id, kind, utf8.encode(JSON.stringify(item.payload)));
  const versions = (await api.itemVersions(vault.id, item.id)).map((v) => ({
    revision: v.revision,
    ciphertext: b64(c.sealItem(newKey, vault.id, item.id, v.item_type, c.openItem(oldKey, vault.id, item.id, v.item_type, unb64(v.ciphertext)))),
  }));
  const keys = recipients.map((m) => ({
    user_id: m.user_id,
    wrapped_key: b64(c.wrapItemKey(state.account.keypair, publicKeyOf(m.email, m.public_key, m.fingerprint), vault.id, item.id, newKey)),
  }));
  let written: Item;
  try {
    written = await withManifest(
      vault,
      (m) => { m.items[item.id] = itemDigest(ciphertext); },
      (manifest) => api.putItemReaders(vault.id, item.id, { readers, ciphertext: b64(ciphertext), keys, versions, base_revision: item.revision, manifest }),
    );
  } catch (e) {
    if (e instanceof ApiError && e.code === "revision_mismatch") throw new RevisionConflict((e.extra.current as Item | null) ?? null);
    throw e;
  }
  setItemKey(`${vault.id}/${item.id}`, readers.length ? newKey : undefined, written.revision);
}

/** Les lecteurs qui attendent encore la clé d'un élément (nouvel admin,
 * nouveau membre d'un groupe lecteur) : ce client la leur pose, pour les
 * éléments qu'il a ouverts et les membres dont l'empreinte est vérifiée.
 * Rend combien restent en attente. */
export async function repairItemKeys(state: SessionState, vault: VaultView, members: VaultMember[]): Promise<number> {
  const missing = await api.missingItemKeys(vault.id);
  const keys: { item_id: string; user_id: string; wrapped_key: string }[] = [];
  for (const m of missing) {
    const key = itemKeys.get(`${vault.id}/${m.item_id}`);
    const member = members.find((x) => x.user_id === m.user_id);
    if (!key || !member) continue;
    if (member.user_id !== state.user.id && fingerprintTrust(member.email, member.fingerprint).kind !== "pinned") continue;
    keys.push({ item_id: m.item_id, user_id: m.user_id, wrapped_key: b64(c.wrapItemKey(state.account.keypair, publicKeyOf(member.email, member.public_key, member.fingerprint), vault.id, m.item_id, key)) });
  }
  if (keys.length) await api.addItemKeys(vault.id, keys);
  return missing.length - keys.length;
}

/** Nouvelle clé : chaque item est re-chiffré, une enveloppe est scellée vers
 * chaque membre restant — dont l'empreinte doit être vérifiée, sinon le
 * serveur pourrait glisser une clé à lui dans la liste. */
export async function rotateVaultKey(state: SessionState, vault: VaultView, members: VaultMember[]): Promise<void> {
  const fresh = await api.vault(vault.id);
  const page = await api.items(vault.id);
  const history = await api.vaultVersions(vault.id);
  const groups = supports("vaultGroups") ? await loadGroups(vault) : undefined;
  const newKey = randomBytes(c.KEY_LEN);
  const sealed = page.items.map((it) => {
    // Un élément à lecture restreinte n'est pas sous la clé du vault : il
    // ne bouge pas (ses lecteurs gardent sa clé propre).
    if (it.restricted) return { id: it.id, ciphertext: unb64(it.ciphertext) };
    const plain = c.openItem(vault.key, vault.id, it.id, it.item_type, unb64(it.ciphertext));
    return { id: it.id, ciphertext: c.sealItem(newKey, vault.id, it.id, it.item_type, plain) };
  });
  const items = sealed.map((it) => ({ id: it.id, ciphertext: b64(it.ciphertext) }));
  // Le manifeste suit la clé : les empreintes des items re-chiffrés, sous la
  // nouvelle clé (et il naît ici s'il n'y en avait pas).
  if (integrity.get(vault.id)?.length) throw new IntegrityError(vault.name);
  const manifest = page.manifest || AUTO_ENABLE_MANIFEST ? manifestOf((page.manifest?.revision ?? 0) + 1, sealed) : null;
  // L'historique et la corbeille suivent la clé. Une version qui ne s'ouvre
  // plus (altérée) repart telle quelle : illisible avant, illisible après,
  // mais elle ne bloque pas la rotation.
  const versions = history.map((v) => {
    let ciphertext = v.ciphertext;
    try {
      const plain = c.openItem(vault.key, vault.id, v.item_id, v.item_type, unb64(v.ciphertext));
      ciphertext = b64(c.sealItem(newKey, vault.id, v.item_id, v.item_type, plain));
    } catch {
      // gardée telle quelle
    }
    return { item_id: v.item_id, revision: v.revision, ciphertext };
  });
  const wrapped = members.map((m) => {
    if (m.user_id !== state.user.id) requirePinned(m.email, m.fingerprint);
    return { user_id: m.user_id, wrapped_vault_key: b64(c.wrapVaultKey(state.account.keypair, publicKeyOf(m.email, m.public_key, m.fingerprint), vault.id, newKey)) };
  });
  await api.rotateVaultKey(vault.id, {
    name_enc: b64(c.sealVaultName(newKey, vault.id, vault.name)),
    members: wrapped,
    items,
    versions,
    emergency: vault.role === "owner" ? await rotatedEmergencyKeys(state, vault.id, newKey) : undefined,
    manifest: manifest ? b64(sealManifest(newKey, vault.id, manifest)) : undefined,
    // Les noms des groupes suivent la clé ; un nom perdu (rotation d'un
    // client d'avant les groupes) repart vide, à renommer.
    groups: groups?.map((g) => ({ id: g.id, name_enc: b64(c.sealGroupName(newKey, vault.id, g.id, g.name ?? "")) })),
    base_revision: fresh.revision,
  });
  if (manifest) observeCounter(vault.id, manifest.counter);
  manifests.delete(vault.id);
}

/** Les contacts d'urgence qui couvrent ce vault, ré-enveloppés sous la
 * nouvelle clé — tous, ou aucun si l'un n'a pas son empreinte épinglée sur
 * cet appareil : le serveur marque alors les enveloppes à renouveler, et
 * la page « Accès d'urgence » les refait d'un appareil qui les connaît. */
async function rotatedEmergencyKeys(state: SessionState, vaultId: string, newKey: Uint8Array): Promise<{ grant_id: string; wrapped_vault_key: string }[] | undefined> {
  let grants: EmergencyGrant[];
  try {
    grants = (await api.emergency()).granted_by_me.filter((g) => g.vaults.some((v) => v.vault_id === vaultId));
  } catch {
    return undefined;
  }
  if (grants.some((g) => fingerprintTrust(g.grantee.email, g.grantee.fingerprint).kind !== "pinned")) return undefined;
  return grants.map((g) => ({
    grant_id: g.id,
    wrapped_vault_key: b64(c.wrapEmergencyKey(state.account.keypair, publicKeyOf(g.grantee.email, g.grantee.public_key, g.grantee.fingerprint), vaultId, newKey)),
  }));
}

// ─── Accès d'urgence (côté donneur) ─────────────────────────────────────────

/** Enveloppe chacun de ces vaults (dont on est propriétaire) pour le contact,
 * dont l'empreinte doit être épinglée. */
export function emergencyEnvelopes(state: SessionState, grantee: { email: string; public_key: string; fingerprint: string }, vaultIds: string[]): { vault_id: string; wrapped_vault_key: string }[] {
  requirePinned(grantee.email, grantee.fingerprint);
  const pk = publicKeyOf(grantee.email, grantee.public_key, grantee.fingerprint);
  return vaultIds.map((id) => {
    const v = vaultOf(state, id);
    if (v.role !== "owner") throw new Error(t("« {0} » : seuls les vaults dont vous êtes propriétaire se confient.", v.name));
    return { vault_id: id, wrapped_vault_key: b64(c.wrapEmergencyKey(state.account.keypair, pk, id, v.key)) };
  });
}

/** Les clés des éléments restreints des vaults qu'on confie, que nos
 * contacts d'urgence n'ont pas encore (élément restreint après la
 * désignation, clé renouvelée) : on ouvre la nôtre et on la ré-enveloppe
 * pour chaque contact dont l'empreinte est épinglée ici. Rend combien
 * restent à poser. */
export async function repairEmergencyItemKeys(state: SessionState): Promise<number> {
  const missing = await api.missingEmergencyItemKeys();
  const keys: { grant_id: string; vault_id: string; item_id: string; wrapped_key: string }[] = [];
  for (const m of missing) {
    const g = state.emergency?.granted_by_me.find((x) => x.id === m.grant_id);
    if (!g || fingerprintTrust(g.grantee.email, g.grantee.fingerprint).kind !== "pinned") continue;
    let own: Uint8Array;
    try {
      own = c.unwrapItemKey(state.account, m.vault_id, m.item_id, unb64(m.own_key)).key;
    } catch {
      continue;
    }
    const pk = publicKeyOf(g.grantee.email, g.grantee.public_key, g.grantee.fingerprint);
    keys.push({ grant_id: m.grant_id, vault_id: m.vault_id, item_id: m.item_id, wrapped_key: b64(c.wrapEmergencyItemKey(state.account.keypair, pk, m.vault_id, m.item_id, own)) });
    own.fill(0);
  }
  if (keys.length) await api.addEmergencyItemKeys(keys);
  return missing.length - keys.length;
}

/** Les désignations dont une enveloppe est à renouveler (clé du vault
 * tournée ailleurs) et qu'on peut refaire d'ici : on renvoie l'ensemble,
 * ré-enveloppé. Rend le nombre de désignations réparées. */
export async function repairEmergencyKeys(state: SessionState): Promise<number> {
  let repaired = 0;
  for (const g of state.emergency?.granted_by_me ?? []) {
    if (g.vaults.every((v) => v.has_key)) continue;
    if (fingerprintTrust(g.grantee.email, g.grantee.fingerprint).kind !== "pinned") continue;
    const ids = g.vaults.map((v) => v.vault_id).filter((id) => state.vaults.some((v) => v.id === id && v.role === "owner"));
    if (ids.length === 0) continue;
    await api.updateEmergency(g.id, { vaults: emergencyEnvelopes(state, g.grantee, ids) });
    repaired++;
  }
  return repaired;
}
