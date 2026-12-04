import { beforeEach, describe, expect, it } from "vitest";
import { clearLocked, loadLocked, lock, saveTokens } from "./store";

/** `chrome.storage` et `chrome.alarms`, en mémoire. */
function area() {
  let data: Record<string, unknown> = {};
  const pick = (keys?: string | string[] | null) =>
    keys == null ? { ...data } : Object.fromEntries((Array.isArray(keys) ? keys : [keys]).filter((k) => k in data).map((k) => [k, data[k]]));
  return {
    get: async (keys?: string | string[] | null) => pick(keys),
    set: async (o: Record<string, unknown>) => { data = { ...data, ...structuredClone(o) }; },
    remove: async (keys: string | string[]) => { for (const k of Array.isArray(keys) ? keys : [keys]) delete data[k]; },
    clear: async () => { data = {}; },
  };
}

const tokens = { access_token: "a1", refresh_token: "r1", access_expires_in: 900 };
const blobs = { kdf: { m_cost: 65536, t_cost: 3, p_cost: 1 }, kdf_salt: "c2Fs", protected_user_key: "dWs=", protected_private_key: "cGs=" };
const user = { id: "u1", email: "a@example.test" };
const stored = (over: Record<string, unknown> = {}) => ({ tokens, user, account: { userKey: "S0VZ", privateKey: "UFJJ", publicKey: "UFVC" }, vaults: [], blobs, ...over });

beforeEach(() => {
  (globalThis as unknown as { chrome: unknown }).chrome = {
    storage: { session: area(), local: area() },
    alarms: { clear: async () => true, create: async () => {} },
  };
  void chrome.storage.local.set({ settings: { serverUrl: "https://vault.test" } });
});

describe("verrouiller l'extension", () => {
  it("une session du serveur garde ses jetons et son compte enveloppé, jamais ses clés", async () => {
    await chrome.storage.session.set({ session: stored(), items: { v: {} }, popup: { query: "banque" }, pin: { userId: "u1", salt: "x", sealed: "y" }, clipboardClear: "h" });
    await lock("timeout");
    const all = await chrome.storage.session.get(null);
    expect(Object.keys(all).sort()).toEqual(["clipboardClear", "locked", "pin"]);
    const locked = await loadLocked();
    expect(locked).toMatchObject({ serverUrl: "https://vault.test", tokens, user, blobs });
    expect(JSON.stringify(locked)).not.toContain("S0VZ");
  });

  it("verrouiller deux fois garde la session verrouillée", async () => {
    await chrome.storage.session.set({ session: stored() });
    await lock("manual");
    await lock("manual");
    expect(await loadLocked()).not.toBeNull();
  });

  it("se déconnecter, une session expirée, un coffre local ou une copie hors ligne effacent tout", async () => {
    for (const [reason, s] of [["signout", stored()], ["expired", stored()], ["manual", stored({ local: { path: "/c" } })], ["manual", stored({ offline: { savedAt: "x" } })]] as const) {
      await chrome.storage.session.set({ session: s, pin: { userId: "u1", salt: "x", sealed: "y" } });
      await lock(reason);
      expect(await chrome.storage.session.get(null)).toEqual({});
    }
  });

  it("les jetons qui tournent suivent la session verrouillée", async () => {
    await chrome.storage.session.set({ session: stored() });
    await lock("manual");
    await saveTokens({ ...tokens, access_token: "a2", refresh_token: "r2" });
    expect((await loadLocked())?.tokens.refresh_token).toBe("r2");
    await clearLocked();
    expect(await loadLocked()).toBeNull();
  });
});
