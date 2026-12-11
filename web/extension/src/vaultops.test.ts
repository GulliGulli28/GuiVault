/** Les écritures de l'extension sur un élément à lecture restreinte
 * (`docs/DROITS.md`) : toujours sous sa clé propre, jamais celle du vault,
 * que tous ses membres ont. Le contexte qui écrit (service worker) n'a pas
 * déchiffré l'élément lui-même : il ne connaît sa clé que par le cache. */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, setTransport } from "../../src/lib/api";
import { fromBase64, randomBytes, toBase64, utf8 } from "../../src/lib/bytes";
import * as c from "../../src/lib/crypto";
import { decodeItem, wipe, type SessionState, type VaultView } from "../../src/lib/session";
import type { Account, Item, Login, Payload } from "../../src/lib/types";
import { loadItemsCache, saveItemsCache } from "./store";

const me: c.UnlockedAccount = { userKey: randomBytes(32), keypair: c.generateKeyPair() };
const vaultKey = randomBytes(32);
const V = "11111111-1111-4111-8111-111111111111";
const LOGIN = "22222222-2222-4222-8222-222222222222";
const ACCOUNT = "33333333-3333-4333-8333-333333333333";
const itemKey = randomBytes(32);

/** Ce que le service worker relit à chaque réveil. */
const state = () => ({ vaults: [{ id: V, name: "Équipe", key: Uint8Array.from(vaultKey), account: me, role: "writer", kind: "shared", revision: 1 } as unknown as VaultView], emergencyVaults: [], account: { userKey: new Uint8Array(32), keypair: { privateKey: new Uint8Array(32), publicKey: new Uint8Array(32) } } }) as unknown as SessionState;
vi.mock("./backend", () => ({ applyBackend: () => {} }));
vi.mock("./store", async (original) => ({
  ...(await original<typeof import("./store")>()),
  loadSession: async () => ({ state: state(), tokens: {} }),
}));
const { refreshVault, savePayload } = await import("./vaultops");

function area() {
  let data: Record<string, unknown> = {};
  return {
    get: async (key: string) => (key in data ? { [key]: structuredClone(data[key]) } : {}),
    set: async (o: Record<string, unknown>) => { data = { ...data, ...structuredClone(o) }; },
    remove: async (key: string) => { delete data[key]; },
    clear: async () => { data = {}; },
  };
}

const login = (over: Partial<Login> = {}): Payload => ({ kind: "login", login: { id: LOGIN, name: "LDAP", username: "svc", password: "p1", urls: [], tags: [], groupId: null, accountId: ACCOUNT, ...over } as unknown as Login });
const account = (over: Partial<Account> = {}): Payload => ({ kind: "account", account: { id: ACCOUNT, name: "svc", username: "svc", password: "p1", tags: [], groupId: null, ...over } as unknown as Account });

/** Le serveur : comme le vrai, ni sa réponse à une écriture ni un refus ne
 * disent qu'un élément est restreint si `flags` est faux (versions
 * d'avant). */
let items: Map<string, Item>;
let rev: number;
function store(id: string, kind: string, key: Uint8Array, payload: Payload, restricted: boolean) {
  items.set(id, {
    id, vault_id: V, item_type: kind, revision: ++rev, deleted: false, created_at: "", updated_at: "",
    ciphertext: toBase64(c.sealItem(key, V, id, kind, utf8.encode(JSON.stringify(payload)))),
    ...(restricted ? { restricted: true, item_key: toBase64(c.wrapItemKey(me.keypair, me.keypair.publicKey, V, id, key)) } : {}),
  } as Item);
}
const opensWith = (key: Uint8Array, id: string) => {
  const it = items.get(id)!;
  try {
    return JSON.parse(new TextDecoder().decode(c.openItem(key, V, id, it.item_type, fromBase64(it.ciphertext)))) as Payload;
  } catch {
    return null;
  }
};

beforeEach(async () => {
  (globalThis as unknown as { chrome: unknown }).chrome = { storage: { session: area(), local: area() } };
  items = new Map();
  rev = 0;
  setTransport({
    ...api,
    items: async () => ({ items: [...items.values()], revision: rev, manifest: null }),
    manifest: async () => null,
    putManifest: async () => { throw new Error("pas ici"); },
    putItem: async (_v: string, id: string, req: { item_type: string; ciphertext: string; base_revision?: number }) => {
      const cur = items.get(id);
      if (cur && cur.revision !== req.base_revision) throw new Error("conflit");
      const next = { ...cur!, revision: ++rev, ciphertext: req.ciphertext };
      items.set(id, next);
      const { restricted: _r, item_key: _k, ...said } = next;
      return said as Item;
    },
  } as unknown as Parameters<typeof setTransport>[0]);
  store(LOGIN, "login", itemKey, login(), true);
  store(ACCOUNT, "account", vaultKey, account(), false);
  // Le popup a lu le vault et rangé le cache…
  await refreshVault(V);
  // … puis le service worker se réveille, sans rien en mémoire.
  wipe(state());
});

const cached = async (id: string) => (await loadItemsCache())[V].items.find((i) => i.id === id)!;

describe("élément à lecture restreinte, écrit par l'extension", () => {
  it("modifié deux fois de suite", async () => {
    for (const password of ["p2", "p3"]) {
      await savePayload(V, login({ password }), (await cached(LOGIN)).revision);
      expect(opensWith(vaultKey, LOGIN), `${password} lisible par tout le vault`).toBeNull();
      expect(opensWith(itemKey, LOGIN)).toMatchObject({ login: { password } });
      expect(await cached(LOGIN)).toMatchObject({ ok: true, restricted: true });
      wipe(state());
    }
  });

  it("qui reprend un compte qu'on modifie", async () => {
    await savePayload(V, account({ password: "p2" }), (await cached(ACCOUNT)).revision);
    expect(opensWith(vaultKey, LOGIN), "lisible par tout le vault").toBeNull();
    expect(opensWith(itemKey, LOGIN)).toMatchObject({ login: { password: "p2" } });
  });

  it("un cache en retard ne reprend pas la main sur ce qui vient d'être lu", async () => {
    const old = await loadItemsCache();
    // Rendu à tout le vault entre-temps, et relu ici.
    store(LOGIN, "login", vaultKey, login({ password: "public" }), false);
    const d = decodeItem(state().vaults[0], items.get(LOGIN)!);
    await saveItemsCache(old);
    await savePayload(V, login({ password: "p4" }), d.revision);
    expect(opensWith(vaultKey, LOGIN)).toMatchObject({ login: { password: "p4" } });
  });
});
