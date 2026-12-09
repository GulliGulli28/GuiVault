/** Un lien `otpauth://` ouvert avec GuiVault (Android : « Ouvrir avec » d'un
 * lecteur de QR code, `OtpauthBridge`) : à quel identifiant ajouter le
 * code 2FA. Pur : `components/OtpauthHost.tsx` montre le choix, la page du
 * vault ouvre ensuite le formulaire pré-rempli (`pendingDraft.ts`) — rien
 * n'est écrit sans « Enregistrer ». */
import type { VaultItem } from "./allItems";
import { emptyPayload, uriHost } from "./items";
import { parseTotp } from "./totp";
import { canWrite, type Login, type Payload, type Role } from "./types";

export interface OtpauthOffer {
  uri: string;
  /** Le service (`issuer`) et le compte, tels que le lien les nomme. */
  issuer: string;
  account: string;
  /** Les identifiants qui ressemblent à ce service, les plus proches
   * d'abord. */
  matches: VaultItem[];
  /** Le vault d'un nouvel identifiant ; `null` : aucun où écrire. */
  vaultId: string | null;
}

/** Des lettres et des chiffres seulement : « Git Hub » = « github.com ». */
const squash = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

type LoginItem = VaultItem & { item: { payload: Extract<Payload, { kind: "login" }> } };

function writableLogins(items: VaultItem[]): LoginItem[] {
  return items.filter((v): v is LoginItem => !v.vault.emergency && canWrite(v.vault.role) && v.item.payload.kind === "login");
}

function sameService(login: Login, issuer: string): boolean {
  const want = squash(issuer);
  if (want.length < 2) return false;
  if (squash(login.name).includes(want)) return true;
  return login.uris.some((u) => !u.uri.startsWith("androidapp://") && squash(uriHost(u.uri)).includes(want));
}

/** `null` : pas un lien TOTP (un HOTP, un lien abîmé). `vaults` : ceux de
 * la session. */
export function otpauthOffer(items: VaultItem[], vaults: { id: string; kind: string; role: Role; emergency?: unknown }[], uri: string): OtpauthOffer | null {
  const text = uri.trim();
  if (!/^otpauth:\/\/totp\//i.test(text)) return null;
  const params = parseTotp(text);
  if (!params) return null;
  const account = params.label.toLowerCase();
  const scored = writableLogins(items)
    .map((v) => {
      const login = v.item.payload.login;
      const service = sameService(login, params.issuer);
      const user = !!account && login.username.trim().toLowerCase() === account;
      // Le service d'abord ; à défaut de service nommé, le compte seul.
      const score = service ? 2 + (user ? 1 : 0) : !params.issuer && user ? 1 : 0;
      return { v, score, hasTotp: !!login.totp };
    })
    .filter((s) => s.score > 0)
    .sort((a, b) => b.score - a.score || Number(a.hasTotp) - Number(b.hasTotp));
  const open = vaults.filter((v) => !v.emergency && canWrite(v.role));
  const target = open.find((v) => v.kind === "personal") ?? open[0];
  return { uri: text, issuer: params.issuer, account: params.label, matches: scored.slice(0, 5).map((s) => s.v), vaultId: target?.id ?? null };
}

/** Chercher un autre identifiant où l'ajouter. */
export function searchLogins(items: VaultItem[], query: string, limit = 6): VaultItem[] {
  const q = query.trim().toLowerCase();
  if (!q) return [];
  return writableLogins(items)
    .filter(({ item: { payload: { login } } }) =>
      login.name.toLowerCase().includes(q) || login.username.toLowerCase().includes(q) || login.uris.some((u) => u.uri.toLowerCase().includes(q)))
    .slice(0, limit);
}

/** Le formulaire de cet identifiant, avec ce code 2FA. */
export function withTotp(item: VaultItem, uri: string): Payload | null {
  const p = item.item.payload;
  return p.kind === "login" ? { ...p, login: { ...p.login, totp: uri } } : null;
}

/** Un nouvel identifiant pour ce code 2FA. */
export function newTotpLogin(offer: OtpauthOffer): Payload {
  const draft = emptyPayload("login") as Extract<Payload, { kind: "login" }>;
  draft.login.name = offer.issuer || offer.account;
  draft.login.username = offer.account;
  draft.login.totp = offer.uri;
  return draft;
}
