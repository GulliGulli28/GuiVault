/** Insérer une référence `{REF:…}` depuis un formulaire (`lib/references.ts`) :
 * choisir l'élément du vault et le champ repris, plutôt que de taper son id.
 * Sous le champ, `ReferenceHint` dit d'où vient la valeur — sans montrer un
 * mot de passe, ni rien d'un élément protégé. */
import { useMemo, useState } from "react";
import type { VaultIndex } from "../../lib/entities";
import { toEntities } from "../../lib/entities";
import { isSecret } from "../../lib/items";
import { fieldOf, hasReferences, parseReferences, referenceTo, resolveText } from "../../lib/references";
import { payloadEntity } from "../../lib/session";
import type { Payload } from "../../lib/types";
import { ItemTile } from "../ItemTree";
import { IconLink } from "../secret-icons";
import { Modal } from "../ui";
import { t, translated } from "../../lib/i18n";

export type RefLetter = "T" | "U" | "P" | "A" | "N";

const LETTERS: RefLetter[] = ["P", "U", "A", "T", "N"];
const LABELS: Record<RefLetter, string> = translated({ P: "Mot de passe", U: "Utilisateur", A: "Adresse", T: "Nom", N: "Notes" });

/** Ce qu'on ne montre pas sous le champ : on ne le voit pas plus dans la
 * fiche sans le demander. */
const HIDDEN: Set<string> = new Set(["P", "N"]);

/** Les éléments ouverts du vault, sauf celui qu'on modifie. */
function pool(index: VaultIndex, selfId: string | undefined): Payload[] {
  return [...index.byId.values()].filter((it) => it.id !== selfId && isSecret(it.payload)).map((it) => it.payload);
}

/** Le bouton collé au champ : ouvre le choix, et remplace la valeur du champ
 * par la référence choisie. */
export function ReferenceButton({ index, selfId, wanted, onPick }: {
  index: VaultIndex;
  selfId?: string;
  /** Le champ proposé d'abord : celui qu'on remplit. */
  wanted: RefLetter;
  onPick: (token: string) => void;
}) {
  const [open, setOpen] = useState(false);
  // Rien à référencer : pas de bouton.
  if (!pool(index, selfId).length) return null;
  return (
    <>
      <button type="button" onClick={() => setOpen(true)} className="btn btn-icon btn-secondary" title={t("Reprendre la valeur d'un autre élément")} aria-label={t("Reprendre la valeur d'un autre élément")}>
        <IconLink size={14} />
      </button>
      {open && <ReferenceDialog index={index} selfId={selfId} initial={wanted} onPick={(tok) => { setOpen(false); onPick(tok); }} onClose={() => setOpen(false)} />}
    </>
  );
}

function ReferenceDialog({ index, selfId, initial, onPick, onClose }: { index: VaultIndex; selfId?: string; initial: RefLetter; onPick: (token: string) => void; onClose: () => void }) {
  const [wanted, setWanted] = useState<RefLetter>(initial);
  const [query, setQuery] = useState("");
  const entities = useMemo(() => {
    const ids = new Set(pool(index, selfId).map((p) => payloadEntity(p).id));
    return toEntities([...index.byId.values()]).filter((e) => ids.has(e.id)).sort((a, b) => a.name.localeCompare(b.name));
  }, [index, selfId]);
  const q = query.trim().toLowerCase();
  const shown = entities.filter((e) => {
    const p = index.byId.get(e.id)?.payload;
    // Un élément qui n'a pas ce champ (une carte n'a pas de mot de passe).
    if (!p || !fieldOf(p, wanted)) return false;
    return !q || [e.name, e.path, e.subtitle ?? "", e.search ?? ""].some((s) => s.toLowerCase().includes(q));
  });
  return (
    <Modal title={t("Reprendre la valeur d'un autre élément")} onClose={onClose}>
      <div className="flex flex-col gap-3">
        <div role="radiogroup" aria-label={t("Champ repris")} className="flex flex-wrap gap-1.5">
          {LETTERS.map((l) => (
            <button key={l} type="button" role="radio" aria-checked={wanted === l} onClick={() => setWanted(l)} className={`btn btn-sm ${wanted === l ? "btn-toggled" : "btn-secondary"}`}>{LABELS[l]}</button>
          ))}
        </div>
        <input value={query} onChange={(e) => setQuery(e.target.value)} autoFocus placeholder={t("Rechercher un élément")} aria-label={t("Rechercher un élément")} className="input" />
        <div className="flex max-h-[50vh] flex-col overflow-y-auto">
          {shown.length === 0 && <p className="help-text px-1 py-2">{t("Aucun élément de ce vault n'a ce champ.")}</p>}
          {shown.map((e) => (
            <button key={e.id} type="button" onClick={() => onPick(referenceTo(e.id, wanted))} className="menu-item gap-2.5 py-1.5">
              <ItemTile entity={e} customIcons={index.icons} size={28} />
              <span className="flex min-w-0 flex-1 flex-col text-left">
                <span className="truncate">{e.name}</span>
                {(e.path || e.subtitle) && <span className="truncate text-[11.5px] text-[var(--c-text-muted)]">{[e.path, e.subtitle].filter(Boolean).join(" · ")}</span>}
              </span>
            </button>
          ))}
        </div>
        <p className="help-text">{t("L'élément garde la référence : la valeur est reprise à chaque usage.")}</p>
      </div>
    </Modal>
  );
}

/** Sous un champ qui contient une référence : d'où vient chaque valeur
 * (« Mot de passe de « GitHub » »), la valeur elle-même quand elle n'est
 * pas secrète, ou ce qui ne se résout pas. `self` : l'élément tel qu'il est
 * dans le formulaire, pour qu'il puisse se référencer lui-même. */
export function ReferenceHint({ value, index, self }: { value: string; index: VaultIndex; self: Payload }) {
  if (!hasReferences(value)) return null;
  const selfId = payloadEntity(self).id;
  const items = [self, ...pool(index, selfId)];
  const refs = parseReferences(value);
  if (!refs.length) return null;
  return (
    <div className="mt-1 flex flex-col gap-0.5">
      {refs.map((ref, i) => {
        const r = resolveText(ref.token, items);
        const target = r.targets[0];
        const failed = r.unresolved[0];
        const label = LABELS[ref.wanted as RefLetter] ?? ref.wanted;
        if (failed || !target) {
          const text = failed?.reason === "cycle" ? t("Référence circulaire : {0}", ref.token) : failed?.reason === "depth" ? t("Références trop imbriquées : {0}", ref.token) : t("Référence sans cible dans ce vault : {0}", ref.token);
          return <p key={i} className="help-text truncate text-[var(--c-danger)]" title={ref.token}>{text}</p>;
        }
        const name = String(payloadEntity(target).name ?? "") || t("(sans nom)");
        const show = !HIDDEN.has(ref.wanted) && payloadEntity(target).reprompt !== true && r.value;
        return (
          <p key={i} className="help-text flex min-w-0 items-center gap-1">
            <IconLink size={11} className="shrink-0" />
            <span className="truncate">{t("{0} de « {1} »", label, name)}{show && <span className="font-mono text-[var(--c-text-secondary)]"> · {r.value}</span>}</span>
          </p>
        );
      })}
    </div>
  );
}
