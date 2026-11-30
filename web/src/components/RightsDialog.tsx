/** « Droits… » d'un élément (admins, `docs/DROITS.md`) : qui, parmi les
 * membres et les groupes du vault, peut le modifier en plus ou en moins de
 * son rôle. Sans règle, le rôle s'applique ; admins et propriétaire peuvent
 * toujours tout. Le serveur fait respecter ces règles (`item_forbidden`). */
import { useEffect, useMemo, useState } from "react";
import { api, errorMessage } from "../lib/api";
import { t } from "../lib/i18n";
import { saveItemRules, type VaultRights } from "../lib/rights";
import type { VaultView } from "../lib/session";
import { ROLE_LABELS, type ItemRule, type VaultMember } from "../lib/types";
import { Modal } from "./ui";
import { IconClose } from "./ui-icons";
import { IconUsers } from "./secret-icons";

type Row = { subject: string; canWrite: boolean };

const subjectOf = (r: ItemRule) => (r.group_id ? `g:${r.group_id}` : `u:${r.user_id}`);
const ruleOf = (r: Row): ItemRule => (r.subject.startsWith("g:") ? { group_id: r.subject.slice(2), can_write: r.canWrite } : { user_id: r.subject.slice(2), can_write: r.canWrite });

export function RightsDialog({ vault, itemId, itemName, rights, onClose, onSaved, onError }: {
  vault: VaultView;
  itemId: string;
  itemName: string;
  rights: VaultRights;
  onClose: () => void;
  onSaved: (message: string) => void;
  onError: (message: string) => void;
}) {
  const [members, setMembers] = useState<VaultMember[]>([]);
  const [rows, setRows] = useState<Row[]>(() => (rights.rules.get(itemId) ?? []).map((r) => ({ subject: subjectOf(r), canWrite: r.can_write })));
  const [adding, setAdding] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => { api.members(vault.id).then(setMembers).catch((e) => onError(errorMessage(e))); }, [vault.id, onError]);

  // Les sujets possibles : les groupes, et les membres qui ne sont ni admin
  // ni propriétaire (une règle ne les concerne pas).
  const subjects = useMemo(() => [
    ...rights.groups.map((g) => ({ key: `g:${g.id}`, label: g.name ?? t("Groupe à renommer"), group: true, hint: "" })),
    ...members.filter((m) => m.role === "reader" || m.role === "writer").map((m) => ({ key: `u:${m.user_id}`, label: m.email, group: false, hint: ROLE_LABELS[m.role] })),
  ], [rights.groups, members]);
  const labelOf = (key: string) => subjects.find((s) => s.key === key) ?? { key, label: key.startsWith("g:") ? t("groupe supprimé") : t("ancien membre"), group: key.startsWith("g:"), hint: "" };
  const free = subjects.filter((s) => !rows.some((r) => r.subject === s.key));

  const save = async () => {
    setBusy(true);
    try {
      await saveItemRules(vault, itemId, rows.map(ruleOf));
      onSaved(rows.length ? t("Droits de « {0} » enregistrés.", itemName) : t("« {0} » suit de nouveau les rôles.", itemName));
    } catch (e) {
      onError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={t("Droits de « {0} »", itemName)} onClose={onClose}>
      <div className="flex flex-col gap-4">
        <p className="text-[12.5px] text-[var(--c-text-muted)]">{t("Sans règle, le rôle de chacun s'applique. Une règle qui nomme un membre l'emporte sur celles de ses groupes ; entre groupes, l'accord l'emporte. Admins et propriétaire peuvent toujours tout modifier.")}</p>
        {rows.length > 0 ? (
          <ul className="flex flex-col gap-1.5">
            {rows.map((r, i) => {
              const s = labelOf(r.subject);
              return (
                <li key={r.subject} className="flex min-w-0 items-center gap-2 rounded-md border border-[var(--c-border)] px-2.5 py-1.5">
                  {s.group ? <IconUsers size={14} className="shrink-0 text-[var(--c-text-muted)]" /> : <span className="w-[14px] shrink-0" />}
                  <span className="min-w-0 flex-1 truncate text-[13px]">{s.label}{s.hint && <span className="ml-1.5 text-[11.5px] text-[var(--c-text-muted)]">{s.hint}</span>}</span>
                  <select value={r.canWrite ? "yes" : "no"} onChange={(e) => setRows(rows.map((x, j) => (j === i ? { ...x, canWrite: e.target.value === "yes" } : x)))} aria-label={t("Droit de {0}", s.label)} className="input w-auto">
                    <option value="yes">{t("peut modifier")}</option>
                    <option value="no">{t("ne peut pas modifier")}</option>
                  </select>
                  <button type="button" onClick={() => setRows(rows.filter((_, j) => j !== i))} className="btn btn-ghost btn-sm btn-icon shrink-0" aria-label={t("Retirer la règle de {0}", s.label)}><IconClose size={11} /></button>
                </li>
              );
            })}
          </ul>
        ) : <p className="text-[13px] text-[var(--c-text-secondary)]">{t("Aucune règle : les rôles s'appliquent.")}</p>}
        {free.length > 0 && (
          <div className="flex flex-wrap items-center gap-2">
            <select value={adding} onChange={(e) => setAdding(e.target.value)} aria-label={t("Membre ou groupe")} className="input min-w-0 flex-1">
              <option value="">{t("Ajouter une règle pour…")}</option>
              {free.some((s) => s.group) && <optgroup label={t("Groupes")}>{free.filter((s) => s.group).map((s) => <option key={s.key} value={s.key}>{s.label}</option>)}</optgroup>}
              {free.some((s) => !s.group) && <optgroup label={t("Membres")}>{free.filter((s) => !s.group).map((s) => <option key={s.key} value={s.key}>{`${s.label} (${s.hint})`}</option>)}</optgroup>}
            </select>
            <button type="button" disabled={!adding} onClick={() => { setRows([...rows, { subject: adding, canWrite: !adding.startsWith("u:") || members.find((m) => `u:${m.user_id}` === adding)?.role === "reader" }]); setAdding(""); }} className="btn btn-secondary btn-sm">{t("Ajouter")}</button>
          </div>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={onClose} className="btn btn-ghost">{t("Annuler")}</button>
          <button type="button" onClick={() => void save()} disabled={busy} className="btn btn-primary">{t("Enregistrer")}</button>
        </div>
      </div>
    </Modal>
  );
}
