import { describe, expect, it } from "vitest";
import { randomBytes } from "./bytes";
import { derivePin, newPinSalt, newPinShare, openPinText, openUserKey, sealPinText, PASSKEY_CONTEXT, extensionPasskeyKey, PIN_CONTEXT, pinKey, sealUserKey, validPin } from "./unlockKeys";

const USER = "6f1c2a8e-0000-4000-8000-000000000001";

describe("déverrouiller l'extension", () => {
  it("la passkey : la même PRF rouvre, une autre non", () => {
    const prf = randomBytes(32);
    const userKey = randomBytes(32);
    const sealed = sealUserKey(extensionPasskeyKey(prf), userKey, PASSKEY_CONTEXT, USER);
    expect(openUserKey(extensionPasskeyKey(prf), sealed, PASSKEY_CONTEXT, USER)).toEqual(userKey);
    expect(() => openUserKey(extensionPasskeyKey(randomBytes(32)), sealed, PASSKEY_CONTEXT, USER)).toThrow();
  });

  it("une enveloppe ne passe ni pour l'autre méthode ni pour un autre compte", () => {
    const key = randomBytes(32);
    const sealed = sealUserKey(key, randomBytes(32), PASSKEY_CONTEXT, USER);
    expect(() => openUserKey(key, sealed, PIN_CONTEXT, USER)).toThrow();
    expect(() => openUserKey(key, sealed, PASSKEY_CONTEXT, "6f1c2a8e-0000-4000-8000-000000000002")).toThrow();
  });

  it("le PIN : il faut le bon PIN et la part du serveur", async () => {
    const salt = newPinSalt();
    const share = newPinShare();
    const userKey = randomBytes(32);
    const a = await derivePin("482916", salt);
    const sealed = sealUserKey(pinKey(a.secret, share), userKey, PIN_CONTEXT, USER);

    const again = await derivePin("482916", salt);
    expect(again.verifier).toEqual(a.verifier);
    expect(openUserKey(pinKey(again.secret, share), sealed, PIN_CONTEXT, USER)).toEqual(userKey);
    // Sans la part du serveur, le PIN seul n'ouvre rien.
    expect(() => openUserKey(pinKey(again.secret, newPinShare()), sealed, PIN_CONTEXT, USER)).toThrow();

    const wrong = await derivePin("482917", salt);
    expect(wrong.verifier).not.toEqual(a.verifier);
    // Le vérificateur (vu du serveur) n'est pas la clé.
    expect(a.verifier).not.toEqual(a.secret);
  }, 30_000);

  it("le PIN gardé sous la user key ne s'ouvre qu'avec elle, et pour ce compte", () => {
    const userKey = randomBytes(32);
    const sealed = sealPinText(userKey, "482916", USER);
    expect(openPinText(userKey, sealed, USER)).toBe("482916");
    expect(() => openPinText(randomBytes(32), sealed, USER)).toThrow();
    expect(() => openPinText(userKey, sealed, "6f1c2a8e-0000-4000-8000-000000000002")).toThrow();
  });

  it("un PIN d'au moins six caractères, sans espace autour", () => {
    expect(validPin("12345")).toBe(false);
    expect(validPin("123456")).toBe(true);
    expect(validPin(" 123456")).toBe(false);
    expect(validPin("une phrase")).toBe(true);
  });
});
