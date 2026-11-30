/** Écrire dans le coffre depuis l'extension — popup ou service worker :
 * enregistrer ou supprimer un identifiant, et tenir le cache d'items à
 * jour pour que la liste, le badge et les boutons dans les pages suivent
 * sans re-télécharger. */
import { applyBackend } from "./backend";
import { syncLinked } from "../../src/lib/accounts";
import { deleteItem as deleteVaultItem, IntegrityError, loadItems, payloadEntity, putPayload, rememberItemKey, RevisionConflict, type DecodedItem, type SessionState, type VaultView } from "../../src/lib/session";
import type { Account, Login, Payload } from "../../src/lib/types";
import { loadItemsCache, loadSession, loadSettings, saveItemsCache } from "./store";
import { t } from "../../src/lib/i18n";

export async function session(): Promise<SessionState> {
  const s = await loadSession();
  if (!s) throw new Error(t("Coffre verrouillé."));
  applyBackend(s.state, await loadSettings());
  return s.state;
}

/** L'identifiant `id` et le vault où il est, d'après le cache. */
export async function findLogin(id: string): Promise<{ vaultId: string; login: Login; revision: number } | null> {
  const cache = await loadItemsCache();
  for (const [vaultId, v] of Object.entries(cache)) {
    const it = v.items.find((i) => i.id === id);
    if (it?.ok && it.payload.kind === "login") return { vaultId, login: it.payload.login, revision: it.revision };
  }
  return null;
}

/** Le compte enregistré `id` du vault, d'après le cache. */
export async function findAccount(vaultId: string, id: string): Promise<{ account: Account; revision: number } | null> {
  const it = (await loadItemsCache())[vaultId]?.items.find((i) => i.id === id);
  return it?.ok && it.payload.kind === "account" ? { account: it.payload.account, revision: it.revision } : null;
}

/** Un vault en écart avec son manifeste (vu par le popup, gardé dans le
 * cache) ne reçoit rien d'ici : le service worker n'a pas lu le manifeste
 * lui-même, `withManifest` ne le saurait pas. */
async function assertIntact(vault: VaultView) {
  if ((await loadItemsCache())[vault.id]?.problems?.length) throw new IntegrityError(vault.name);
}

/** Crée ou met à jour n'importe quel item ; `revision` = verrou optimiste
 * d'une modification. En cas de conflit, le vault est relu et l'erreur
 * remontée : l'appelant recommence sur la version fraîche. */
export async function savePayload(vaultId: string, payload: Payload, revision?: number): Promise<DecodedItem> {
  const state = await session();
  const vault = state.vaults.find((v) => v.id === vaultId);
  if (!vault) throw new Error(t("Vault inconnu."));
  const id = payloadEntity(payload).id;
  await assertIntact(vault);
  // Un élément à lecture restreinte se re-scelle sous sa clé, gardée dans
  // le cache (le service worker ne l'a pas décodé lui-même).
  const cached = (await loadItemsCache())[vaultId]?.items.find((i) => i.id === id);
  if (cached) rememberItemKey(vaultId, id, cached.ok ? cached.itemKey : null, !!cached.restricted);
  try {
    const item = await putPayload(vault, payload, revision);
    const decoded: DecodedItem = { id, revision: item.revision, updatedAt: item.updated_at, createdAt: item.created_at, ok: true, payload };
    const cache = await loadItemsCache();
    const entry = cache[vaultId] ?? { revision: 0, items: [] };
    entry.items = [...entry.items.filter((i) => i.id !== id), decoded];
    cache[vaultId] = entry;
    await saveItemsCache(cache);
    // Un compte enregistré : ce qui le reprend suit (`lib/accounts.ts`).
    if (payload.kind === "account") {
      const r = await syncLinked(vault, payload.account, entry.items);
      if (r.done) await refreshVault(vaultId);
    }
    return decoded;
  } catch (e) {
    if (e instanceof RevisionConflict) await refreshVault(vaultId);
    throw e;
  }
}

export function saveLogin(vaultId: string, login: Login, revision?: number): Promise<DecodedItem> {
  return savePayload(vaultId, { kind: "login", login }, revision);
}

export async function deleteItem(vaultId: string, id: string): Promise<void> {
  const state = await session();
  const vault = state.vaults.find((v) => v.id === vaultId);
  if (!vault) throw new Error(t("Vault inconnu."));
  await assertIntact(vault);
  await deleteVaultItem(vault, id);
  const cache = await loadItemsCache();
  if (cache[vaultId]) {
    cache[vaultId].items = cache[vaultId].items.filter((i) => i.id !== id);
    await saveItemsCache(cache);
  }
}

export const deleteLogin = deleteItem;

export async function refreshVault(vaultId: string): Promise<void> {
  const state = await session();
  const vault = state.vaults.find((v) => v.id === vaultId);
  if (!vault) return;
  const page = await loadItems(vault);
  const cache = await loadItemsCache();
  cache[vaultId] = { revision: page.revision, items: page.items, problems: page.problems };
  await saveItemsCache(cache);
}
