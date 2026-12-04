/** Les références entre champs, à la KeePass : `{REF:P@I:<id>}` dans un
 * champ vaut le mot de passe de l'élément `<id>` — un mot de passe partagé
 * par plusieurs identifiants, tenu à un seul endroit.
 *
 * `{REF:<voulu>@<cherché>:<texte>}` (sans casse pour `REF`, les lettres)
 * - voulu : `T` nom, `U` utilisateur, `P` mot de passe, `A` adresse,
 *   `N` notes, `I` id ;
 * - cherché : `I` l'id de l'élément (avec ou sans tirets, sans casse : un
 *   UUID KeePass en 32 caractères hexadécimaux marche aussi), ou `T`, `U`,
 *   `P`, `A`, `N`, `O` (champs personnalisés) — le premier élément, par
 *   nom, dont le champ **contient** le texte (casse comprise, comme
 *   KeePass).
 *
 * Seulement entre éléments **du même vault** : l'appelant ne donne que
 * ceux-là, et ceux qu'il a pu ouvrir (un élément restreint fermé n'y est
 * pas). Résolu à l'usage (afficher, copier, remplir, taper :
 * `resolveForUse`), jamais à l'écriture : l'élément garde sa référence.
 * Une référence qu'on ne peut pas résoudre (introuvable, cycle, trop
 * profonde) reste telle quelle, et l'appelant le sait (`unresolved`).
 *
 * Miroir Rust : `crates/guivault-items/src/references.rs` (pour `gv`) — une
 * règle qui change ici change là-bas. */
import type { Payload, SecretKind } from "./types";

/** Comme KeePass (`SprEngine`) : au-delà, on s'arrête. */
export const MAX_DEPTH = 12;

const TOKEN = /\{REF:([TUPANI])@([TUPANIO]):([^}]*)\}/gi;

export interface Reference {
  /** Le texte de la référence, accolades comprises. */
  token: string;
  wanted: string;
  searchIn: string;
  text: string;
}

export type Unresolved = Reference & { reason: "missing" | "cycle" | "depth" | "locked" };

export function hasReferences(s: string | null | undefined): boolean {
  return !!s && /\{REF:/i.test(s);
}

export function parseReferences(s: string): Reference[] {
  return [...s.matchAll(TOKEN)].map((m) => ({ token: m[0], wanted: m[1].toUpperCase(), searchIn: m[2].toUpperCase(), text: m[3] }));
}

type Entity = Record<string, unknown> & { id: string; name?: unknown };

/** La clé de l'entité dans le JSON, pour les secrets — les seuls qui
 * portent ou reçoivent une référence. */
const ENTITY_KEY: Record<SecretKind, string> = { login: "login", note: "note", card: "card", identity: "identity", aws: "aws", "api-key": "apiKey", account: "account" };

function entityKey(kind: string): string | null {
  return (ENTITY_KEY as Record<string, string>)[kind] ?? null;
}

function entityOf(p: Payload): Entity | null {
  const key = entityKey(p.kind);
  const e = key ? (p as unknown as Record<string, unknown>)[key] : null;
  return e && typeof e === "object" ? (e as Entity) : null;
}

const str = (v: unknown) => (typeof v === "string" ? v : "");

/** Un champ d'un élément, par sa lettre KeePass ; `null` s'il n'en a pas. */
export function fieldOf(p: Payload, letter: string): string | null {
  const e = entityOf(p);
  if (!e) return null;
  switch (letter) {
    case "T": return str(e.name);
    case "I": return e.id;
    case "N": return p.kind === "note" ? p.note.content : str(e.notes);
    case "U":
      if (p.kind === "login" || p.kind === "account" || p.kind === "identity") return str(e.username);
      if (p.kind === "api-key") return p.apiKey.keyId;
      return null;
    case "P":
      if (p.kind === "login" || p.kind === "account") return str(e.password);
      if (p.kind === "api-key") return p.apiKey.secret;
      return null;
    case "A":
      if (p.kind === "login") return p.login.uris[0]?.uri ?? "";
      if (p.kind === "api-key") return p.apiKey.url;
      return null;
    default: return null;
  }
}

const bareId = (s: string) => s.replace(/-/g, "").toLowerCase();

function findTarget(ref: Reference, items: Payload[]): Payload | null {
  if (ref.searchIn === "I") {
    const want = bareId(ref.text.trim());
    return want ? items.find((p) => entityOf(p) && bareId(entityOf(p)!.id) === want) ?? null : null;
  }
  if (!ref.text) return null;
  const sorted = items.filter((p) => entityOf(p)).sort((a, b) => str(entityOf(a)!.name).localeCompare(str(entityOf(b)!.name)) || entityOf(a)!.id.localeCompare(entityOf(b)!.id));
  return sorted.find((p) => {
    if (ref.searchIn === "O") return ((entityOf(p)!.fields as { value?: unknown }[] | undefined) ?? []).some((f) => str(f.value).includes(ref.text));
    return fieldOf(p, ref.searchIn)?.includes(ref.text) ?? false;
  }) ?? null;
}

export interface Resolution {
  value: string;
  /** Les éléments dont une valeur a été reprise (ou l'aurait été). */
  targets: Payload[];
  unresolved: Unresolved[];
}

/** `readable` : faux pour un élément qu'on ne peut pas encore lire (protégé,
 * pas déverrouillé) — sa référence reste, marquée `locked`. */
export function resolveText(s: string, items: Payload[], readable: (p: Payload) => boolean = () => true): Resolution {
  const targets = new Map<string, Payload>();
  const unresolved: Unresolved[] = [];
  const walk = (text: string, stack: string[]): string => {
    if (!hasReferences(text)) return text;
    return text.replace(TOKEN, (token, w: string, s: string, t: string) => {
      const ref: Reference = { token, wanted: w.toUpperCase(), searchIn: s.toUpperCase(), text: t };
      const target = findTarget(ref, items);
      const fail = (reason: Unresolved["reason"]) => {
        unresolved.push({ ...ref, reason });
        return token;
      };
      if (!target) return fail("missing");
      const id = entityOf(target)!.id;
      targets.set(id, target);
      if (stack.includes(id)) return fail("cycle");
      if (stack.length >= MAX_DEPTH) return fail("depth");
      if (!readable(target)) return fail("locked");
      const v = fieldOf(target, ref.wanted);
      if (v === null) return fail("missing");
      return walk(v, [...stack, id]);
    });
  };
  return { value: walk(s, []), targets: [...targets.values()], unresolved };
}

/** Ce qui ne se résout pas : les liens, les pièces jointes, les passkeys,
 * l'historique (les valeurs d'avant gardent leur texte), et les séquences
 * de saisie automatique — une valeur collée dans une séquence y serait lue
 * comme des touches (`{`, `+`, `^`…) ; leurs `{USERNAME}`, `{PASSWORD}`
 * prennent déjà les valeurs résolues. */
const SKIP = new Set(["id", "groupId", "accountId", "attachments", "passkeys", "passwordHistory", "favicon", "icon", "tags", "reprompt", "favorite", "autoType"]);

export interface ResolvedPayload {
  payload: Payload;
  targets: Payload[];
  unresolved: Unresolved[];
}

/** Une copie de l'élément, ses références remplacées par leur valeur — pour
 * l'afficher ou s'en servir, jamais pour l'écrire. Sans référence, rend
 * l'élément lui-même. Ses propres champs comptent : `{REF:U@I:<son id>}`
 * dans son mot de passe vaut son utilisateur. */
export function resolvePayload(p: Payload, items: Payload[], readable: (p: Payload) => boolean = () => true): ResolvedPayload {
  const e = entityOf(p);
  if (!e || !JSON.stringify(e).match(/\{REF:/i)) return { payload: p, targets: [], unresolved: [] };
  // L'élément lui-même dans sa version d'ici (un brouillon, une version
  // précédente), pas celle de la liste.
  const pool = [p, ...items.filter((x) => entityOf(x)?.id !== e.id)];
  const targets = new Map<string, Payload>();
  const unresolved: Unresolved[] = [];
  const visit = (v: unknown, key: string | null): unknown => {
    if (key !== null && SKIP.has(key)) return v;
    if (typeof v === "string") {
      if (!hasReferences(v)) return v;
      const r = resolveText(v, pool, readable);
      for (const t of r.targets) targets.set(entityOf(t)!.id, t);
      unresolved.push(...r.unresolved);
      return r.value;
    }
    if (Array.isArray(v)) return v.map((x) => visit(x, null));
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, visit(x, k)]));
    return v;
  };
  const copy = { ...p, [entityKey(p.kind)!]: visit(e, null) } as Payload;
  if (!targets.size && !unresolved.length) return { payload: p, targets: [], unresolved: [] };
  return { payload: copy, targets: [...targets.values()].filter((t) => entityOf(t)!.id !== e.id), unresolved };
}

