//! Le fichier clé d'un coffre local (`docs/FORMATS.md`, « Fichier clé ») :
//! un second facteur qu'on *possède*, à côté du mot de passe maître qu'on
//! *sait*, comme le fichier clé de KeePass — et lu comme lui, pour qu'un
//! fichier clé KeePass serve tel quel et que celui de GuiVault serve à
//! KeePass.
//!
//! Les 32 octets d'un fichier (`key_file_key`), dans l'ordre de KeePass :
//! - XML `<KeyFile>` version 2.0 : `<Data Hash="…">` en hexadécimal (espaces
//!   permises), vérifié par les 4 premiers octets de son SHA-256 ;
//! - XML version 1.0 : `<Data>` en base64 ;
//! - exactement 32 octets : eux-mêmes ;
//! - exactement 64 caractères hexadécimaux : leur valeur ;
//! - sinon, n'importe quel fichier : le SHA-256 de son contenu.
//!
//! Ces 32 octets se mêlent à la clé maître pour ouvrir la *user key*
//! (`MasterKey::stretched_key_with_key_file`).
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::{CryptoError, KEY_LEN, random_bytes};

/// Les 32 octets d'un fichier clé, comme KeePass les lit.
pub fn key_file_key(bytes: &[u8]) -> Result<[u8; KEY_LEN], CryptoError> {
    if let Some(key) = xml_key(bytes)? {
        return Ok(key);
    }
    if bytes.len() == KEY_LEN {
        return Ok(bytes.try_into().expect("32 octets"));
    }
    if bytes.len() == 2 * KEY_LEN
        && let Some(key) = std::str::from_utf8(bytes).ok().and_then(from_hex)
        && let Ok(key) = <[u8; KEY_LEN]>::try_from(key.as_slice())
    {
        return Ok(key);
    }
    Ok(Sha256::digest(bytes).into())
}

/// Un fichier clé neuf : XML 2.0 de KeePass (`.keyx`), 32 octets
/// aléatoires en hexadécimal et leur empreinte.
pub fn generate_key_file() -> Vec<u8> {
    let data = random_bytes(KEY_LEN);
    let hex = to_hex(&data);
    let groups: Vec<&str> = (0..hex.len()).step_by(8).map(|i| &hex[i..i + 8]).collect();
    let hash = to_hex(&Sha256::digest(&data)[..4]);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<KeyFile>\n\t<Meta>\n\t\t<Version>2.0</Version>\n\t</Meta>\n\
         \t<Key>\n\t\t<Data Hash=\"{hash}\">\n\t\t\t{}\n\t\t\t{}\n\t\t</Data>\n\t</Key>\n</KeyFile>\n",
        groups[..4].join(" "),
        groups[4..].join(" "),
    )
    .into_bytes()
}

/// Un fichier XML de KeePass, s'il en est un : `None` sinon (le fichier est
/// alors lu autrement) ; une erreur s'il en est un mais abîmé — une clé mal
/// lue n'ouvrirait rien, sans dire pourquoi.
fn xml_key(bytes: &[u8]) -> Result<Option<[u8; KEY_LEN]>, CryptoError> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    let text = text.trim_start_matches('\u{feff}');
    let Some(root) = inner(text, "KeyFile") else {
        return Ok(None);
    };
    let bad = |why: &str| CryptoError::KeyFile(why.to_string());
    let version = inner(root, "Version").map(str::trim).unwrap_or("");
    let key = inner(root, "Key").ok_or_else(|| bad("pas de <Key>"))?;
    let (attrs, data) = element(key, "Data").ok_or_else(|| bad("pas de <Data>"))?;
    let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = match version.split('.').next() {
        Some("1") => STANDARD.decode(&data).map_err(|_| bad("<Data> n'est pas du base64"))?,
        Some("2") => {
            let bytes = from_hex(&data).ok_or_else(|| bad("<Data> n'est pas de l'hexadécimal"))?;
            if let Some(hash) = attribute(attrs, "Hash") {
                let want = from_hex(hash).ok_or_else(|| bad("Hash illisible"))?;
                if Sha256::digest(&bytes)[..want.len().min(32)] != want[..] {
                    return Err(bad("empreinte fausse : fichier abîmé"));
                }
            }
            bytes
        }
        _ => return Err(bad(&format!("version « {version} » inconnue"))),
    };
    <[u8; KEY_LEN]>::try_from(bytes.as_slice())
        .map(Some)
        .map_err(|_| bad("la clé ne fait pas 32 octets"))
}

