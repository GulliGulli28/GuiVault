/** La session de l'extension, persistée entre deux ouvertures du popup.
 *
 * - `chrome.storage.session` : jetons, clés du compte, clés et noms des
 *   vaults, items déchiffrés. Mémoire du navigateur, jamais sur disque,
 *   effacée à sa fermeture — et par nous au verrouillage.
 * - `chrome.storage.local` : ce qui n'est pas secret et doit survivre
 *   (URL du serveur, e-mail, délai de verrouillage). */
import { setTokens } from "../../src/lib/api";
import { deserializeSession, serializeSession, type StoredSession } from "../../src/lib/persist";
import type { ManifestProblem } from "../../src/lib/manifest";
import { rememberItemKeys, type AccountBlobs, type DecodedItem, type PendingLogin, type SessionState } from "../../src/lib/session";
import type { Payload, TokenPair, UserProfile } from "../../src/lib/types";

export const LOCK_ALARM = "guivault-lock";

export interface Settings {
  serverUrl: string;
  email: string;
  /** Minutes d'inactivité avant verrouillage ; 0 = jamais (jusqu'à la
   * fermeture du navigateur). */
  lockMinutes: number;
  /** Le bouton GuiVault dans les champs de mot de passe des pages. */
  inlineAutofill: boolean;
  /** Remplir de lui-même le champ de code (TOTP) d'une page quand un seul
   * identifiant du site a un secret TOTP. */
  autoTotp: boolean;
  /** Motifs de champs de code en plus de ceux reconnus d'office, un par
   * ligne : `regex` (comparée au nom, à l'id, au libellé… du champ) ou
   * `regex d'URL => regex de champ`. */
  otpPatterns: string;
  /** Un serveur, ou un coffre local de l'application GuiVault par son hôte
   * natif (`nativeHost.ts`) — et lequel. */
  mode: "server" | "local";
  localPath: string;
  /** Récupérer l'icône du site des identifiants (`siteIcons.ts`) :
   * désactivé par défaut, le site voit l'adresse IP. */
  siteIcons: boolean;
}

export const DEFAULT_SETTINGS: Settings = { serverUrl: "", email: "", lockMinutes: 15, inlineAutofill: true, autoTotp: true, otpPatterns: "", mode: "server", localPath: "", siteIcons: false };

export interface OtpRule {
  url: RegExp | null;
  field: RegExp;
}

/** Les lignes de `otpPatterns`, compilées ; `errors` : les numéros des
 * lignes qui ne se compilent pas (ignorées). */
export function parseOtpPatterns(text: string): { rules: OtpRule[]; errors: number[] } {
  const rules: OtpRule[] = [];
  const errors: number[] = [];
  text.split("\n").forEach((raw, i) => {
    const line = raw.trim();
    if (!line || line.startsWith("#")) return;
    const cut = line.indexOf("=>");
    try {
      if (cut >= 0) rules.push({ url: new RegExp(line.slice(0, cut).trim(), "i"), field: new RegExp(line.slice(cut + 2).trim(), "i") });
      else rules.push({ url: null, field: new RegExp(line, "i") });
    } catch {
      errors.push(i + 1);
    }
  });
  return { rules, errors };
}

/** Les items d'un vault, tels que déchiffrés à une révision donnée, et les
 * écarts à son manifeste trouvés à cette lecture : tant qu'il y en a, ni le
 * popup ni le service worker n'y écrivent (`vaultops.ts`). */
export interface ItemsCache {
  [vaultId: string]: { revision: number; items: DecodedItem[]; problems?: ManifestProblem[] };
}

export async function loadSettings(): Promise<Settings> {
  const r = await chrome.storage.local.get("settings");
  return { ...DEFAULT_SETTINGS, ...(r.settings as Partial<Settings> | undefined) };
}

export async function saveSettings(s: Settings) {
  await chrome.storage.local.set({ settings: s });
}

export async function loadSession(): Promise<{ state: SessionState; tokens: TokenPair } | null> {
  const r = await chrome.storage.session.get("session");
  const s = r.session as StoredSession | undefined;
  if (!s) return null;
  const state = deserializeSession(s);
  setTokens(s.tokens);
  return { state, tokens: s.tokens };
}