/** L'élément tel qu'on s'en sert (fiche, copie, remplissage, saisie
 * automatique) : ses références résolues parmi `items` — **les éléments
 * ouverts du même vault**. S'il lit un élément protégé (`reprompt`), la
 * copie l'est aussi : les gardes qui demandent le mot de passe maître avant
 * de s'en servir (`useReprompt`, le service worker de l'extension) le
 * demandent pour lui. Jamais à écrire : l'original garde ses références. */
export function resolveForUse(p: Payload, items: Payload[]): ResolvedPayload {
  const r = resolvePayload(p, items);
  if (r.payload === p || !r.targets.some((t) => entityOf(t)!.reprompt === true)) return r;
  return { ...r, payload: { ...r.payload, [entityKey(p.kind)!]: { ...entityOf(r.payload)!, reprompt: true } } as Payload };
}

/** Les éléments ouverts d'un vault : ceux qui ont des références, résolus
 * (`resolveForUse`) parmi les autres. Clé : l'élément lui-même — un
 * élément sans référence n'y est pas, il sert tel quel (`forUse`). */
export function resolveAll(items: Payload[]): Map<Payload, ResolvedPayload> {
  const out = new Map<Payload, ResolvedPayload>();
  for (const p of items) {
    const r = resolveForUse(p, items);
    if (r.payload !== p || r.unresolved.length) out.set(p, r);
  }
  return out;
}

/** L'élément tel qu'on s'en sert, d'après `resolveAll`. */
export function forUse(resolved: Map<Payload, ResolvedPayload>, p: Payload): Payload {
  return resolved.get(p)?.payload ?? p;
}

/** Pour le texte d'une référence à insérer : `{REF:P@I:<id>}`. */
export function referenceTo(id: string, wanted: "T" | "U" | "P" | "A" | "N" = "P"): string {
  return `{REF:${wanted}@I:${id}}`;
}

/** À l'import d'une base KeePass : les UUID KeePass (32 caractères
 * hexadécimaux) des `@I:` deviennent les ids des éléments importés. Un UUID
 * inconnu de la base reste tel quel (introuvable, donc signalé). */
export function rewriteReferenceIds(s: string, ids: Map<string, string>): string {
  if (!hasReferences(s)) return s;
  return s.replace(TOKEN, (token, w: string, si: string, t: string) => {
    if (si.toUpperCase() !== "I") return token;
    const id = ids.get(bareId(t.trim()));
    return id ? `{REF:${w.toUpperCase()}@I:${id}}` : token;
  });
}
