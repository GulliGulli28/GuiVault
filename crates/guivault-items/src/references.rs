//! Les références entre champs, à la KeePass — le miroir de
//! `web/src/lib/references.ts` (règles dans `docs/ITEMS.md`, « Références
//! entre champs »). `{REF:P@I:<id>}` dans un champ vaut le mot de passe de
//! l'élément `<id>`.
//!
//! `{REF:<voulu>@<cherché>:<texte>}`, sans casse pour `REF` et les lettres :
//! voulu `T U P A N I`, cherché `I` (l'id, avec ou sans tirets) ou
//! `T U P A N O` (le premier élément, par nom, dont le champ **contient** le
//! texte, casse comprise).
//!
//! Travaille sur le JSON des items (`{ "kind": "login", "login": { … } }`),
//! comme `gv` les lit : tout type, tout champ. Seulement parmi les éléments
//! donnés — **ceux du même vault** qu'on a pu ouvrir. Résolu à l'usage,
//! jamais à l'écriture : l'item garde sa référence. Ce qui ne se résout pas
//! (introuvable, cycle, trop profond) reste tel quel, et se dit
//! (`Unresolved`).
use serde_json::Value;
use std::collections::BTreeSet;

/// Comme KeePass (et le web) : au-delà, on s'arrête.
pub const MAX_DEPTH: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// Le texte de la référence, accolades comprises.
    pub token: String,
    pub wanted: char,
    pub search_in: char,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Cycle,
    Depth,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub reference: Reference,
    pub reason: Reason,
}

pub fn has_references(s: &str) -> bool {
    s.to_ascii_uppercase().contains("{REF:")
}

/// Une référence qui commence au début de `s`, et sa longueur en octets.
fn parse_at(s: &str) -> Option<(Reference, usize)> {
    let b = s.as_bytes();
    if b.len() < 10 || !b[..5].eq_ignore_ascii_case(b"{REF:") || b[6] != b'@' || b[8] != b':' {
        return None;
    }
    let wanted = (b[5] as char).to_ascii_uppercase();
    let search_in = (b[7] as char).to_ascii_uppercase();
    if !"TUPANI".contains(wanted) || !"TUPANIO".contains(search_in) {
        return None;
    }
    let end = 9 + s[9..].find('}')?;
    Some((
        Reference {
            token: s[..=end].to_string(),
            wanted,
            search_in,
            text: s[9..end].to_string(),
        },
        end + 1,
    ))
}

/// Remplace chaque référence de `s` par ce que rend `f`.
fn replace_refs(s: &str, mut f: impl FnMut(Reference) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some((r, len)) = parse_at(&s[i..]) {
            out.push_str(&f(r));
            i += len;
        } else {
            let c = s[i..].chars().next().expect("indice sur une frontière de caractère");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

pub fn parse_references(s: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    replace_refs(s, |r| {
        out.push(r);
        String::new()
    });
    out
}

/// La clé de l'entité des secrets — les seuls qui portent ou reçoivent une
/// référence.
fn entity_key(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "login" => "login",
        "note" => "note",
        "card" => "card",
        "identity" => "identity",
        "aws" => "aws",
        "api-key" => "apiKey",
        "account" => "account",
        _ => return None,
    })
}

fn entity(p: &Value) -> Option<&Value> {
    p.get(entity_key(p["kind"].as_str()?)?).filter(|e| e.is_object())
}

