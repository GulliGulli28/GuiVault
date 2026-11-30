import { describe, expect, it } from "vitest";
import { canWriteItem, NO_RIGHTS, type VaultRights } from "./rights";

describe("droits d'écriture par élément (même règle que le serveur)", () => {
  const rights: VaultRights = {
    readers: new Map(),
    groups: [{ id: "g1", name: "Rédaction", members: ["bob", "carol"] }, { id: "g2", name: "Lecture", members: ["bob"] }],
    rules: new Map([
      ["doc", [{ group_id: "g1", can_write: true }, { user_id: "carol", can_write: false }]],
      ["proc", [{ group_id: "g1", can_write: false }, { group_id: "g2", can_write: true }]],
    ]),
  };
  it("sans règle : le rôle", () => {
    expect(canWriteItem("reader", "bob", NO_RIGHTS, "x")).toBe(false);
    expect(canWriteItem("writer", "bob", NO_RIGHTS, "x")).toBe(true);
  });
  it("le groupe accorde ; la règle qui nomme l'emporte ; entre groupes, l'accord", () => {
    expect(canWriteItem("reader", "bob", rights, "doc")).toBe(true);
    expect(canWriteItem("writer", "carol", rights, "doc")).toBe(false);
    expect(canWriteItem("reader", "bob", rights, "proc")).toBe(true);
    expect(canWriteItem("writer", "carol", rights, "proc")).toBe(false);
    expect(canWriteItem("writer", "dave", rights, "proc")).toBe(true);
  });
  it("admins et propriétaire : toujours", () => {
    expect(canWriteItem("admin", "carol", rights, "doc")).toBe(true);
    expect(canWriteItem("owner", "carol", rights, "doc")).toBe(true);
  });
});
