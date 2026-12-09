/** Un lien `otpauth://` ouvert avec GuiVault : à quel identifiant ajouter
 * le code (`otpauthOpen.ts`). */
import { describe, expect, it } from "vitest";
import type { VaultItem } from "./allItems";
import { emptyPayload } from "./items";
import { newTotpLogin, otpauthOffer, searchLogins, withTotp } from "./otpauthOpen";
import { qrSizes } from "./qr";
import type { Payload, Role } from "./types";

type V = { id: string; kind: "personal" | "shared"; role: Role; emergency?: unknown };

function login(id: string, vault: V, name: string, username: string, uri: string, totp: string | null = null): VaultItem {
  const p = emptyPayload("login") as Extract<Payload, { kind: "login" }>;
  Object.assign(p.login, { id, name, username, uris: uri ? [{ uri }] : [], totp });
  return { vault, item: { id, ok: true, payload: p } } as unknown as VaultItem;
}

const personal: V = { id: "p", kind: "personal", role: "owner" };
const shared: V = { id: "s", kind: "shared", role: "reader" };
const LINK = "otpauth://totp/GitHub:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub";
const ids = (v: VaultItem[]) => v.map((x) => x.item.id);

describe("lien otpauth ouvert avec GuiVault", () => {
  it("propose les identifiants du même service, le même compte et sans code d'abord", () => {
    const items = [
      login("autre", personal, "Banque", "alice@example.com", "https://banque.fr"),
      login("bob", personal, "GitHub perso", "bob", "https://github.com"),
      login("alice-2fa", personal, "Travail", "alice@example.com", "https://www.github.com/login", "ANCIEN"),
      login("alice", personal, "GitHub", "Alice@Example.com", ""),
      login("lu", shared, "GitHub", "alice@example.com", "github.com"),
    ];
    const offer = otpauthOffer(items, [personal, shared], LINK);
    expect(offer).toMatchObject({ issuer: "GitHub", account: "alice@example.com", vaultId: "p" });
    // Le vault en lecture seule n'est pas proposé ; la banque non plus.
    expect(ids(offer!.matches)).toEqual(["alice", "alice-2fa", "bob"]);
  });

  it("sans service nommé, le compte seul", () => {
    const items = [login("a", personal, "Site", "alice@example.com", "x.org"), login("b", personal, "Autre", "bob", "y.org")];
    const offer = otpauthOffer(items, [personal], "otpauth://totp/alice@example.com?secret=JBSWY3DPEHPK3PXP");
    expect(ids(offer!.matches)).toEqual(["a"]);
    expect(newTotpLogin(offer!)).toMatchObject({ kind: "login", login: { name: "alice@example.com", username: "alice@example.com", totp: offer!.uri } });
  });

  it("refuse ce qui n'est pas un TOTP", () => {
    expect(otpauthOffer([], [personal], "otpauth://hotp/X?secret=JBSWY3DPEHPK3PXP&counter=1")).toBeNull();
    expect(otpauthOffer([], [personal], "otpauth://totp/X")).toBeNull();
    expect(otpauthOffer([], [personal], "https://example.com")).toBeNull();
    expect(otpauthOffer([], [shared], LINK)?.vaultId).toBeNull();
  });

  it("cherche un autre identifiant, et le remplit sans rien d'autre changer", () => {
    const items = [login("a", personal, "Forge", "alice", "https://git.example.com"), login("b", shared, "Forge", "alice", "")];
    expect(ids(searchLogins(items, "git.EXAMPLE"))).toEqual(["a"]);
    expect(searchLogins(items, "  ")).toEqual([]);
    const draft = withTotp(items[0], LINK);
    expect(draft).toMatchObject({ kind: "login", login: { name: "Forge", username: "alice", totp: LINK } });
  });
});

describe("tailles de lecture d'un QR code", () => {
  it("lit une photo réduite, une capture telle quelle", () => {
    expect(qrSizes(4032, 3024)).toEqual([1000, 1600, 2400, 640]);
    expect(qrSizes(1080, 2400)).toEqual([2400, 1000, 1600, 640]);
    expect(qrSizes(300, 300)).toEqual([300]);
  });
});
