import { describe, expect, it } from "vitest";
import { emptyLogin, emptyNote } from "./items";
import { hasReferences, MAX_DEPTH, parseReferences, referenceTo, resolveForUse, resolvePayload, resolveText, rewriteReferenceIds } from "./references";
import type { Login, Payload } from "./types";

function login(over: Partial<Login>): Payload {
  return { kind: "login", login: { ...emptyLogin(), ...over } };
}

const base = login({ id: "1b2c3d4e-0000-4000-8000-00000000000a", name: "LDAP", username: "jdupont", password: "s3cret", uris: [{ uri: "https://ldap.test", match: null }], notes: "le compte du domaine" });
const id = (p: Payload) => (p.kind === "login" ? p.login.id : "");

describe("références {REF:…}", () => {
  it("se reconnaissent, sans casse pour REF et les lettres", () => {
    expect(hasReferences("x{ref:p@i:abc}y")).toBe(true);
    expect(hasReferences("{REF")).toBe(false);
    expect(parseReferences("{ref:p@i:AbC} et {REF:U@T:LDAP}")).toEqual([
      { token: "{ref:p@i:AbC}", wanted: "P", searchIn: "I", text: "AbC" },
      { token: "{REF:U@T:LDAP}", wanted: "U", searchIn: "T", text: "LDAP" },
    ]);
  });

  it("prend un champ d'un autre élément par son id, avec ou sans tirets", () => {
    const items = [base];
    expect(resolveText(referenceTo(id(base)), items).value).toBe("s3cret");
    expect(resolveText(`{REF:U@I:${id(base).replace(/-/g, "").toUpperCase()}}`, items).value).toBe("jdupont");
    expect(resolveText(`pré-{REF:A@I:${id(base)}}-post`, items).value).toBe("pré-https://ldap.test-post");
    expect(resolveText(`{REF:N@I:${id(base)}}`, items).value).toBe("le compte du domaine");
    expect(resolveText(`{REF:T@I:${id(base)}}`, items).value).toBe("LDAP");
  });

  it("cherche aussi par champ : le premier par nom qui le contient, casse comprise", () => {
    const other = login({ name: "Autre LDAP", username: "x", password: "autre" });
    const items = [base, other];
    expect(resolveText("{REF:P@T:LDAP}", items).value).toBe("autre"); // « Autre LDAP » avant « LDAP »
    expect(resolveText("{REF:P@U:jdup}", items).value).toBe("s3cret");
    expect(resolveText("{REF:P@T:ldap}", items).unresolved[0].reason).toBe("missing");
    const withField = login({ name: "Z", password: "zz", fields: [{ name: "matricule", value: "M-42", type: "text" }] });
    expect(resolveText("{REF:P@O:M-42}", [...items, withField]).value).toBe("zz");
  });

  it("résout en chaîne, s'arrête sur un cycle ou trop loin", () => {
    const a = login({ name: "a", password: "fin" });
    const b = login({ name: "b", password: referenceTo(id(a)) });
    expect(resolveText(referenceTo(id(b)), [a, b]).value).toBe("fin");

    const x = login({ name: "x" });
    const y = login({ name: "y", password: referenceTo(id(x)) });
    (x as { login: Login }).login.password = referenceTo(id(y));
    const r = resolveText(referenceTo(id(x)), [x, y]);
    expect(r.unresolved.map((u) => u.reason)).toContain("cycle");

    const chain: Payload[] = [login({ name: "0", password: "bout" })];
    for (let i = 1; i <= MAX_DEPTH + 2; i++) chain.push(login({ name: String(i), password: referenceTo(id(chain[i - 1])) }));
    const deep = resolveText(referenceTo(id(chain[chain.length - 1])), chain);
    expect(deep.unresolved.map((u) => u.reason)).toContain("depth");
  });

  it("laisse visible ce qui ne se résout pas, et le dit", () => {
    const r = resolveText("{REF:P@I:00000000000000000000000000000000}", [base]);
    expect(r.value).toBe("{REF:P@I:00000000000000000000000000000000}");
    expect(r.unresolved).toHaveLength(1);
    expect(r.unresolved[0].reason).toBe("missing");
    // Un champ que l'élément n'a pas : une note n'a pas de mot de passe.
    const note: Payload = { kind: "note", note: { ...emptyNote(), name: "n", content: "c" } };
    expect(resolveText(`{REF:P@I:${note.note.id}}`, [note]).unresolved[0].reason).toBe("missing");
    expect(resolveText(`{REF:N@I:${note.note.id}}`, [note]).value).toBe("c");
  });

  it("ne lit pas un élément protégé tant qu'il n'est pas déverrouillé", () => {
    const locked = login({ name: "coffre", password: "caché", reprompt: true });
    const r = resolveText(referenceTo(id(locked)), [locked], (p) => !(p.kind === "login" && p.login.reprompt));
    expect(r.value).toBe(referenceTo(id(locked)));
    expect(r.unresolved[0].reason).toBe("locked");
    expect(r.targets.map(id)).toEqual([id(locked)]);
  });

  it("n'atteint que les éléments donnés : un autre vault n'en fait pas partie", () => {
    expect(resolveText(referenceTo(id(base)), []).unresolved[0].reason).toBe("missing");
  });
});

