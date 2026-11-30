import { describe, expect, it } from "vitest";
import { matchesQuery } from "./entities";
import { hasTag, tagCounts } from "./tags";
import type { GuiVaultEntity, Payload } from "./types";

const login = (id: string, tags: string[]): Payload =>
  ({ kind: "login", login: { id, name: id, groupId: null, tags, username: "", password: "", uris: [], totp: null, passkeys: [], passwordHistory: [] } }) as unknown as Payload;
const host = (id: string, tags: string[]): Payload => ({ kind: "host", host: { id, label: id, tags } }) as unknown as Payload;

describe("étiquettes", () => {
  it("comptées sans la casse, sous la graphie la plus fréquente, une fois par élément", () => {
    const got = tagCounts([login("a", ["Prod", "web"]), login("b", ["prod", "Prod"]), host("h", ["Prod", " "]), login("c", [])]);
    expect(got).toEqual([{ tag: "Prod", count: 3 }, { tag: "web", count: 1 }]);
    expect(hasTag(login("b", ["prod"]), "PROD")).toBe(true);
  });

  it("la recherche lit les étiquettes, et « #mot » cherche une étiquette", () => {
    const e = { id: "x", kind: "login", name: "GitHub", path: "", parentId: null, tags: ["Travail", "dev"] } as GuiVaultEntity;
    expect(matchesQuery(e, "travail")).toBe(true);
    expect(matchesQuery(e, "#trav")).toBe(true);
    expect(matchesQuery(e, "#hub")).toBe(false);
    expect(matchesQuery(e, "git #dev")).toBe(true);
  });
});