fn id_of(p: &Value) -> Option<&str> {
    entity(p)?["id"].as_str()
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Un champ d'un élément, par sa lettre KeePass ; `None` s'il n'en a pas.
pub fn field_of(p: &Value, letter: char) -> Option<String> {
    let e = entity(p)?;
    let kind = p["kind"].as_str()?;
    match letter {
        'T' => Some(str_of(&e["name"])),
        'I' => e["id"].as_str().map(str::to_string),
        'N' if kind == "note" => Some(str_of(&e["content"])),
        'N' => Some(str_of(&e["notes"])),
        'U' => match kind {
            "login" | "account" | "identity" => Some(str_of(&e["username"])),
            "api-key" => Some(str_of(&e["keyId"])),
            _ => None,
        },
        'P' => match kind {
            "login" | "account" => Some(str_of(&e["password"])),
            "api-key" => Some(str_of(&e["secret"])),
            _ => None,
        },
        'A' => match kind {
            "login" => Some(str_of(&e["uris"][0]["uri"])),
            "api-key" => Some(str_of(&e["url"])),
            _ => None,
        },
        _ => None,
    }
}

fn bare_id(s: &str) -> String {
    s.replace('-', "").to_lowercase()
}

fn find_target<'a>(r: &Reference, items: &[&'a Value]) -> Option<&'a Value> {
    if r.search_in == 'I' {
        let want = bare_id(r.text.trim());
        if want.is_empty() {
            return None;
        }
        return items
            .iter()
            .copied()
            .find(|p| id_of(p).is_some_and(|id| bare_id(id) == want));
    }
    if r.text.is_empty() {
        return None;
    }
    let mut sorted: Vec<&Value> = items.iter().copied().filter(|p| entity(p).is_some()).collect();
    let name = |p: &Value| str_of(&entity(p).expect("filtré")["name"]).to_lowercase();
    sorted.sort_by(|a, b| name(a).cmp(&name(b)).then_with(|| id_of(a).cmp(&id_of(b))));
    sorted.into_iter().find(|p| {
        if r.search_in == 'O' {
            return entity(p).expect("filtré")["fields"]
                .as_array()
                .is_some_and(|fs| fs.iter().any(|f| str_of(&f["value"]).contains(&r.text)));
        }
        field_of(p, r.search_in).is_some_and(|v| v.contains(&r.text))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub value: String,
    /// Les ids des éléments dont une valeur a été reprise (ou l'aurait été).
    pub targets: BTreeSet<String>,
    pub unresolved: Vec<Unresolved>,
}

/// Les références de `s` remplacées par leur valeur, parmi `items`.
pub fn resolve_text(s: &str, items: &[&Value]) -> Resolution {
    let mut targets = BTreeSet::new();
    let mut unresolved = Vec::new();
    let value = walk(s, items, &mut Vec::new(), &mut targets, &mut unresolved);
    Resolution {
        value,
        targets,
        unresolved,
    }
}

fn walk(
    text: &str,
    items: &[&Value],
    stack: &mut Vec<String>,
    targets: &mut BTreeSet<String>,
    unresolved: &mut Vec<Unresolved>,
) -> String {
    if !has_references(text) {
        return text.to_string();
    }
    replace_refs(text, |r| {
        let fail = |r: Reference, reason, unresolved: &mut Vec<Unresolved>| {
            let token = r.token.clone();
            unresolved.push(Unresolved { reference: r, reason });
            token
        };
        let Some(target) = find_target(&r, items) else {
            return fail(r, Reason::Missing, unresolved);
        };
        let id = id_of(target).unwrap_or_default().to_string();
        targets.insert(id.clone());
        if stack.contains(&id) {
            return fail(r, Reason::Cycle, unresolved);
        }
        if stack.len() >= MAX_DEPTH {
            return fail(r, Reason::Depth, unresolved);
        }
        let Some(v) = field_of(target, r.wanted) else {
            return fail(r, Reason::Missing, unresolved);
        };
        stack.push(id);
        let out = walk(&v, items, stack, targets, unresolved);
        stack.pop();
        out
    })
}

/// Ce qui ne se résout pas : les liens, les pièces jointes, les passkeys,
/// l'historique, et les séquences de saisie automatique (voir le web).
const SKIP: &[&str] = &[
    "id",
    "groupId",
    "accountId",
    "attachments",
    "passkeys",
    "passwordHistory",
    "favicon",
    "icon",
    "tags",
    "reprompt",
    "favorite",
    "autoType",
];

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPayload {
    pub payload: Value,
    /// Les autres éléments lus (pas lui-même).
    pub targets: BTreeSet<String>,
    pub unresolved: Vec<Unresolved>,
}

/// Une copie de l'élément, ses références remplacées par leur valeur — pour
/// s'en servir, jamais pour l'écrire. Ses propres champs comptent, dans sa
/// version à lui (pas celle de `items`).
pub fn resolve_payload(p: &Value, items: &[&Value]) -> ResolvedPayload {
    let unchanged = || ResolvedPayload {
        payload: p.clone(),
        targets: BTreeSet::new(),
        unresolved: Vec::new(),
    };
    let (Some(key), Some(e)) = (p["kind"].as_str().and_then(entity_key), entity(p)) else {
        return unchanged();
    };
    if !has_references(&e.to_string()) {
        return unchanged();
    }
    let me = id_of(p).map(str::to_string);
    let mut pool: Vec<&Value> = vec![p];
    pool.extend(items.iter().copied().filter(|x| id_of(x).map(str::to_string) != me));
    let mut targets = BTreeSet::new();
    let mut unresolved = Vec::new();
    let resolved = visit(e, None, &pool, &mut targets, &mut unresolved);
    if let Some(me) = &me {
        targets.remove(me);
    }
    let mut payload = p.clone();
    payload[key] = resolved;
    ResolvedPayload {
        payload,
        targets,
        unresolved,
    }
}

fn visit(
    v: &Value,
    key: Option<&str>,
    pool: &[&Value],
    targets: &mut BTreeSet<String>,
    unresolved: &mut Vec<Unresolved>,
) -> Value {
    if key.is_some_and(|k| SKIP.contains(&k)) {
        return v.clone();
    }
    match v {
        Value::String(s) if has_references(s) => {
            let r = resolve_text(s, pool);
            targets.extend(r.targets);
            unresolved.extend(r.unresolved);
            Value::String(r.value)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| visit(x, None, pool, targets, unresolved)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), visit(x, Some(k), pool, targets, unresolved)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE_ID: &str = "1b2c3d4e-0000-4000-8000-00000000000a";

    fn login(id: &str, name: &str, username: &str, password: &str) -> Value {
        json!({ "kind": "login", "login": { "id": id, "name": name, "username": username, "password": password,
            "uris": [{ "uri": "https://ldap.test", "match": null }], "notes": "le compte du domaine" } })
    }

    fn base() -> Value {
        login(BASE_ID, "LDAP", "jdupont", "s3cret")
    }

    #[test]
    fn parse_without_case() {
        assert!(has_references("x{ref:p@i:abc}y"));
        assert!(!has_references("{REF"));
        let refs = parse_references("{ref:p@i:AbC} et {REF:U@T:LDAP} et {REF:Z@I:x}");
        assert_eq!(refs.len(), 2);
        assert_eq!(
            (refs[0].wanted, refs[0].search_in, refs[0].text.as_str()),
            ('P', 'I', "AbC")
        );
        assert_eq!(refs[1].token, "{REF:U@T:LDAP}");
    }

    #[test]
    fn by_id_with_or_without_dashes() {
        let b = base();
        let items = [&b];
        assert_eq!(resolve_text(&format!("{{REF:P@I:{BASE_ID}}}"), &items).value, "s3cret");
        let bare = BASE_ID.replace('-', "").to_uppercase();
        assert_eq!(resolve_text(&format!("{{REF:U@I:{bare}}}"), &items).value, "jdupont");
        assert_eq!(
            resolve_text(&format!("pré-{{REF:A@I:{BASE_ID}}}-post"), &items).value,
            "pré-https://ldap.test-post"
        );
        assert_eq!(
            resolve_text(&format!("{{REF:N@I:{BASE_ID}}}"), &items).value,
            "le compte du domaine"
        );
        assert_eq!(resolve_text(&format!("{{REF:T@I:{BASE_ID}}}"), &items).value, "LDAP");
    }

    #[test]
    fn by_field_first_by_name_case_sensitive() {
        let b = base();
        let other = login("2b", "Autre LDAP", "x", "autre");
        let items = [&b, &other];
        assert_eq!(resolve_text("{REF:P@T:LDAP}", &items).value, "autre");
        assert_eq!(resolve_text("{REF:P@U:jdup}", &items).value, "s3cret");
        assert_eq!(
            resolve_text("{REF:P@T:ldap}", &items).unresolved[0].reason,
            Reason::Missing
        );
        let mut z = login("3c", "Z", "", "zz");
        z["login"]["fields"] = json!([{ "name": "matricule", "value": "M-42", "type": "text" }]);
        assert_eq!(resolve_text("{REF:P@O:M-42}", &[&b, &other, &z]).value, "zz");
    }

    #[test]
    fn chains_cycles_and_depth() {
        let a = login("a", "a", "", "fin");
        let b = login("b", "b", "", "{REF:P@I:a}");
        assert_eq!(resolve_text("{REF:P@I:b}", &[&a, &b]).value, "fin");

        let x = login("x", "x", "", "{REF:P@I:y}");
        let y = login("y", "y", "", "{REF:P@I:x}");
        let r = resolve_text("{REF:P@I:x}", &[&x, &y]);
        assert!(r.unresolved.iter().any(|u| u.reason == Reason::Cycle));

        let mut chain = vec![login("0", "0", "", "bout")];
        for i in 1..=MAX_DEPTH + 2 {
            chain.push(login(
                &i.to_string(),
                &i.to_string(),
                "",
                &format!("{{REF:P@I:{}}}", i - 1),
            ));
        }
        let refs: Vec<&Value> = chain.iter().collect();
        let deep = resolve_text(&format!("{{REF:P@I:{}}}", MAX_DEPTH + 2), &refs);
        assert!(deep.unresolved.iter().any(|u| u.reason == Reason::Depth));
    }

    #[test]
    fn unresolved_stays_visible() {
        let b = base();
        let token = "{REF:P@I:00000000000000000000000000000000}";
        let r = resolve_text(token, &[&b]);
        assert_eq!(r.value, token);
        assert_eq!(r.unresolved.len(), 1);
        let note = json!({ "kind": "note", "note": { "id": "n", "name": "n", "content": "c" } });
        assert_eq!(
            resolve_text("{REF:P@I:n}", &[&note]).unresolved[0].reason,
            Reason::Missing
        );
        assert_eq!(resolve_text("{REF:N@I:n}", &[&note]).value, "c");
        assert_eq!(
            resolve_text("{REF:P@I:anything}", &[]).unresolved[0].reason,
            Reason::Missing
        );
    }

    #[test]
    fn payload_copy_resolved_original_kept() {
        let b = base();
        let mut user = login(
            "u",
            "web",
            &format!("{{REF:U@I:{BASE_ID}}}"),
            &format!("{{REF:P@I:{BASE_ID}}}"),
        );
        user["login"]["fields"] =
            json!([{ "name": "pin", "value": format!("{{REF:N@I:{BASE_ID}}}"), "type": "hidden" }]);
        user["login"]["passwordHistory"] = json!([{ "password": format!("{{REF:P@I:{BASE_ID}}}"), "changedAt": "x" }]);
        let r = resolve_payload(&user, &[&b, &user]);
        assert_eq!(r.payload["login"]["username"], "jdupont");
        assert_eq!(r.payload["login"]["password"], "s3cret");
        assert_eq!(r.payload["login"]["fields"][0]["value"], "le compte du domaine");
        assert_eq!(
            r.payload["login"]["passwordHistory"][0]["password"],
            format!("{{REF:P@I:{BASE_ID}}}")
        );
        assert_eq!(r.targets.into_iter().collect::<Vec<_>>(), vec![BASE_ID.to_string()]);
        assert!(r.unresolved.is_empty());
        assert_eq!(user["login"]["password"], format!("{{REF:P@I:{BASE_ID}}}"));
    }

    #[test]
    fn payload_reads_its_own_version() {
        let listed = login("me", "moi", "ancien", "");
        let draft = login("me", "moi", "nouveau", "{REF:U@I:me}");
        let r = resolve_payload(&draft, &[&listed]);
        assert_eq!(r.payload["login"]["password"], "nouveau");
        assert!(r.targets.is_empty());
    }
}
