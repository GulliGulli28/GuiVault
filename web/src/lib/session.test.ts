/** Connexion face à un serveur qui dicte des paramètres Argon2id trop
 * faibles au prelogin : la clé d'auth ne doit jamais partir. */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fromBase64, toBase64 } from "./bytes";
import * as c from "./crypto";
import { kdfWeakerThan, pinKdf, pinnedKdf } from "./kdfPins";
import { pinFingerprint } from "./pins";
import { acceptRollback, invitationKeyFrom, loadItems, login, openOffline, refresh, wipe, type SessionState } from "./session";
import { observeRevisions } from "./vaultRevisions";

/** Un `localStorage` en mémoire (Node n'en a pas) et un `navigator` pour
 * le nom d'appareil. */
beforeEach(() => {
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
    removeItem: (k: string) => void store.delete(k),
  });
  vi.stubGlobal("navigator", { userAgent: "vitest" });
});
afterEach(() => vi.unstubAllGlobals());

/** Un faux serveur : `routes` associe la fin de l'URL à la réponse JSON
 * (200), ou à `[statut, corps]`. */
function fakeServer(routes: Record<string, unknown>, bodies: unknown[] = []): string[] {
  const calls: string[] = [];
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    calls.push(url);
    if (typeof init?.body === "string") bodies.push(JSON.parse(init.body));
    const route = Object.keys(routes).find((r) => url.endsWith(r));
    const [status, body] = !route ? [404, { code: "not_found", message: url }] : Array.isArray(routes[route]) ? (routes[route] as [number, unknown]) : [200, routes[route]];
    return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  });
  return calls;
}

const SALT = "AAAAAAAAAAAAAAAAAAAAAA==";

describe("login", () => {
  it("n'envoie rien quand le prelogin impose une dérivation hors bornes", async () => {
    const calls = fakeServer({ "/auth/prelogin": { kdf: { m_cost: 8, t_cost: 1, p_cost: 1 }, kdf_salt: SALT } });
    await expect(login("alice@example.com", "pw")).rejects.toThrowError(/refusés/);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatch(/\/auth\/prelogin$/);
  });

  it("épingle les paramètres d'une connexion réussie et refuse ensuite qu'ils baissent", async () => {
    const { material } = await c.createAccount("pw");
    const user = { id: "u-1", email: "alice@example.com", public_key: toBase64(material.publicKey), created_at: "2026-01-01T00:00:00Z" };
    fakeServer({
      "/auth/prelogin": { kdf: material.kdf, kdf_salt: toBase64(material.kdfSalt) },
      "/auth/login": {
        access_token: "a",
        refresh_token: "r",
        access_expires_in: 900,
        user,
        protected_user_key: toBase64(material.protectedUserKey),
        protected_private_key: toBase64(material.protectedPrivateKey),
      },
      "/sync": { user, vaults: [], invitations: [], server_time: "2026-01-01T00:00:00Z" },
    });
    const out = await login("Alice@Example.com", "pw");
    expect(out.kind).toBe("ok");
    expect(pinnedKdf("alice@example.com")).toEqual(material.kdf);

    // Le même serveur, compromis depuis : dans les bornes, mais plus faible.
    const calls = fakeServer({ "/auth/prelogin": { kdf: { m_cost: 19_456, t_cost: 2, p_cost: 1 }, kdf_salt: SALT } });
    await expect(login("alice@example.com", "pw")).rejects.toThrowError(/plus faible/);
    expect(calls).toHaveLength(1);
  }, 60_000);

  it("n'épingle rien quand le mot de passe est faux", async () => {
    fakeServer({
      "/auth/prelogin": { kdf: c.DEFAULT_KDF, kdf_salt: SALT },
      "/auth/login": [401, { code: "invalid_credentials", message: "Identifiants invalides" }],
    });
    await expect(login("bob@example.com", "pw")).rejects.toThrowError(/Identifiants invalides/);
    expect(pinnedKdf("bob@example.com")).toBeNull();
  }, 60_000);
});