export async function saveSession(state: SessionState, tokens: TokenPair) {
  await chrome.storage.session.set({ session: serializeSession(state, tokens) });
}

/** Les jetons tournent à chaque rafraîchissement : ceux de la session
 * ouverte, ou ceux d'une session verrouillée qu'on rouvre. */
export async function saveTokens(tokens: TokenPair) {
  const r = await chrome.storage.session.get(["session", "locked"]);
  const s = r.session as StoredSession | undefined;
  if (s) await chrome.storage.session.set({ session: { ...s, tokens } });
  const l = r.locked as LockedSession | undefined;
  if (l) await chrome.storage.session.set({ locked: { ...l, tokens } });
}

/** Charger le cache repose les clés des éléments à lecture restreinte :
 * toute écriture part d'un élément qu'il a donné — la sienne, mais aussi
 * celles qu'elle entraîne (un compte et ce qui le reprend, une icône de
 * site) — et sans sa clé, il serait re-scellé sous celle du vault. */
export async function loadItemsCache(): Promise<ItemsCache> {
  const r = await chrome.storage.session.get("items");
  const cache = (r.items as ItemsCache | undefined) ?? {};
  for (const [vaultId, v] of Object.entries(cache)) rememberItemKeys(vaultId, v.items);
  return cache;
}

export async function saveItemsCache(cache: ItemsCache) {
  await chrome.storage.session.set({ items: cache });
}

// ─── Où en était le popup ────────────────────────────────────────────────────
//
// Un clic hors du popup le ferme, et avec lui son état React. On le garde
// ici — en mémoire de session, parce qu'un brouillon de formulaire peut
// contenir un secret — pour rouvrir au même endroit. Effacé au verrouillage
// comme le reste.

export type PopupView =
  | { kind: "list" }
  | { kind: "detail"; id: string }
  | { kind: "edit"; id: string }
  | { kind: "new"; vaultId: string; itemKind: Payload["kind"] }
  | { kind: "settings" };

export interface PopupState {
  tab: "vaults" | "totp" | "generator";
  view: PopupView;
  query: string;
  filter: string;
  /** Le formulaire en cours (`new` ou `edit`), tel qu'on l'a laissé. */
  draft: Payload | null;
  at: number;
}

/** Au-delà, on rouvre sur la liste (un brouillon, lui, est toujours repris). */
export const POPUP_STATE_TTL_MS = 15 * 60_000;

export async function loadPopupState(): Promise<PopupState | null> {
  const r = await chrome.storage.session.get("popup");
  return (r.popup as PopupState | undefined) ?? null;
}

export async function savePopupState(state: PopupState) {
  await chrome.storage.session.set({ popup: state });
}

/** Le dernier identifiant rempli dans un onglet : une page de SSO qui suit
 * (autre domaine, même onglet) peut demander *son* code TOTP. */
export const RECENT_FILL_TTL_MS = 10 * 60_000;

export async function noteRecentFill(tabId: number, loginId: string) {
  const r = await chrome.storage.session.get("recentFill");
  const all = (r.recentFill as Record<string, { id: string; at: number }> | undefined) ?? {};
  all[tabId] = { id: loginId, at: Date.now() };
  await chrome.storage.session.set({ recentFill: all });
}

export async function recentFill(tabId: number): Promise<string | null> {
  const r = await chrome.storage.session.get("recentFill");
  const e = ((r.recentFill as Record<string, { id: string; at: number }> | undefined) ?? {})[tabId];
  return e && Date.now() - e.at < RECENT_FILL_TTL_MS ? e.id : null;
}

export type LockReason = "manual" | "timeout" | "expired" | "signout";

/** Une session du serveur verrouillée (`docs/DEVERROUILLAGE.md`) : les clés
 * et les items déchiffrés sont effacés ; restent les jetons (la session du
 * serveur continue), le profil et le compte enveloppé — de quoi rouvrir avec
 * le mot de passe maître, une passkey ou le PIN, sans second facteur. */
export interface LockedSession {
  serverUrl: string;
  tokens: TokenPair;
  user: UserProfile;
  blobs: AccountBlobs;
  at: number;
}

