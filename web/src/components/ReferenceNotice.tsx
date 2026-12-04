/** Sur la fiche d'un élément : ses références `{REF:…}` qui ne se résolvent
 * pas (`lib/references.ts`) — laissées telles quelles dans les champs, et
 * dites ici. */
import type { Unresolved } from "../lib/references";
import { t } from "../lib/i18n";

export function ReferenceNotice({ unresolved }: { unresolved: Unresolved[] | undefined }) {
  if (!unresolved?.length) return null;
  const seen = new Set<string>();
  const unique = unresolved.filter((u) => !seen.has(u.token) && seen.add(u.token));
  const text = (u: Unresolved) =>
    u.reason === "cycle" ? t("Référence circulaire : {0}", u.token)
      : u.reason === "depth" ? t("Références trop imbriquées : {0}", u.token)
        : t("Référence sans cible dans ce vault : {0}", u.token);
  return (
    <div className="callout callout-warn flex flex-col gap-0.5">
      {unique.map((u) => <span key={u.token} className="min-w-0 truncate" title={u.token}>{text(u)}</span>)}
    </div>
  );
}