describe("resolvePayload", () => {
  it("rend une copie résolue, l'élément d'origine intact", () => {
    const user = login({ name: "web", username: `{REF:U@I:${id(base)}}`, password: referenceTo(id(base)), fields: [{ name: "pin", value: `{REF:N@I:${id(base)}}`, type: "hidden" }] });
    const r = resolvePayload(user, [base, user]);
    expect(r.payload.kind === "login" && r.payload.login.username).toBe("jdupont");
    expect(r.payload.kind === "login" && r.payload.login.password).toBe("s3cret");
    expect(r.payload.kind === "login" && r.payload.login.fields?.[0].value).toBe("le compte du domaine");
    expect(user.kind === "login" && user.login.password).toBe(referenceTo(id(base)));
    expect(r.targets.map(id)).toEqual([id(base)]);
    expect(r.unresolved).toEqual([]);
  });

  it("sans référence, rend l'élément tel quel", () => {
    const r = resolvePayload(base, [base]);
    expect(r.payload).toBe(base);
  });

  it("lit ses propres champs dans la version donnée, pas celle de la liste", () => {
    const listed = login({ name: "moi", username: "ancien" });
    const draft = login({ id: id(listed), name: "moi", username: "nouveau", password: `{REF:U@I:${id(listed)}}` });
    const r = resolvePayload(draft, [listed]);
    expect(r.payload.kind === "login" && r.payload.login.password).toBe("nouveau");
    expect(r.targets).toEqual([]);
  });

  it("ne touche ni l'id, ni l'historique, ni les passkeys", () => {
    const p = login({ name: "h", passwordHistory: [{ password: referenceTo(id(base)), changedAt: "2026-01-01T00:00:00Z" }] });
    const r = resolvePayload(p, [base]);
    expect(r.payload).toBe(p);
  });
});

describe("resolveForUse", () => {
  it("un élément qui lit un élément protégé l'est aussi, sur sa copie seulement", () => {
    const vaulted = login({ name: "racine", password: "très secret", reprompt: true });
    const mid = login({ name: "relais", password: referenceTo(id(vaulted)) });
    const user = login({ name: "web", password: referenceTo(id(mid)) });
    const r = resolveForUse(user, [vaulted, mid, user]);
    expect(r.payload.kind === "login" && r.payload.login).toMatchObject({ password: "très secret", reprompt: true });
    expect(user.kind === "login" && user.login.reprompt).toBeUndefined();
    // Sans élément protégé sur le chemin : rien d'ajouté.
    const plain = resolveForUse(login({ password: referenceTo(id(base)) }), [base]);
    expect(plain.payload.kind === "login" && plain.payload.login.reprompt).toBeUndefined();
  });
});

describe("import KeePass", () => {
  it("remplace les UUID KeePass par les ids importés, laisse les inconnus", () => {
    const ids = new Map([["0123456789abcdef0123456789abcdef", "new-id"]]);
    expect(rewriteReferenceIds("{REF:P@I:0123456789ABCDEF0123456789ABCDEF}/{ref:u@i:ffffffffffffffffffffffffffffffff}/{REF:P@T:x}", ids))
      .toBe("{REF:P@I:new-id}/{ref:u@i:ffffffffffffffffffffffffffffffff}/{REF:P@T:x}");
  });
});
