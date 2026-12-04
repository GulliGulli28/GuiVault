/** Une étiquette (`#/tag/<nom>`, barre latérale) : les éléments de tous les
 * vaults qui la portent, rangés par vault ; un clic ouvre l'élément dans
 * son vault. */
import { useMemo, useState } from "react";
import type { PageContext } from "../App";
import { useAllItems, type VaultItem } from "../lib/allItems";
import { indexItems, matchesQuery, toEntities } from "../lib/entities";
import { plural, t } from "../lib/i18n";
import { navigate } from "../lib/route";
import { hasTag } from "../lib/tags";
import { KIND_LABELS, type CustomIcon, type GuiVaultEntity } from "../lib/types";
import { EntityRow, EntityTags } from "./EntityRow";
import { ItemTile } from "./ItemTree";
import { Page } from "./Page";
import { Loading } from "./ui";
import { IconSearch } from "./ui-icons";

export function TagPage({ ctx, tag }: { ctx: PageContext; tag: string }) {
  const { items, loading } = useAllItems(ctx.session, ctx.error);
  const [q, setQ] = useState("");
  // Les entités de chaque vault (chemins de dossiers compris), puis celles
  // qui portent l'étiquette.
  const groups = useMemo(() => {
    const byVault = new Map<string, VaultItem[]>();
    for (const it of items) byVault.set(it.vault.id, [...(byVault.get(it.vault.id) ?? []), it]);
    const out: { vault: VaultItem["vault"]; entities: GuiVaultEntity[]; icons: CustomIcon[] }[] = [];
    for (const [, list] of byVault) {
      const tagged = new Set(list.filter((i) => hasTag(i.item.payload, tag)).map((i) => i.item.id));
      if (!tagged.size) continue;
      const entities = toEntities(list.map((i) => i.item)).filter((e) => tagged.has(e.id)).sort((a, b) => a.name.localeCompare(b.name));
      out.push({ vault: list[0].vault, entities, icons: indexItems(list.map((i) => i.item)).icons });
    }
    return out.sort((a, b) => a.vault.name.localeCompare(b.vault.name));
  }, [items, tag]);
  const total = groups.reduce((n, g) => n + g.entities.length, 0);
  const shown = groups.map((g) => ({ ...g, entities: g.entities.filter((e) => matchesQuery(e, q)) })).filter((g) => g.entities.length);

  return (
    <Page mobileBack={{ label: t("Accueil"), route: { page: "home" } }} title={<span><span className="text-[var(--c-text-muted)]">#</span>{tag}</span>} sub={loading && !total ? t("Lecture des vaults…") : plural(total, "{0} élément", "{0} éléments")}>
      {total > 6 && (
        <label className="relative block max-w-md">
          <IconSearch size={14} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--c-text-muted)]" />
          <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={t("Filtrer")} aria-label={t("Filtrer")} className="input pl-8" />
        </label>
      )}
      {loading && !total ? <Loading /> : !total ? <p className="text-[13px] text-[var(--c-text-muted)]">{t("Aucun élément ne porte cette étiquette.")}</p> : (
        <div className="flex flex-col gap-5">
          {shown.map((g) => (
            <section key={g.vault.id} className="flex flex-col gap-1">
              <h2 className="eyebrow">{g.vault.name}</h2>
              <div className="flex flex-col">
                {g.entities.map((e) => (
                  <EntityRow
                    key={e.id}
                    tile={<ItemTile entity={e} customIcons={g.icons} size="var(--entity-icon)" />}
                    title={e.name}
                    secondary={<>{e.subtitle && <span className="truncate">{e.subtitle}</span>}{e.tags && <EntityTags tags={e.tags} />}</>}
                    title_={`${KIND_LABELS[e.kind]}${e.path ? ` — ${e.path}` : ""}`}
                    onClick={() => navigate({ page: "vault", id: g.vault.id, item: e.id })}
                    className="cursor-pointer"
                  />
                ))}
              </div>
            </section>
          ))}
        </div>
      )}
    </Page>
  );
}