export async function loadLocked(): Promise<LockedSession | null> {
  const r = await chrome.storage.session.get("locked");
  return (r.locked as LockedSession | undefined) ?? null;
}

/** Rouverte : la session ouverte la remplace. */
export async function clearLocked() {
  await chrome.storage.session.remove("locked");
}

/** Ce qui survit au verrouillage, en plus de la session verrouillée : le
 * PIN scellé et l'effacement du presse-papiers en attente. */
const KEPT_WHEN_LOCKED = ["locked", "pin"] as const;

/** Verrouille. Une session du serveur passe à l'état verrouillé ; un coffre
 * local, une copie hors ligne, une session expirée ou « Se déconnecter »
 * (`signout`) effacent tout — le prochain popup demande le mot de passe
 * maître, et dit pourquoi (`reason`). */
export async function lock(reason: LockReason = "manual") {
  const r = await chrome.storage.session.get(["session", CLIPBOARD_CLEAR_KEY, ...KEPT_WHEN_LOCKED]);
  const kept: Record<string, unknown> = {};
  // Verrouiller n'annule pas l'effacement du presse-papiers en attente.
  if (r[CLIPBOARD_CLEAR_KEY]) kept[CLIPBOARD_CLEAR_KEY] = r[CLIPBOARD_CLEAR_KEY];
  if (reason === "manual" || reason === "timeout") {
    const s = r.session as StoredSession | undefined;
    const settings = await loadSettings();
    if (s && s.blobs && !s.offline && !s.local && settings.serverUrl) {
      kept.locked = { serverUrl: settings.serverUrl, tokens: s.tokens, user: s.user, blobs: s.blobs, at: Date.now() } satisfies LockedSession;
    } else if (r.locked) kept.locked = r.locked;
    if (kept.locked && r.pin) kept.pin = r.pin;
  }
  await chrome.storage.session.clear();
  if (Object.keys(kept).length) await chrome.storage.session.set(kept);
  await chrome.alarms.clear(LOCK_ALARM);
  await chrome.storage.local.set({ lockReason: reason });
}

// ─── Déverrouiller sans le mot de passe ─────────────────────────────────────

/** Le PIN posé pour cette session (`docs/DEVERROUILLAGE.md`, étape 3) : la
 * user key scellée sous `Argon2id(PIN) ‖ part du serveur`. En mémoire
 * seulement : il meurt avec le navigateur, et avec la session. */
export interface PinSeal {
  userId: string;
  salt: string;
  sealed: string;
}

export async function loadPin(): Promise<PinSeal | null> {
  const r = await chrome.storage.session.get("pin");
  return (r.pin as PinSeal | undefined) ?? null;
}

export async function savePin(pin: PinSeal | null) {
  if (pin) await chrome.storage.session.set({ pin });
  else await chrome.storage.session.remove("pin");
}

/** Une connexion arrêtée au second facteur, que le popup de la barre
 * d'outils confie à la fenêtre détachée qui fera signer la clé de sécurité
 * (`relay.ts`) — le popup, lui, se fermerait. Elle contient la clé étirée du
 * mot de passe : en mémoire seulement, le temps du défi (cinq minutes), et
 * retirée dès qu'on la lit. */
export interface StashedLogin {
  serverUrl: string;
  pending: PendingLogin;
  expiresAt: number;
}

export async function stashLogin(serverUrl: string, pending: PendingLogin) {
  await chrome.storage.session.set({ pendingLogin: { serverUrl, pending, expiresAt: Date.now() + 5 * 60_000 } satisfies StashedLogin });
}

export async function takeStashedLogin(): Promise<StashedLogin | null> {
  const r = await chrome.storage.session.get("pendingLogin");
  await chrome.storage.session.remove("pendingLogin");
  const s = r.pendingLogin as StashedLogin | undefined;
  return s && s.expiresAt > Date.now() ? s : null;
}

/** Le PIN lui-même, scellé sous la user key (`sealPinText`), sur le disque :
 * il ne s'ouvre qu'une fois le compte rouvert (mot de passe ou passkey), et
 * sert alors à réarmer le PIN pour la nouvelle session — sans le redemander
 * à chaque démarrage du navigateur. Un par compte et par serveur. */