describe("kdfPins", () => {
  it("compare comme `KdfParams::weaker_than`", () => {
    const pinned = c.DEFAULT_KDF;
    expect(kdfWeakerThan(pinned, pinned)).toBe(false);
    expect(kdfWeakerThan({ m_cost: 19_456, t_cost: 2, p_cost: 1 }, pinned)).toBe(true);
    expect(kdfWeakerThan({ ...pinned, t_cost: 2 }, pinned)).toBe(true);
    expect(kdfWeakerThan({ ...pinned, p_cost: 4 }, pinned)).toBe(false);
    expect(kdfWeakerThan(pinned, { m_cost: 19_456, t_cost: 2, p_cost: 1 })).toBe(false);
  });

  it("sépare les comptes et ignore la casse de l'e-mail", () => {
    pinKdf("Alice@Example.com", c.DEFAULT_KDF);
    expect(pinnedKdf("alice@example.com")).toEqual(c.DEFAULT_KDF);
    expect(pinnedKdf("bob@example.com")).toBeNull();
  });
});

describe("retour en arrière d'un vault", () => {
  it("alerte quand /sync annonce une révision plus basse que celle déjà vue, jusqu'à ce qu'on en prenne acte", async () => {
    const { material, account } = await c.createAccount("pw");
    const user = { id: "u-rb", email: "carol@example.com", public_key: toBase64(material.publicKey), created_at: "2026-01-01T00:00:00Z" };
    const vaultKey = new Uint8Array(32).fill(9);
    const vault = (revision: number) => ({
      id: "v-1",
      kind: "personal",
      name_enc: toBase64(c.sealVaultName(vaultKey, "v-1", "Personnel")),
      role: "owner",
      wrapped_vault_key: toBase64(c.wrapVaultKey(account.keypair, material.publicKey, "v-1", vaultKey)),
      revision,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    });
    const serve = (revision: number) => ({ user, vaults: [vault(revision)], invitations: [], server_time: "2026-01-01T00:00:00Z" });
    fakeServer({
      "/auth/prelogin": { kdf: material.kdf, kdf_salt: toBase64(material.kdfSalt) },
      "/auth/login": {
        access_token: "a",
        refresh_token: "r",
        access_expires_in: 900,
        user,
        protected_user_key: toBase64(material.protectedUserKey),
        protected_private_key: toBase64(material.protectedPrivateKey),
      },
      "/sync": serve(42),
    });
    const out = await login(user.email, "pw");
    if (out.kind !== "ok") throw new Error("connexion attendue");
    const state: SessionState = out.session;
    expect(state.rollbacks).toEqual([]);

    // La base a été restaurée (ou le serveur ment) : 42 → 37.
    fakeServer({ "/sync": serve(37) });
    await refresh(state);
    expect(state.rollbacks).toEqual([{ vaultId: "v-1", name: "Personnel", known: 42, seen: 37 }]);
    // Toujours là au /sync suivant : rien n'a changé la référence.
    await refresh(state);
    expect(state.rollbacks).toHaveLength(1);

    // Pris acte : 37 devient la référence, et le vault repart de là.
    acceptRollback(state, "v-1");
    expect(state.rollbacks).toEqual([]);
    await refresh(state);
    expect(state.rollbacks).toEqual([]);
    fakeServer({ "/sync": serve(38) });
    await refresh(state);
    expect(state.rollbacks).toEqual([]);
    fakeServer({ "/sync": serve(37) });
    await refresh(state);
    expect(state.rollbacks).toEqual([{ vaultId: "v-1", name: "Personnel", known: 38, seen: 37 }]);
  }, 60_000);

  it("sépare les comptes et les vaults", () => {
    expect(observeRevisions("u-a", [{ id: "v-1", name: "A", revision: 10 }])).toEqual([]);
    // Un autre compte (ou un autre vault) n'a rien vu : pas d'alerte.
    expect(observeRevisions("u-b", [{ id: "v-1", name: "A", revision: 3 }])).toEqual([]);
    expect(observeRevisions("u-a", [{ id: "v-2", name: "B", revision: 1 }])).toEqual([]);
    expect(observeRevisions("u-a", [{ id: "v-1", name: "A", revision: 9 }])).toEqual([{ vaultId: "v-1", name: "A", known: 10, seen: 9 }]);
  });
});

