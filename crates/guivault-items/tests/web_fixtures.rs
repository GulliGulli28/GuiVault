//! Ce que l'interface web écrit se relit ici, sans perte. `web-items.json`
//! est produit par `GUIVAULT_WRITE_VECTORS=1 npx vitest run` dans `web/`.
use guivault_items::*;
use serde_json::Value;

#[test]
fn web_items_parse_and_roundtrip() {
    let raw = include_str!("web-items.json");
    let values: Vec<Value> = serde_json::from_str(raw).unwrap();
    assert_eq!(values.len(), 7);
    // Le champ de l'entité : le `kind`, en camelCase (`api-key` → `apiKey`).
    let field = |kind: &str| match kind {
        "api-key" => "apiKey".to_string(),
        k => k.to_string(),
    };
    for v in &values {
        let item = SecretItem::from_json(v.to_string().as_bytes()).unwrap();
        assert_eq!(item.item_type(), v["kind"].as_str().unwrap());
        let kind = field(v["kind"].as_str().unwrap());
        let kind = kind.as_str();
        assert_eq!(item.id().to_string(), v[kind]["id"].as_str().unwrap());
        assert!(SecretItem::is_secret_type(item.item_type()));
        // Re-sérialisé puis relu : identique, et rien de perdu par rapport
        // au JSON d'origine (chaque clé du web est encore là).
        let again: Value = serde_json::from_str(&item.to_json().unwrap()).unwrap();
        for (key, val) in v[kind].as_object().unwrap() {
            assert_eq!(&again[kind][key], val, "{kind}.{key}");
        }
    }
    let login = SecretItem::from_json(values[0].to_string().as_bytes()).unwrap();
    let SecretItem::Login { login } = login else { panic!() };
    assert_eq!(login.username, "alice");
    assert_eq!(login.uris[0].uri, "https://github.com");
    assert_eq!(login.passkeys[0].rp_id, "github.com");
    assert!(login.passkeys[0].discoverable);
    assert_eq!(login.password_history[0].password, "old");
    assert_eq!(login.base.fields.as_ref().unwrap()[0].r#type, FieldType::Hidden);
    assert_eq!(login.base.favorite, Some(true));
    let auto_type = login.auto_type.as_ref().unwrap();
    assert_eq!(
        auto_type.sequence.as_deref(),
        Some("{USERNAME}{TAB}{PASSWORD}{TAB}{TOTP}{ENTER}")
    );
    assert_eq!(auto_type.windows.as_ref().unwrap()[0].title, "*GitHub*Firefox");
    assert_eq!(auto_type.enabled, None);
    assert_eq!(
        login.account_id.map(|id| id.to_string()).as_deref(),
        Some("88888888-8888-4888-8888-888888888888")
    );
    assert_eq!(login.favicon.as_deref(), Some("data:image/png;base64,iVBORw0KGgo="));
    let SecretItem::Note { note } = SecretItem::from_json(values[1].to_string().as_bytes()).unwrap() else {
        panic!()
    };
    let attachment = &note.base.attachments.as_ref().unwrap()[0];
    assert_eq!((attachment.name.as_str(), attachment.size), ("scan.pdf", 12345));

    let card = SecretItem::from_json(values[2].to_string().as_bytes()).unwrap();
    assert_eq!(
        card.base().icon.as_deref(),
        Some("99999999-9999-4999-8999-999999999999")
    );
    let SecretItem::Aws { aws } = SecretItem::from_json(values[4].to_string().as_bytes()).unwrap() else {
        panic!()
    };
    assert_eq!(aws.auth_type, AwsAuthType::Sso);
    assert_eq!(aws.profiles[0].account_id, "123456789012");
    let SecretItem::ApiKey { api_key } = SecretItem::from_json(values[5].to_string().as_bytes()).unwrap() else {
        panic!()
    };
    assert_eq!(api_key.secret, "ghp_x");
    let SecretItem::Account { account } = SecretItem::from_json(values[6].to_string().as_bytes()).unwrap() else {
        panic!()
    };
    assert_eq!((account.username.as_str(), account.password.as_str()), ("alice", "pw"));
    assert_eq!(account.password_history[0].password, "old");
}
