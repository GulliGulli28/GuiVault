import { readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const WEB = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SKIP = new Set(["node_modules", "test-results", ".vite"]);

/** Les noms d'un dossier qui ne diffèrent que par la casse : sous Windows
 * (et macOS), c'est le même fichier — `Unlock.tsx` et `unlock.ts` ont cassé
 * les builds Windows du CI. */
function collisions(dir: string, out: string[] = []): string[] {
  const entries = readdirSync(dir, { withFileTypes: true }).filter((e) => !SKIP.has(e.name) && !e.name.startsWith("dist"));
  const seen = new Map<string, string>();
  for (const e of entries) {
    // Sans extension : `./unlock` se résout vers `unlock.ts` comme `Unlock.tsx`.
    const key = e.name.replace(/\.(tsx?|mjs|js)$/, "").toLowerCase();
    const other = seen.get(key);
    if (other) out.push(`${path.relative(WEB, dir)}: ${other} / ${e.name}`);
    else seen.set(key, e.name);
    if (e.isDirectory()) collisions(path.join(dir, e.name), out);
  }
  return out;
}

describe("noms de fichiers", () => {
  it("aucun ne diffère d'un autre seulement par la casse (Windows)", () => {
    expect(collisions(WEB)).toEqual([]);
  });
});