describe("provenance de la clé d'un vault", () => {
  it("dit qui a remis chaque clé : soi-même, un membre (son empreinte), ou personne (ancien format)", async () => {
    const { material, account } = await c.createAccount("pw");
    const user = { id: "u-kf", email: "dan@example.com", public_key: toBase64(material.publicKey), created_at: "2026-01-01T00:00:00Z" };
    const teammate = c.generateKeyPair();
    const vault = (id: string, wrapped: Uint8Array, key: Uint8Array) => ({
      id,
      kind: "shared",
      name_enc: toBase64(c.sealVaultName(key, id, id)),
      role: "writer",
      wrapped_vault_key: toBase64(wrapped),
      revision: 1,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    });
    const k = new Uint8Array(32).fill(4);
    fakeServer({
      "/auth/prelogin": { kdf: material.kdf, kdf_salt: toBase64(material.kdfSalt) },
      "/auth/login": {
        access_token: "a",
        refresh_token: "r",
        access_expires_in: 900,
        user,
        protected_user_key: toBase64(material.protectedUserKey),
        protected_private_key: toBase64(material.protectedPrivateKey),
      },
      "/sync": {
        user,
        vaults: [
          vault("v-mine", c.wrapVaultKey(account.keypair, material.publicKey, "v-mine", k), k),
          vault("v-team", c.wrapVaultKey(teammate, material.publicKey, "v-team", k), k),
          vault("v-old", c.sealFor(material.publicKey, k), k),
          // Une enveloppe de v-team reposée par le serveur sur un autre vault.
          vault("v-moved", c.wrapVaultKey(teammate, material.publicKey, "v-team", k), k),
        ],
        invitations: [],
        server_time: "2026-01-01T00:00:00Z",
      },
    });
    const out = await login(user.email, "pw");
    if (out.kind !== "ok") throw new Error("connexion attendue");
    const from = Object.fromEntries(out.session.vaults.map((v) => [v.id, v.keyFrom]));
    expect(from["v-mine"]).toEqual({ kind: "self" });
    expect(from["v-team"]).toEqual({ kind: "member", fingerprint: c.fingerprint(teammate.publicKey) });
    expect(from["v-old"]).toEqual({ kind: "anonymous" });
    // Liée à son vault : reposée ailleurs, elle ne s'ouvre pas — le vault est écarté.
    expect(from["v-moved"]).toBeUndefined();
  }, 60_000);
});

