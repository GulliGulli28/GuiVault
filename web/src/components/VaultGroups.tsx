/** Les groupes d'un vault partagé (`docs/DROITS.md`), dans ses réglages :
 * des membres réunis sous un nom, que les droits d'un élément citeront.
 * Tout membre les voit ; les admins les créent, les modifient, les
 * suppriment. Le nom est chiffré sous la clé du vault. */
import { useCallback, useEffect, useState } from "react";
import type { PageContext } from "../App";
import { errorMessage } from "../lib/api";
import { uuid } from "../lib/bytes";
import { plural, t } from "../lib/i18n";
import { deleteGroup, loadGroups, saveGroup, type VaultGroupView, type VaultView } from "../lib/session";
import type { VaultMember } from "../lib/types";
import { ConfirmDialog } from "./ConfirmDialog";
import { Eyebrow } from "./ui";
import { IconEdit, IconPlus, IconTrash } from "./ui-icons";

type Editing = { id: string; name: string; members: Set<string>; isNew: boolean };

export function VaultGroups({ ctx, vault, members, manage }: { ctx: PageContext; vault: VaultView; members: VaultMember[]; manage: boolean }) {
  const [groups, setGroups] = useState<VaultGroupView[] | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [removing, setRemoving] = useState<VaultGroupView | null>(null);
  const [busy, setBusy] = useState(false);
  const closeRemove = useCallback(() => setRemoving(null), []);

  const reload = useCallback(() => {
    loadGroups(vault).then(setGroups).catch((e) => ctx.error(errorMessage(e)));
  }, [vault, ctx]);
  // Les membres changent (retrait) : leurs groupes aussi.
  useEffect(() => { reload(); }, [reload, members]);

  const emailOf = (id: string) => members.find((m) => m.user_id === id)?.email ?? t("ancien membre");

  const save = async () => {
    if (!editing) return;
    const name = editing.name.trim();
    if (!name) return ctx.error(t("Le nom est obligatoire."));
    if (groups?.some((g) => g.id !== editing.id && g.name?.toLowerCase() === name.toLowerCase())) return ctx.error(t("Un groupe « {0} » existe déjà.", name));
    setBusy(true);
    try {
      await saveGroup(vault, { id: editing.id, name, members: [...editing.members] });
      ctx.notify(editing.isNew ? t("Groupe « {0} » créé.", name) : t("Groupe « {0} » enregistré.", name));
      setEditing(null);
      reload();
    } catch (e) {
      ctx.error(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    const g = removing;
    setRemoving(null);
    if (!g) return;
    try {
      await deleteGroup(vault, g.id);
      ctx.notify(t("Groupe supprimé."));
      reload();
    } catch (e) {
      ctx.error(errorMessage(e));
    }
  };

  if (!groups || (!groups.length && !manage)) return null;
  const toggle = (id: string) => setEditing((e) => {
    if (!e) return e;
    const next = new Set(e.members);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    return { ...e, members: next };
  });

  const editor = editing && (
    <form className="card space-y-3 p-3" onSubmit={(e) => { e.preventDefault(); void save(); }}>
      <label className="flex flex-col gap-1">
        <span className="field-label">{t("Nom du groupe")}</span>
        <input value={editing.name} autoFocus onChange={(e) => setEditing({ ...editing, name: e.target.value })} onKeyDown={(e) => { if (e.key === "Escape") setEditing(null); }} placeholder={t("Admins système, Support…")} className="input" />
      </label>
      <fieldset className="space-y-1">
        <legend className="field-label">{t("Membres")}</legend>
        {members.map((m) => (
          <label key={m.user_id} className="flex min-w-0 items-center gap-2 text-[12.5px]">
            <input type="checkbox" checked={editing.members.has(m.user_id)} onChange={() => toggle(m.user_id)} />
            <span className="min-w-0 truncate">{m.email}</span>
          </label>
        ))}
      </fieldset>
      <div className="flex justify-end gap-2">
        <button type="button" onClick={() => setEditing(null)} className="btn btn-ghost btn-sm">{t("Annuler")}</button>
        <button type="submit" disabled={busy} className="btn btn-primary btn-sm">{t("Enregistrer")}</button>
      </div>
    </form>
  );

  return (
    <section className="flex flex-col gap-2.5">
      <Eyebrow>{t("Groupes")}</Eyebrow>
      {groups.map((g) => editing?.id === g.id ? <div key={g.id}>{editor}</div> : (
        <div key={g.id} className="card min-w-0 space-y-1.5 p-2.5">
          <div className="flex min-w-0 items-center gap-2">
            <span className={`min-w-0 flex-1 truncate text-[13px] ${g.name ? "font-medium text-[var(--c-text)]" : "italic text-[var(--c-text-muted)]"}`}>{g.name ?? t("Groupe à renommer")}</span>
            <span className="shrink-0 text-[12px] text-[var(--c-text-muted)]">{plural(g.members.length, "{0} membre", "{0} membres")}</span>
            {manage && (
              <>
                <button onClick={() => setEditing({ id: g.id, name: g.name ?? "", members: new Set(g.members), isNew: false })} className="btn btn-ghost btn-sm btn-icon shrink-0" title={t("Modifier le groupe")} aria-label={t("Modifier le groupe {0}", g.name ?? "")}><IconEdit size={12} /></button>
                <button onClick={() => setRemoving(g)} className="btn btn-ghost btn-sm btn-icon shrink-0 hover:text-[var(--c-danger)]" title={t("Supprimer le groupe")} aria-label={t("Supprimer le groupe {0}", g.name ?? "")}><IconTrash size={11} /></button>
              </>
            )}
          </div>
          {g.members.length > 0 && (
            <div className="flex flex-wrap gap-1">
              {g.members.map((id) => <span key={id} className="tag max-w-full truncate">{emailOf(id)}</span>)}
            </div>
          )}
        </div>
      ))}
      {editing?.isNew && editor}
      {manage && !editing && (
        <div>
          <button onClick={() => setEditing({ id: uuid(), name: "", members: new Set(), isNew: true })} className="btn btn-secondary btn-sm"><IconPlus size={12} /> {t("Nouveau groupe")}</button>
        </div>
      )}
      <p className="help-text">{t("Un groupe réunit des membres pour leur donner, ensemble, des droits sur certains éléments. Son nom est chiffré sous la clé du vault.")}</p>
      {removing && (
        <ConfirmDialog
          title={t("Supprimer le groupe « {0} » ?", removing.name ?? t("sans nom"))}
          message={t("Ses membres restent dans le vault ; ce groupe ne leur donne plus aucun droit.")}
          confirmLabel={t("Supprimer")}
          danger
          onConfirm={() => void remove()}
          onCancel={closeRemove}
        />
      )}
    </section>
  );
}
