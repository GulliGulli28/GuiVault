/** Les étiquettes de tous les vaults, pour la barre latérale et la page
 * d'une étiquette (`TagPage`) : comptées sans tenir compte de la casse,
 * sous la graphie la plus fréquente. Pur, testé (`tags.test.ts`). */
import { payloadEntity } from "./session";
import type { Payload } from "./types";

export interface TagCount {
  tag: string;
  count: number;
}

/** Les étiquettes d'un élément (secrets, hôtes, connexions, snippets). */
export function tagsOf(p: Payload): string[] {
  const tags = payloadEntity(p).tags;
  return Array.isArray(tags) ? tags.filter((t): t is string => typeof t === "string" && !!t.trim()).map((t) => t.trim()) : [];
}

/** Chaque étiquette et le nombre d'éléments qui la portent, par nom. */
export function tagCounts(payloads: readonly Payload[]): TagCount[] {
  const by = new Map<string, { count: number; spellings: Map<string, number> }>();
  for (const p of payloads) {
    const seen = new Set<string>();
    for (const tag of tagsOf(p)) {
      const key = tag.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      const e = by.get(key) ?? { count: 0, spellings: new Map() };
      e.count++;
      e.spellings.set(tag, (e.spellings.get(tag) ?? 0) + 1);
      by.set(key, e);
    }
  }
  return [...by.values()]
    .map((e) => ({ tag: [...e.spellings].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))[0][0], count: e.count }))
    .sort((a, b) => a.tag.localeCompare(b.tag));
}

/** L'élément porte-t-il cette étiquette (sans tenir compte de la casse) ? */
export function hasTag(p: Payload, tag: string): boolean {
  const t = tag.toLowerCase();
  return tagsOf(p).some((x) => x.toLowerCase() === t);
}
