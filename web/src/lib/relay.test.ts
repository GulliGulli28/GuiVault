import { describe, expect, it } from "vitest";
import { toBase64, toBase64Url } from "./bytes";
import { parseRelayRequest, relayFragment, type RelayRequest } from "./relay";

const b64 = (n: number, fill = 7) => toBase64(new Uint8Array(n).fill(fill));
const encode = (o: unknown) => toBase64Url(new TextEncoder().encode(JSON.stringify(o)));
const base: RelayRequest = { v: 1, purpose: "second-factor", nonce: "abcdefghijklmnopqrstuvwx", challenge: b64(32), rp_id: "vault.example.com", allow: [b64(16)] };

describe("relais : la demande", () => {
  it("fait l'aller-retour par le fragment", () => {
    const frag = relayFragment(base);
    expect(frag.startsWith("#/relay/")).toBe(true);
    expect(parseRelayRequest(frag.slice("#/relay/".length))).toEqual(base);
    const unlock: RelayRequest = { v: 1, purpose: "unlock", nonce: base.nonce, challenge: b64(32), allow: [], prf_salt: b64(32) };
    expect(parseRelayRequest(relayFragment(unlock).slice(8))).toEqual({ ...unlock, rp_id: undefined });
  });

  it("refuse ce qui n'est pas une demande bien formée", () => {
    expect(parseRelayRequest("pas-du-json")).toBeNull();
    expect(parseRelayRequest(encode({ ...base, v: 2 }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, purpose: "login" }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, nonce: "court" }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, challenge: b64(8) }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, rp_id: "évil/x" }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, allow: "x" }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, allow: ["<script>"] }))).toBeNull();
  });

  it("la PRF va avec le déverrouillage, jamais avec le second facteur", () => {
    expect(parseRelayRequest(encode({ ...base, prf_salt: b64(32) }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, purpose: "unlock" }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, purpose: "enroll", prf_salt: b64(16) }))).toBeNull();
    expect(parseRelayRequest(encode({ ...base, purpose: "enroll", prf_salt: b64(32) }))).not.toBeNull();
  });
});
