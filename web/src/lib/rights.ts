/** Les droits d'écriture par élément (`docs/DROITS.md`), côté client : la
 * même règle que le serveur (`db::require_item_write`), pour ne montrer
 * « Modifier » qu'à qui le serveur laissera faire. Admins et propriétaire
 * peuvent tout ; sinon la règle qui nomme le membre, sinon celles de ses
 * groupes (un accord l'emporte), sinon le rôle. Pur, testé (`rights.test.ts`). */
import { api } from "./api";
import { loadGroups, type VaultGroupView, type VaultView } from "./session";
import { canWrite, type ItemReader, type ItemRule, type Role } from "./types";

export interface VaultRights {
  /** Les règles d'écriture, par id d'élément. */
  rules: Map<string, ItemRule[]>;
  /** Les lecteurs listés des éléments à lecture restreinte. */
  readers: Map<string, ItemReader[]>;
  groups: VaultGroupView[];
}

export const NO_RIGHTS: VaultRights = { rules: new Map(), readers: new Map(), groups: [] };

export function canWriteItem(role: Role, userId: string, rights: VaultRights, itemId: string): boolean {
  if (role === "admin" || role === "owner") return true;
  const rules = rights.rules.get(itemId) ?? [];
  const own = rules.find((r) => r.user_id === userId);
  if (own) return own.can_write;
  const mine = new Set(rights.groups.filter((g) => g.members.includes(userId)).map((g) => g.id));
  const fromGroups = rules.filter((r) => r.group_id && mine.has(r.group_id));
  if (fromGroups.length) return fromGroups.some((r) => r.can_write);
  return canWrite(role);
}

/** Les groupes et les règles d'un vault partagé (`NO_RIGHTS` ailleurs). */
export async function loadRights(vault: VaultView): Promise<VaultRights> {
  const [groups, rows, readers] = await Promise.all([loadGroups(vault), api.vaultRules(vault.id), api.vaultReaders(vault.id)]);
  return { groups, rules: new Map(rows.map((r) => [r.item_id, r.rules])), readers: new Map(readers.map((r) => [r.item_id, r.readers])) };
}

export async function saveItemRules(vault: VaultView, itemId: string, rules: ItemRule[]): Promise<void> {
  await api.putItemRules(vault.id, itemId, rules);
}
