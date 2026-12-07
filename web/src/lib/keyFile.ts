/** Le fichier clé d'un coffre local — port de
 * `crates/guivault-crypto/src/key_file.rs` (règles dans `docs/FORMATS.md`,
 * « Fichier clé ») : lu comme KeePass le lit, pour qu'un fichier clé KeePass
 * serve tel quel et que celui de GuiVault serve à KeePass.
 *
 * - XML `<KeyFile>` 2.0 : `<Data Hash="…">` hexadécimal, vérifié ;
 * - XML 1.0 : `<Data>` en base64 ;
 * - exactement 32 octets : eux-mêmes ;
 * - exactement 64 caractères hexadécimaux : leur valeur ;
 * - sinon : le SHA-256 du fichier. */
import { sha256 } from "@noble/hashes/sha2.js";
import { fromBase64, randomBytes, toHex } from "./bytes";
import { KEY_LEN } from "./crypto";

export class KeyFileError extends Error {}

/** Les 32 octets d'un fichier clé. */
export function keyFileKey(bytes: Uint8Array): Uint8Array {
  const xml = xmlKey(bytes);
  if (xml) return xml;
  if (bytes.length === KEY_LEN) return bytes.slice();
  if (bytes.length === 2 * KEY_LEN) {
    const hex = fromHex(new TextDecoder("utf-8", { fatal: false }).decode(bytes));
    if (hex?.length === KEY_LEN) return hex;
  }
  return sha256(bytes);
}

/** Un fichier clé neuf : XML 2.0 de KeePass (`.keyx`). */
export function generateKeyFile(): Uint8Array {
  const data = randomBytes(KEY_LEN);
  const hex = toHex(data).toUpperCase();
  const groups = hex.match(/.{8}/g)!;
  const hash = toHex(sha256(data).slice(0, 4)).toUpperCase();
  data.fill(0);
  const text = `<?xml version="1.0" encoding="utf-8"?>\n<KeyFile>\n\t<Meta>\n\t\t<Version>2.0</Version>\n\t</Meta>\n\t<Key>\n\t\t<Data Hash="${hash}">\n\t\t\t${groups.slice(0, 4).join(" ")}\n\t\t\t${groups.slice(4).join(" ")}\n\t\t</Data>\n\t</Key>\n</KeyFile>\n`;
  return new TextEncoder().encode(text);
}

function xmlKey(bytes: Uint8Array): Uint8Array | null {
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  text = text.replace(/^\uFEFF/, "");
  const root = element(text, "KeyFile");
  if (!root) return null;
  const version = (element(root.body, "Version")?.body ?? "").trim();
  const key = element(root.body, "Key");
  if (!key) throw new KeyFileError("pas de <Key>");
  const data = element(key.body, "Data");
  if (!data) throw new KeyFileError("pas de <Data>");
  const value = data.body.replace(/\s+/g, "");
  let out: Uint8Array;
  const major = version.split(".")[0];
  if (major === "1") {
    try {
      out = fromBase64(value);
    } catch {
      throw new KeyFileError("<Data> n'est pas du base64");
    }
  } else if (major === "2") {
    const hex = fromHex(value);
    if (!hex) throw new KeyFileError("<Data> n'est pas de l'hexadécimal");
    const hash = /Hash="([^"]*)"/.exec(data.attrs)?.[1];
    if (hash !== undefined) {
      const want = fromHex(hash);
      if (!want) throw new KeyFileError("Hash illisible");
      const got = sha256(hex).slice(0, Math.min(want.length, 32));
      if (got.length !== want.length || got.some((b, i) => b !== want[i])) throw new KeyFileError("empreinte fausse : fichier abîmé");
    }
    out = hex;
  } else {
    throw new KeyFileError(`version « ${version} » inconnue`);
  }
  if (out.length !== KEY_LEN) throw new KeyFileError("la clé ne fait pas 32 octets");
  return out;
}

/** Le premier élément `<name …>…</name>` (pas `<KeyFile>` pour `Key`). */
function element(text: string, name: string): { attrs: string; body: string } | null {
  const re = new RegExp(`<${name}(\\s[^>]*)?>`, "g");
  const m = re.exec(text);
  if (!m) return null;
  const start = m.index + m[0].length;
  const close = text.indexOf(`</${name}>`, start);
  if (close < 0) return null;
  return { attrs: m[1] ?? "", body: text.slice(start, close) };
}

function fromHex(s: string): Uint8Array | null {
  if (s.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(s)) return null;
  const out = new Uint8Array(s.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(s.slice(2 * i, 2 * i + 2), 16);
  return out;
}
