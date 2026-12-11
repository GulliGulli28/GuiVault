/** Lecture restreinte côté client (`docs/DROITS.md`) : ouvrir avec sa clé,
 * rester fermé sans, ne jamais re-sceller sous la clé du vault. */
import { describe, expect, it } from "vitest";
import { randomBytes, toBase64, utf8 } from "./bytes";
import * as c from "./crypto";
import { setTransport } from "./api";
import { memoryEnd } from "./memoryEnd.testing";
import { decodeItem, decodeVersion, deleteItem, effectiveReaders, rememberItemKeys, sealingKey, type VaultView } from "./session";
import type { Item, VaultMember } from "./types";

describe("lecture restreinte", () => {
  const me: c.UnlockedAccount = { userKey: new Uint8Array(32), keypair: c.generateKeyPair() };
  const vault = { id: "11111111-1111-4111-8111-111111111111", key: randomBytes(32), account: me } as unknown as VaultView;
  const itemId = "22222222-2222-4222-8222-222222222222";
  const itemKey = randomBytes(32);
  const payload = { kind: "note", note: { id: itemId, name: "LDAP", groupId: null, tags: [], content: "secret" } };
  const item = (key?: Uint8Array): Item => ({
    id: itemId, vault_id: vault.id, item_type: "note", revision: 3, deleted: false, created_at: "", updated_at: "",
    ciphertext: toBase64(c.sealItem(itemKey, vault.id, itemId, "note", utf8.encode(JSON.stringify(payload)))),
    restricted: true,
    item_key: key ? toBase64(c.wrapItemKey(me.keypair, me.keypair.publicKey, vault.id, itemId, key)) : undefined,
  });

  it("s'ouvre avec sa clé, et les écritures la reprennent", () => {
    const d = decodeItem(vault, item(itemKey));
    expect(d.ok && d.restricted && d.payload.kind === "note" && d.payload.note.content).toBe("secret");
    expect(sealingKey(vault, itemId)).toEqual(itemKey);
  });

  it("sans clé : verrouillé, et toute écriture refusée plutôt que lisible de tous", () => {
    const d = decodeItem(vault, item());
    expect(d.ok).toBe(false);
    expect(!d.ok && d.restricted).toBe(true);
    expect(() => sealingKey(vault, itemId)).toThrow();
    rememberItemKeys(vault.id, [{ id: itemId, revision: 4, updatedAt: "", ok: true, payload: payload as never }]);
    expect(sealingKey(vault, itemId)).toBe(vault.key);
  });

  it("de la corbeille : s'ouvre avec la clé qu'elle donne, sans l'avoir lu vivant", () => {
    const id = "33333333-3333-4333-8333-333333333333";
    const ciphertext = toBase64(c.sealItem(itemKey, vault.id, id, "note", utf8.encode(JSON.stringify({ kind: "note", note: { ...payload.note, id } }))));
    const trashed = { item_id: id, item_type: "note", revision: 5, ciphertext, restricted: true };
    const d = decodeVersion(vault, { ...trashed, item_key: toBase64(c.wrapItemKey(me.keypair, me.keypair.publicKey, vault.id, id, itemKey)) }, "");
    expect(d.ok && d.payload.kind === "note" && d.payload.note.content).toBe("secret");
    const closed = decodeVersion(vault, trashed, "");
    expect(!closed.ok && closed.restricted).toBe(true);
  });

  it("déplacé ailleurs puis ramené : scellé sous la clé du vault", async () => {
    const end = memoryEnd();
    await end.end.createVault!({ id: vault.id, name_enc: "", wrapped_vault_key: "" });
    await end.end.putItem!(vault.id, itemId, { item_type: "note", ciphertext: item().ciphertext });
    setTransport({ ...end.end, manifest: async () => null } as never);
    try {
      decodeItem(vault, item(itemKey));
      expect(sealingKey(vault, itemId)).toEqual(itemKey);
      await deleteItem(vault, itemId, { moved: true });
      expect(sealingKey(vault, itemId)).toBe(vault.key);
    } finally {
      setTransport(null);
    }
  });

  it("lecteurs effectifs : admins, membres listés, membres des groupes", () => {
    const m = (user_id: string, role: VaultMember["role"]) => ({ user_id, role }) as VaultMember;
    const members = [m("owner", "owner"), m("adm", "admin"), m("bob", "reader"), m("carol", "writer"), m("dave", "writer")];
    const groups = [{ id: "g", name: "Annuaire", members: ["dave"] }];
    expect([...effectiveReaders([{ user_id: "bob" }, { group_id: "g" }], members, groups)].sort()).toEqual(["adm", "bob", "dave", "owner"]);
    expect(effectiveReaders([], members, groups).size).toBe(0);
  });
});