describe("accès d'urgence", () => {
  it("n'ouvre que les vaults enveloppés par le donneur épinglé, en lecture seule", async () => {
    const bob = c.generateKeyPair();
    const alice = c.generateKeyPair();
    const mallory = c.generateKeyPair();
    const user = { id: "u-bob", email: "bob@example.com", public_key: toBase64(bob.publicKey), created_at: "2026-01-01T00:00:00Z" };
    const party = (id: string, email: string, pk: Uint8Array) => ({ id, email, public_key: toBase64(pk), fingerprint: c.fingerprint(pk) });
    const grant = {
      id: "g-1",
      grantor: party("u-alice", "alice@example.com", alice.publicKey),
      grantee: party("u-bob", "bob@example.com", bob.publicKey),
      wait_days: 7,
      status: "granted",
      requested_at: "2026-01-01T00:00:00Z",
      access_at: "2026-01-08T00:00:00Z",
      vaults: [{ vault_id: "v-fam", has_key: true }, { vault_id: "v-forged", has_key: true }],
      created_at: "2026-01-01T00:00:00Z",
    };
    const k = new Uint8Array(32).fill(7);
    const ev = (id: string, wrapped: Uint8Array) => ({ id, kind: "shared", name_enc: toBase64(c.sealVaultName(k, id, "Famille")), wrapped_vault_key: toBase64(wrapped), revision: 3, created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z" });
    const note = (id: string, key: Uint8Array, extra: object = {}) => ({ id, vault_id: "v-fam", item_type: "note", revision: 3, deleted: false, created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z", ciphertext: toBase64(c.sealItem(key, "v-fam", id, "note", new TextEncoder().encode(JSON.stringify({ kind: "note", note: { id, name: "Codes", groupId: null, tags: [], notes: "1234" } })))), ...extra });
    const item = note("i-1", k);
    // Deux éléments à lecture restreinte : la clé du premier enveloppée par
    // Alice pour l'urgence, celle du second par quelqu'un d'autre.
    const ik = new Uint8Array(32).fill(9);
    const restricted = note("i-2", ik, { restricted: true, item_key: toBase64(c.wrapEmergencyItemKey(alice, bob.publicKey, "v-fam", "i-2", ik)) });
    const forged = note("i-3", ik, { restricted: true, item_key: toBase64(c.wrapEmergencyItemKey(mallory, bob.publicKey, "v-fam", "i-3", ik)) });
    const calls = fakeServer({
      "/sync": { user, vaults: [], invitations: [], server_time: "2026-01-01T00:00:00Z" },
      "/emergency": { granted_by_me: [], granted_to_me: [grant] },
      // Une liste : `[statut, corps]` pour le faux serveur.
      "/emergency/g-1/vaults": [200, [
        ev("v-fam", c.wrapEmergencyKey(alice, bob.publicKey, "v-fam", k)),
        // Le serveur glisse un vault à lui sous le nom d'Alice.
        ev("v-forged", c.wrapEmergencyKey(mallory, bob.publicKey, "v-forged", k)),
      ]],
      "/emergency/g-1/vaults/v-fam/items": { items: [item, restricted, forged], revision: 3 },
    });
    const state: SessionState = { user, account: { userKey: new Uint8Array(32), keypair: bob }, fingerprint: c.fingerprint(bob.publicKey), vaults: [], invitations: [], emergency: null, emergencyVaults: [], rollbacks: [] };

    // Empreinte d'Alice pas vérifiée sur cet appareil : rien n'est demandé.
    await refresh(state);
    expect(state.emergency?.granted_to_me).toHaveLength(1);
    expect(state.emergencyVaults).toEqual([]);
    expect(calls.some((u) => u.endsWith("/emergency/g-1/vaults"))).toBe(false);

    pinFingerprint("alice@example.com", c.fingerprint(alice.publicKey));
    const warnings = await refresh(state);
    expect(state.emergencyVaults.map((v) => [v.id, v.name, v.role, v.emergency?.grantor])).toEqual([["v-fam", "Famille", "reader", "alice@example.com"]]);
    expect(warnings.join(" ")).toMatch(/ne vient pas de cette personne/);
    // Pas un vault dont on est membre : ailleurs dans la session.
    expect(state.vaults).toEqual([]);
    const { items } = await loadItems(state.emergencyVaults[0]);
    expect(items[0]).toMatchObject({ ok: true, payload: { kind: "note", note: { notes: "1234" } } });
    expect(items[1]).toMatchObject({ ok: true, restricted: true, payload: { note: { notes: "1234" } } });
    expect(items[2]).toMatchObject({ ok: false, restricted: true });
    expect(calls.at(-1)).toMatch(/\/emergency\/g-1\/vaults\/v-fam\/items$/);
  });

  it("le donneur ré-enveloppe pour ses contacts épinglés les clés d'éléments restreints qui leur manquent", async () => {
    const alice = c.generateKeyPair();
    const bob = c.generateKeyPair();
    const carol = c.generateKeyPair();
    const user = { id: "u-alice", email: "alice@example.com", public_key: toBase64(alice.publicKey), created_at: "2026-01-01T00:00:00Z" };
    const party = (id: string, email: string, pk: Uint8Array) => ({ id, email, public_key: toBase64(pk), fingerprint: c.fingerprint(pk) });
    const grant = (id: string, grantee: ReturnType<typeof party>) => ({ id, grantor: party("u-alice", "alice@example.com", alice.publicKey), grantee, wait_days: 7, status: "accepted", requested_at: null, access_at: null, vaults: [{ vault_id: "v-infra", has_key: true }], created_at: "2026-01-01T00:00:00Z" });
    const ik = new Uint8Array(32).fill(4);
    const own = toBase64(c.wrapItemKey(alice, alice.publicKey, "v-infra", "i-1", ik));
    const bodies: unknown[] = [];
    const calls = fakeServer({
      "/sync": { user, vaults: [], invitations: [], server_time: "2026-01-01T00:00:00Z" },
      "/emergency": { granted_by_me: [grant("g-bob", party("u-bob", "bob@example.com", bob.publicKey)), grant("g-carol", party("u-carol", "carol@example.com", carol.publicKey))], granted_to_me: [] },
      "/emergency/item-keys/missing": [200, [
        { grant_id: "g-bob", vault_id: "v-infra", item_id: "i-1", own_key: own },
        // Carol n'est pas épinglée ici : rien pour elle.
        { grant_id: "g-carol", vault_id: "v-infra", item_id: "i-1", own_key: own },
      ]],
      "/emergency/item-keys": [204, null],
    }, bodies);
    const state: SessionState = { user, account: { userKey: new Uint8Array(32), keypair: alice }, fingerprint: c.fingerprint(alice.publicKey), vaults: [], invitations: [], emergency: null, emergencyVaults: [], rollbacks: [] };
    pinFingerprint("bob@example.com", c.fingerprint(bob.publicKey));
    await refresh(state);
    expect(calls.some((u) => u.endsWith("/emergency/item-keys"))).toBe(true);
    const sent = (bodies.at(-1) as { keys: { grant_id: string; vault_id: string; item_id: string; wrapped_key: string }[] }).keys;
    expect(sent.map((k) => k.grant_id)).toEqual(["g-bob"]);
    const opened = c.unwrapEmergencyItemKey({ userKey: new Uint8Array(32), keypair: bob }, "v-infra", "i-1", fromBase64(sent[0].wrapped_key));
    expect(opened.key).toEqual(ik);
  });
});

describe("enveloppe jointe à une invitation", () => {
  it("dit qui remet la clé avant d'accepter, et refuse une enveloppe d'un autre vault", () => {
    const me = c.generateKeyPair();
    const alice = c.generateKeyPair();
    const state = { account: { userKey: new Uint8Array(32), keypair: me }, fingerprint: c.fingerprint(me.publicKey) } as unknown as SessionState;
    const k = new Uint8Array(32).fill(8);
    const inv = (wrapped: Uint8Array | null) => ({
      id: "i-1", vault_id: "v-1", inviter_email: "alice@example.com", invitee_email: "me@example.com", invitee_public_key: null,
      invitee_fingerprint: null, role: "reader" as const, status: "pending" as const, has_key: wrapped !== null,
      wrapped_vault_key: wrapped && toBase64(wrapped), created_at: "", expires_at: "",
    });
    expect(invitationKeyFrom(state, inv(c.wrapVaultKey(alice, me.publicKey, "v-1", k)))).toEqual({ kind: "member", fingerprint: c.fingerprint(alice.publicKey) });
    expect(invitationKeyFrom(state, inv(c.sealFor(me.publicKey, k)))).toEqual({ kind: "anonymous" });
    // Le serveur joint l'enveloppe d'un autre vault : elle ne s'ouvre pas.
    expect(invitationKeyFrom(state, inv(c.wrapVaultKey(alice, me.publicKey, "v-2", k)))).toEqual({ kind: "unreadable" });
    expect(invitationKeyFrom(state, inv(null))).toBeNull();
  });
});

describe("copie hors ligne", () => {
  it("s'ouvre avec le mot de passe maître, en lecture seule, sans le serveur", async () => {
    const { material, account } = await c.createAccount("pw");
    const vaultKey = new Uint8Array(32).fill(3);
    const itemId = "i-1";
    const login = { kind: "login", login: { id: itemId, name: "GitHub", groupId: null, tags: [], username: "alice", password: "s3cret", uris: [], totp: "", passkeys: [], passwordHistory: [] } };
    const at = "2026-01-01T00:00:00Z";
    const copy = {
      user: { id: "u-off", email: "off@example.com", public_key: toBase64(material.publicKey), created_at: at },
      blobs: { kdf: material.kdf, kdf_salt: toBase64(material.kdfSalt), protected_user_key: toBase64(material.protectedUserKey), protected_private_key: toBase64(material.protectedPrivateKey) },
      vaults: [{ id: "v-1", kind: "personal" as const, name_enc: toBase64(c.sealVaultName(vaultKey, "v-1", "Personnel")), role: "owner" as const, wrapped_vault_key: toBase64(c.wrapVaultKey(account.keypair, material.publicKey, "v-1", vaultKey)), revision: 4, created_at: at, updated_at: at }],
      items: { "v-1": { revision: 4, items: [{ id: itemId, vault_id: "v-1", item_type: "login", revision: 4, ciphertext: toBase64(c.sealItem(vaultKey, "v-1", itemId, "login", new TextEncoder().encode(JSON.stringify(login)))), deleted: false, created_at: at, updated_at: at }] } },
      savedAt: at,
    };
    // Aucun appel réseau n'est permis.
    const calls = fakeServer({});

    await expect(openOffline(copy, "mauvais")).rejects.toThrowError(/incorrect/);
    const { session, warnings } = await openOffline(copy, "pw");
    expect(warnings).toEqual([]);
    expect(session.offline).toEqual({ savedAt: at });
    expect(session.vaults.map((v) => [v.name, v.role])).toEqual([["Personnel", "reader"]]);
    const page = await loadItems(session.vaults[0]);
    expect(page.items.map((i) => (i.ok && i.payload.kind === "login" ? i.payload.login.name : "?"))).toEqual(["GitHub"]);
    expect(calls).toHaveLength(0);

    // Verrouillée, la session ne lit plus la copie.
    const vault = session.vaults[0];
    wipe(session);
    await expect(loadItems(vault)).rejects.toThrow();
    expect(calls.length).toBeGreaterThan(0);
  }, 60_000);
});