export interface PinSetting {
  serverUrl: string;
  userId: string;
  sealedPin: string;
}

export async function loadPinSetting(serverUrl: string, userId: string): Promise<PinSetting | null> {
  const r = await chrome.storage.local.get("pinSettings");
  return ((r.pinSettings as PinSetting[] | undefined) ?? []).find((p) => p.serverUrl === serverUrl && p.userId === userId) ?? null;
}

export async function savePinSetting(serverUrl: string, userId: string, entry: PinSetting | null) {
  const r = await chrome.storage.local.get("pinSettings");
  const others = ((r.pinSettings as PinSetting[] | undefined) ?? []).filter((p) => !(p.serverUrl === serverUrl && p.userId === userId));
  await chrome.storage.local.set({ pinSettings: entry ? [...others, entry] : others });
}

/** La passkey de l'extension (étape 2) : l'identifiant WebAuthn, le sel de
 * la PRF et la user key scellée sous la clé qu'elle tire. Sur le disque
 * (`storage.local`) : sans l'authentificateur, rien ne s'ouvre. Une par
 * compte et par serveur. */
export interface PasskeyUnlock {
  serverUrl: string;
  userId: string;
  credentialId: string;
  salt: string;
  sealed: string;
  createdAt: string;
  /** Une passkey du compte, sur le domaine du serveur (un téléphone…),
   * lue par la page relais du serveur (`relay.ts`) ; absent : une passkey
   * propre à l'extension. */
  relay?: boolean;
}

export async function loadPasskeyUnlocks(): Promise<PasskeyUnlock[]> {
  const r = await chrome.storage.local.get("passkeyUnlock");
  return (r.passkeyUnlock as PasskeyUnlock[] | undefined) ?? [];
}

export async function findPasskeyUnlock(serverUrl: string, userId: string): Promise<PasskeyUnlock | null> {
  return (await loadPasskeyUnlocks()).find((p) => p.serverUrl === serverUrl && p.userId === userId) ?? null;
}

export async function savePasskeyUnlock(serverUrl: string, userId: string, entry: PasskeyUnlock | null) {
  const others = (await loadPasskeyUnlocks()).filter((p) => !(p.serverUrl === serverUrl && p.userId === userId));
  await chrome.storage.local.set({ passkeyUnlock: entry ? [...others, entry] : others });
}

// ─── Presse-papiers ─────────────────────────────────────────────────────────

/** L'effacement du presse-papiers en attente (`lib/clipboard.ts`) : le popup
 * se ferme au premier clic ailleurs, le service worker s'en charge. Il n'en
 * garde que l'empreinte (SHA-256) de ce qui a été copié, en mémoire de
 * session — jamais la valeur, jamais sur disque. */
export const CLIPBOARD_ALARM = "guivault-clipboard";
const CLIPBOARD_CLEAR_KEY = "clipboardClear";

export async function scheduleClipboardClear(hash: string, delayMs: number) {
  await chrome.storage.session.set({ [CLIPBOARD_CLEAR_KEY]: hash });
  // Une alarme ne part pas avant 30 s.
  await chrome.alarms.create(CLIPBOARD_ALARM, { when: Date.now() + Math.max(delayMs, 30_000) });
}

export async function takeClipboardClear(): Promise<string | null> {
  const r = await chrome.storage.session.get(CLIPBOARD_CLEAR_KEY);
  await chrome.storage.session.remove(CLIPBOARD_CLEAR_KEY);
  return typeof r[CLIPBOARD_CLEAR_KEY] === "string" ? (r[CLIPBOARD_CLEAR_KEY] as string) : null;
}

export async function lockReason(): Promise<LockReason | null> {
  const r = await chrome.storage.local.get("lockReason");
  return (r.lockReason as LockReason | undefined) ?? null;
}

export async function clearLockReason() {
  await chrome.storage.local.remove("lockReason");
}

/** (Re)pose l'alarme de verrouillage : chaque ouverture du popup repousse
 * l'échéance. */
export async function touchLock(minutes: number) {
  await chrome.alarms.clear(LOCK_ALARM);
  if (minutes > 0) await chrome.alarms.create(LOCK_ALARM, { delayInMinutes: minutes });
}