/// Le contenu du premier élément `<name …>…</name>`.
fn inner<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    element(text, name).map(|(_, body)| body)
}

/// Les attributs et le contenu du premier élément `<name …>…</name>`.
fn element<'a>(text: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let open = format!("<{name}");
    let mut from = 0;
    loop {
        let at = from + text[from..].find(&open)?;
        let rest = &text[at + open.len()..];
        // `<Key` ne doit pas prendre `<KeyFile`.
        if rest.starts_with(|c: char| c == '>' || c.is_whitespace()) {
            let end = rest.find('>')?;
            let attrs = &rest[..end];
            let body = &rest[end + 1..];
            let close = body.find(&format!("</{name}>"))?;
            return Some((attrs, &body[..close]));
        }
        from = at + open.len();
    }
}

fn attribute<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let at = attrs.find(&format!("{name}=\""))? + name.len() + 2;
    let len = attrs[at..].find('"')?;
    Some(&attrs[at..at + len])
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_files_read_back_and_differ() {
        let a = generate_key_file();
        let b = generate_key_file();
        assert_ne!(a, b);
        let text = String::from_utf8(a.clone()).unwrap();
        assert!(text.contains("<Version>2.0</Version>"), "{text}");
        // Une clé lue n'est pas le SHA-256 du fichier : c'est bien le XML.
        assert_ne!(key_file_key(&a).unwrap(), <[u8; 32]>::from(Sha256::digest(&a)));
        // Les fins de ligne changées par un éditeur n'y font rien.
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(key_file_key(crlf.as_bytes()).unwrap(), key_file_key(&a).unwrap());
    }

    #[test]
    fn keepass_rules() {
        // XML 2.0 de KeePass (exemple de sa documentation, empreinte juste).
        let data = [0x11u8; 32];
        let hash = to_hex(&Sha256::digest(data)[..4]);
        let xml = format!(
            "<?xml version=\"1.0\"?><KeyFile><Meta><Version>2.0</Version></Meta><Key><Data Hash=\"{hash}\">{}</Data></Key></KeyFile>",
            to_hex(&data)
        );
        assert_eq!(key_file_key(xml.as_bytes()).unwrap(), data);
        let wrong = xml.replace(&hash, "00000000");
        assert!(matches!(key_file_key(wrong.as_bytes()), Err(CryptoError::KeyFile(_))));
        // XML 1.0 : base64.
        let v1 = format!(
            "<KeyFile><Meta><Version>1.00</Version></Meta><Key><Data>{}</Data></Key></KeyFile>",
            STANDARD.encode([0x22u8; 32])
        );
        assert_eq!(key_file_key(v1.as_bytes()).unwrap(), [0x22u8; 32]);
        // 32 octets bruts, 64 caractères hexadécimaux, n'importe quoi d'autre.
        assert_eq!(key_file_key(&[0x33u8; 32]).unwrap(), [0x33u8; 32]);
        let hex64 = "44".repeat(32);
        assert_eq!(key_file_key(hex64.as_bytes()).unwrap(), [0x44u8; 32]);
        let photo = b"\x89PNG pas vraiment une image";
        assert_eq!(key_file_key(photo).unwrap(), <[u8; 32]>::from(Sha256::digest(photo)));
        let not_hex = "zz".repeat(32);
        assert_eq!(
            key_file_key(not_hex.as_bytes()).unwrap(),
            <[u8; 32]>::from(Sha256::digest(not_hex.as_bytes()))
        );
    }
}
