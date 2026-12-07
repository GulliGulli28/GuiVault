//! `gv` de bout en bout : un vrai serveur (base jetable, comme
//! `guivault-server/tests/api.rs`), un compte et des éléments écrits avec la
//! vraie cryptographie, puis la bibliothèque et le binaire `gv`. Sans
//! Postgres joignable (`GUIVAULT_TEST_DATABASE_URL`), le test s'ignore.
use guivault_cli::store::Home;
use guivault_cli::{Prompt, SecretRef, vault};
use guivault_crypto as gc;
use guivault_protocol::*;
use guivault_server::config::Config;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use uuid::Uuid;

const DEFAULT_DB: &str = "postgres://guivault:test@localhost:55432/guivault_test";

struct Server {
    root: String,
    db_name: String,
    admin_url: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    rt: tokio::runtime::Runtime,
}

impl Server {
    /// Le serveur tourne sur son propre runtime : le test reste synchrone,
    /// comme `gv` (client HTTP bloquant).
    fn start() -> Option<Self> {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let admin_url = std::env::var("GUIVAULT_TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_DB.into());
        let admin = match rt.block_on(sqlx::PgPool::connect(&admin_url)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("⚠ pas de Postgres de test ({admin_url}) : {e} — test ignoré");
                return None;
            }
        };
        let db_name = format!("guivault_cli_{}", Uuid::new_v4().simple());
        rt.block_on(sqlx::query(&format!("CREATE DATABASE {db_name}")).execute(&admin))
            .unwrap();
        let mut url = url::Url::parse(&admin_url).unwrap();
        url.set_path(&db_name);
        let config = Config {
            database_url: url.to_string(),
            bind: "127.0.0.1:0".parse().unwrap(),
            registration: RegistrationMode::Open,
            allowed_emails: vec![],
            secret: b"test-secret-test-secret-test-secret-test".to_vec(),
            totp_key: Config::derive_totp_key(b"test-secret-test-secret-test-secret-test"),
            access_ttl: Duration::from_secs(900),
            refresh_ttl: Duration::from_secs(86400),
            invitation_ttl: Duration::from_secs(86400),
            trust_proxy: guivault_server::config::TrustProxy::No,
            max_item_bytes: 64 * 1024,
            item_history: 20,
            trash_days: 30,
            send_max_days: 30,
            max_attachment_bytes: 10 * 1024 * 1024,
            passkeys: None,
            health_lookups: false,
            hibp_url: String::new(),
            site_icons: false,
            site_icons_private: false,
            twofa_directory_url: String::new(),
            allowed_ips: Default::default(),
            admin_allowed_ips: Default::default(),
            quota_bytes: 0,
            backup: None,
            mail: None,
            public_url: None,
            security_contact: None,
            auth_rate_burst: 1000,
            auth_rate_per_second: 1000,
            log_json: false,
        };
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        rt.spawn(async move {
            guivault_server::serve(config, move |a| addr_tx.send(a).unwrap(), async {
                let _ = stop_rx.await;
            })
            .await
            .unwrap();
        });
        let addr = addr_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        Some(Self {
            root: format!("http://{addr}"),
            db_name,
            admin_url,
            stop: Some(stop_tx),
            rt,
        })
    }

    fn api(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.root)
    }

    /// La base du serveur, pour jouer un serveur qui ment.
    fn sql(&self, query: &str, bytes: Option<Vec<u8>>) {
        let mut url = url::Url::parse(&self.admin_url).unwrap();
        url.set_path(&self.db_name);
        self.rt.block_on(async {
            let pool = sqlx::PgPool::connect(url.as_str()).await.unwrap();
            let q = sqlx::query(query);
            let q = match bytes {
                Some(b) => q.bind(b),
                None => q,
            };
            q.execute(&pool).await.unwrap();
        });
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
        let (url, db) = (self.admin_url.clone(), self.db_name.clone());
        self.rt.block_on(async move {
            if let Ok(admin) = sqlx::PgPool::connect(&url).await {
                let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"))
                    .execute(&admin)
                    .await;
            }
        });
    }
}

struct Fixed(&'static str);

impl Prompt for Fixed {
    fn password(&self, _: &str) -> anyhow::Result<String> {
        Ok(self.0.into())
    }
    fn code(&self, _: &str) -> anyhow::Result<String> {
        anyhow::bail!("pas de second facteur attendu")
    }
}

/// Un élément créé comme l'interface web le crée (sans manifeste : à
/// appeler avant [`write_manifest`]). Rend son id.
fn put_item(
    server: &Server,
    token: &str,
    key: &gc::SymmetricKey,
    vid: Uuid,
    kind: &str,
    entity_key: &str,
    entity: Value,
) -> Uuid {
    let id = Uuid::new_v4();
    let mut e = entity;
    e["id"] = json!(id);
    let payload = json!({ "kind": kind, entity_key: e });
    let ct = gc::seal_item(
        key,
        &vid.to_string(),
        &id.to_string(),
        kind,
        payload.to_string().as_bytes(),
    )
    .unwrap();
    let res = reqwest::blocking::Client::new()
        .put(server.api(&format!("/vaults/{vid}/items/{id}")))
        .bearer_auth(token)
        .json(&PutItemRequest {
            item_type: kind.into(),
            ciphertext: ct,
            base_revision: None,
            manifest: None,
        })
        .send()
        .unwrap();
    assert_eq!(res.status(), 201);
    id
}

/// Le manifeste, comme l'interface web l'écrit : d'après les items servis,
/// créé (base 0) ou réécrit. Rend le blob scellé.
fn write_manifest(server: &Server, token: &str, key: &gc::SymmetricKey, vid: Uuid, base: i64) -> Vec<u8> {
    let http = reqwest::blocking::Client::new();
    let page: ItemsPage = http
        .get(server.api(&format!("/vaults/{vid}/items")))
        .bearer_auth(token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let live: Vec<(String, Vec<u8>)> = page
        .items
        .into_iter()
        .filter(|i| !i.deleted)
        .map(|i| (i.id.to_string(), i.ciphertext))
        .collect();
    let m = gc::Manifest::of(base + 1, live.iter().map(|(i, c)| (i.as_str(), c.as_slice())));
    let res = http
        .put(server.api(&format!("/vaults/{vid}/manifest")))
        .bearer_auth(token)
        .json(&PutManifestRequest {
            ciphertext: gc::seal_manifest(key, &vid.to_string(), &m).unwrap(),
            base_revision: base,
            vault_revision: page.revision,
        })
        .send()
        .unwrap();
    assert!(res.status().is_success(), "{}", res.text().unwrap());
    gc::seal_manifest(key, &vid.to_string(), &m).unwrap()
}

/// Un compte et ses éléments, écrits comme l'interface web les écrit. Rend
/// la clé et l'id du vault personnel, et un jeton d'accès.
fn seed(server: &Server, email: &str, password: &str) -> (gc::SymmetricKey, Uuid, String) {
    let http = reqwest::blocking::Client::new();
    let (material, account) = gc::create_account(password).unwrap();
    let key = gc::SymmetricKey::random();
    let vid = Uuid::new_v4();
    let res = http
        .post(server.api("/auth/register"))
        .json(&RegisterRequest {
            email: email.into(),
            kdf: material.kdf,
            kdf_salt: material.kdf_salt,
            auth_key: material.auth_key,
            protected_user_key: material.protected_user_key,
            public_key: material.public_key,
            protected_private_key: material.protected_private_key,
            personal_vault: CreateVaultRequest {
                id: vid,
                name_enc: gc::seal_vault_name(&key, &vid.to_string(), "Personnel").unwrap(),
                wrapped_vault_key: gc::wrap_vault_key(
                    &account.keypair,
                    &account.keypair.public,
                    &vid.to_string(),
                    &key,
                )
                .unwrap(),
            },
            device_name: None,
        })
        .send()
        .unwrap();
    assert_eq!(res.status(), 201);
    let login: LoginResponse = res.json().unwrap();
    let put = |kind: &str, entity_key: &str, entity: Value| {
        put_item(server, &login.tokens.access_token, &key, vid, kind, entity_key, entity)
    };
    let github = put(
        "login",
        "login",
        json!({ "name": "GitHub", "username": "alice", "password": "gh-pass",
        "uris": [{ "uri": "https://github.com" }], "totp": "JBSWY3DPEHPK3PXP",
        "fields": [{ "name": "Recovery", "value": "rc-1", "type": "hidden" }],
        "futureField": { "from": "a newer client" } }),
    );
    // Des références `{REF:…}` : par id (sans tirets) et par nom.
    put(
        "login",
        "login",
        json!({ "name": "Miroir", "username": "{REF:U@T:GitHub}",
        "password": format!("pré-{{REF:P@I:{}}}", github.simple()),
        "uris": [{ "uri": "https://mirror.example" }] }),
    );
    put(
        "login",
        "login",
        json!({ "name": "Cassé", "username": "c", "password": "{REF:P@I:00000000000000000000000000000000}" }),
    );
    put(
        "login",
        "login",
        json!({ "name": "GitLab interne", "username": "bob", "password": "gl-pass",
        "uris": [{ "uri": "gitlab.corp.example:8443" }] }),
    );
    put(
        "api-key",
        "apiKey",
        json!({ "name": "Stripe", "keyId": "pk_1", "secret": "sk_1" }),
    );
    put(
        "aws",
        "aws",
        json!({ "name": "Prod", "authType": "keys", "accessKeyId": "AKIA1", "secretAccessKey": "wJal1" }),
    );
    put(
        "aws",
        "aws",
        json!({ "name": "SSO", "authType": "sso", "ssoStartUrl": "https://x.awsapps.com/start" }),
    );
    put("note", "note", json!({ "name": "Doublon", "content": "a" }));
    put("note", "note", json!({ "name": "Doublon", "content": "b" }));
    (key, vid, login.tokens.access_token)
}

#[test]
fn gv_end_to_end() {
    let Some(mut server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-test-{}", Uuid::new_v4().simple()));
    let home = Home(dir.clone());
    let (email, pw) = ("alice@t.io", "cli master password");
    seed(&server, email, pw);

    // Connexion : la clé de session, le cache rempli.
    let key = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap();
    let (mut account, unlocked) = guivault_cli::unlocked(&home, Some(&key), None).unwrap();
    let (cache, warning) = guivault_cli::cache(&home, &mut account).unwrap();
    assert!(warning.is_none());
    let opened = vault::open(&unlocked, &cache);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
    let get = |r: &str| guivault_cli::resolve(&opened, &guivault_cli::parse_ref(r).unwrap());

    // Références, champs, secret par défaut.
    assert_eq!(get("gv://Personnel/GitHub/password").unwrap(), "gh-pass");
    assert_eq!(get("gv://personal/github/username").unwrap(), "alice");
    assert_eq!(
        get("gv://GitHub/recovery").unwrap_err().to_string(),
        "aucun vault « GitHub »"
    );
    assert_eq!(get("gv://Personnel/GitHub/recovery").unwrap(), "rc-1");
    assert_eq!(get("gv://Personnel/GitHub/totp").unwrap().len(), 6);
    assert_eq!(get("gv://Stripe").unwrap(), "sk_1");
    assert_eq!(get("gv://Personnel/Stripe/key-id").unwrap(), "pk_1");
    let err = guivault_cli::resolve(
        &opened,
        &SecretRef {
            vault: None,
            item: "Doublon".into(),
            field: None,
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("plusieurs éléments"), "{err}");

    // Les références `{REF:…}` se résolvent dans le vault ; une sans cible
    // est une erreur, pas le texte de la référence.
    assert_eq!(get("gv://Personnel/Miroir/password").unwrap(), "pré-gh-pass");
    assert_eq!(get("gv://Personnel/Miroir/username").unwrap(), "alice");
    let err = get("gv://Personnel/Cassé").unwrap_err().to_string();
    assert!(err.contains("référence sans cible"), "{err}");
    assert_eq!(get("gv://Personnel/Cassé/username").unwrap(), "c");

    // `gv run` : seules les valeurs gv:// changent.
    let env = vec![
        ("DB".to_string(), "gv://Stripe".to_string()),
        ("PLAIN".to_string(), "x".to_string()),
    ];
    assert_eq!(
        guivault_cli::resolve_env(&opened, &env).unwrap(),
        vec![("DB".to_string(), "sk_1".to_string())]
    );

    // AWS : les clés, pas une session SSO.
    let aws: Value = serde_json::from_str(&guivault_cli::aws_credential_process(&opened, "Prod").unwrap()).unwrap();
    assert_eq!(
        aws,
        json!({ "Version": 1, "AccessKeyId": "AKIA1", "SecretAccessKey": "wJal1" })
    );
    assert!(guivault_cli::aws_credential_process(&opened, "SSO").is_err());

    // Git : l'hôte (et son port), le protocole, l'utilisateur.
    let git = |input: &str| guivault_cli::git_credential(&opened, input);
    assert_eq!(
        git("protocol=https\nhost=github.com\n\n").unwrap(),
        "username=alice\npassword=gh-pass\n"
    );
    assert_eq!(
        git("protocol=https\nhost=gitlab.corp.example:8443\n").unwrap(),
        "username=bob\npassword=gl-pass\n"
    );
    assert!(git("protocol=https\nhost=github.com\nusername=carol\n").is_none());
    assert!(git("protocol=https\nhost=example.org\n").is_none());
    assert_eq!(
        git("protocol=https\nhost=mirror.example\n").unwrap(),
        "username=alice\npassword=pré-gh-pass\n"
    );

    // Le binaire lui-même.
    let gv = |args: &[&str], envs: &[(&str, &str)]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .env("GV_HOME", &dir)
            .env("GUIVAULT_SESSION", &key)
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    assert_eq!(gv(&["get", "gv://Personnel/GitHub/password", "-n"], &[]).1, "gh-pass");

    // Complétion : les noms avec la session, rien sans (ni invite, ni erreur).
    let (ok, names, _) = gv(&["__complete", "items"], &[]);
    assert!(
        ok && names.lines().any(|l| l == "GitLab interne") && names.lines().any(|l| l == "GitHub"),
        "{names}"
    );
    assert_eq!(gv(&["__complete", "vaults"], &[]).1, "Personnel\n");
    let (ok, names, err) = gv(&["__complete", "items"], &[("GUIVAULT_SESSION", "")]);
    assert!(ok && names.is_empty() && err.is_empty(), "{names}{err}");
    for shell in ["bash", "zsh", "fish"] {
        let (ok, script, _) = gv(&["completion", shell], &[]);
        assert!(ok && script.contains("gv __complete"), "{shell}");
    }
    assert!(!gv(&["completion", "tcsh"], &[]).0);

    // `gv ssh` : ssh (ici un faux, qui pose les questions d'OpenSSH à son
    // askpass) reçoit le code 2FA et le mot de passe de l'hôte.
    let fake_ssh = dir.join("fake-ssh");
    std::fs::write(
        &fake_ssh,
        "#!/bin/sh\n\"$SSH_ASKPASS\" \"(alice@github.com) Verification code: \" || exit 9\n\
         \"$SSH_ASKPASS\" \"bob@gitlab.corp.example's password: \" || exit 9\n\
         echo \"args=$*|$SSH_ASKPASS_REQUIRE\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (ok, out, err) = gv(
            &["ssh", "-p", "22", "alice@github.com"],
            &[("GV_SSH", fake_ssh.to_str().unwrap())],
        );
        assert!(ok, "{err}");
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].len() == 6 && lines[0].chars().all(|c| c.is_ascii_digit()),
            "{out}"
        );
        assert_eq!(lines[1..], ["gl-pass", "args=-p 22 alice@github.com|force"]);
        assert!(
            err.contains("code 2FA de « GitHub »") && err.contains("mot de passe de « GitLab interne »"),
            "{err}"
        );
    }
    let (ok, out, err) = gv(
        &["run", "--", "sh", "-c", "printf '%s|%s' \"$DB\" \"$PLAIN\""],
        &[("DB", "gv://Stripe"), ("PLAIN", "x")],
    );
    assert!(ok, "{err}");
    assert_eq!(out, "sk_1|x");
    let (ok, _, err) = gv(&["get", "Doublon"], &[]);
    assert!(!ok && err.contains("précisez par l'id"), "{err}");

    // Déverrouiller : mauvais mot de passe refusé ; une nouvelle session rend
    // l'ancienne clé caduque.
    assert!(guivault_cli::unlock(&home, &Fixed("wrong")).is_err());
    let key2 = guivault_cli::unlock(&home, &Fixed(pw)).unwrap();
    assert!(guivault_cli::unlocked(&home, Some(&key), None).is_err());
    assert!(guivault_cli::unlocked(&home, Some(&key2), None).is_ok());

    // Jeton d'accès expiré : rafraîchi, et le nouveau jeton gardé.
    let mut account = home.account().unwrap().unwrap();
    account.tokens.access_expires_at = chrono::Utc::now() - chrono::Duration::minutes(1);
    home.save_account(&account).unwrap();
    let before = account.tokens.refresh_token.clone();
    guivault_cli::sync(&home, &mut account).unwrap();
    let stored = home.account().unwrap().unwrap();
    assert_ne!(stored.tokens.refresh_token, before);
    guivault_cli::sync(&home, &mut account.clone()).unwrap();

    // Paramètres épinglés : un prelogin plus faible que la dernière fois est
    // refusé avant d'envoyer quoi que ce soit.
    let mut pinned = home.account().unwrap().unwrap();
    pinned.kdf.m_cost *= 2;
    home.save_account(&pinned).unwrap();
    let err = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap_err();
    assert!(err.to_string().contains("plus faible"), "{err}");
    pinned.kdf.m_cost /= 2;
    home.save_account(&pinned).unwrap();

    // Serveur arrêté : le cache (vieilli) sert, avec un avertissement.
    server.stop();
    let mut cache = home.cache().unwrap().unwrap();
    cache.synced_at = Some(chrono::Utc::now() - chrono::Duration::hours(1));
    home.save_cache(&cache).unwrap();
    let mut account = home.account().unwrap().unwrap();
    let (cache, warning) = guivault_cli::cache(&home, &mut account).unwrap();
    assert!(warning.is_some_and(|w| w.contains("cache")));
    let (_, unlocked) = guivault_cli::unlocked(&home, Some(&key2), None).unwrap();
    let opened = vault::open(&unlocked, &cache);
    assert_eq!(
        guivault_cli::resolve(&opened, &guivault_cli::parse_ref("gv://GitHub").unwrap()).unwrap(),
        "gh-pass"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gv_checks_vault_manifests() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-test-{}", Uuid::new_v4().simple()));
    let home = Home(dir.clone());
    let (email, pw) = ("bob@t.io", "cli master password");
    let (key, vid, token) = seed(&server, email, pw);

    // Le manifeste, comme l'interface web l'écrit : créé (base 0), réécrit.
    let write_manifest = |base: i64| write_manifest(&server, &token, &key, vid, base);
    let first = write_manifest(0);

    let session = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap();
    let (mut account, unlocked) = guivault_cli::unlocked(&home, Some(&session), None).unwrap();
    let open = |account: &mut guivault_cli::store::Account| {
        let cache = guivault_cli::sync(&home, account).unwrap();
        guivault_cli::open(&home, account, &unlocked, &cache).unwrap()
    };
    let seen = || home.manifest_counters(&server.root).unwrap().get(&vid).copied();

    // Un serveur fidèle : rien à dire, le compteur retenu.
    let opened = open(&mut account);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
    assert_eq!(seen(), Some(1));
    write_manifest(1);
    assert!(open(&mut account).problems.is_empty());
    assert_eq!(seen(), Some(2));

    // Il ressert l'ancien manifeste : vu, et le compteur ne recule pas.
    server.sql(
        &format!("UPDATE vaults SET manifest = $1, manifest_revision = 1, revision = revision + 1 WHERE id = '{vid}'"),
        Some(first),
    );
    let opened = open(&mut account);
    assert_eq!(
        opened.problems,
        vec![(vid, gc::ManifestProblem::Rollback { counter: 1, seen: 2 })]
    );
    assert!(
        opened.warnings.iter().any(|w| w.contains("gv sync --accept")),
        "{:?}",
        opened.warnings
    );
    assert_eq!(seen(), Some(2));
    // Une restauration connue : on en prend acte.
    let cache = home.cache().unwrap().unwrap();
    guivault_cli::accept_manifests(&home, &account, &cache).unwrap();
    assert_eq!(seen(), Some(1));
    assert!(open(&mut account).problems.is_empty());

    // Une ancienne version de GitHub rejouée, Stripe retenu.
    let id_of = |name: &str| opened.entries.iter().find(|e| e.name == name).unwrap().id;
    let (github, stripe) = (id_of("GitHub"), id_of("Stripe"));
    let old = json!({ "kind": "login", "login": { "id": github, "name": "GitHub", "password": "old-pass" } });
    let replayed = gc::seal_item(
        &key,
        &vid.to_string(),
        &github.to_string(),
        "login",
        old.to_string().as_bytes(),
    )
    .unwrap();
    server.sql(
        &format!("UPDATE items SET ciphertext = $1 WHERE id = '{github}'"),
        Some(replayed),
    );
    server.sql(&format!("DELETE FROM items WHERE id = '{stripe}'"), None);
    server.sql(
        &format!("UPDATE vaults SET revision = revision + 1 WHERE id = '{vid}'"),
        None,
    );
    let opened = open(&mut account);
    assert_eq!(
        opened.problems,
        vec![
            (
                vid,
                gc::ManifestProblem::Altered {
                    item_id: github.to_string()
                }
            ),
            (
                vid,
                gc::ManifestProblem::Withheld {
                    item_id: stripe.to_string()
                }
            ),
        ]
    );
    assert!(
        opened
            .warnings
            .iter()
            .any(|w| w.contains("« GitHub » n'est pas la version annoncée")),
        "{:?}",
        opened.warnings
    );
    // `gv` lit quand même (il ne fait que lire), et le dit.
    assert_eq!(
        guivault_cli::resolve(
            &opened,
            &guivault_cli::parse_ref("gv://Personnel/GitHub/password").unwrap()
        )
        .unwrap(),
        "old-pass"
    );

    // Le binaire : le secret sur la sortie, l'alerte sur la sortie d'erreur ;
    // `--accept` ne fait pas taire un écart d'élément.
    let gv = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .env("GV_HOME", &dir)
            .env("GUIVAULT_SESSION", &session)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (ok, out, err) = gv(&["get", "gv://Personnel/GitHub/password", "-n"]);
    assert!(ok, "{err}");
    assert_eq!(out, "old-pass");
    assert!(err.contains("manifeste"), "{err}");
    let (ok, _, err) = gv(&["sync", "--accept"]);
    assert!(ok, "{err}");
    let (_, _, err) = gv(&["get", "gv://Personnel/GitHub/password"]);
    assert!(err.contains("« GitHub » n'est pas la version annoncée"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// Une pièce jointe envoyée comme l'interface web l'envoie, puis rattachée à
/// l'item (`docs/PIECES-JOINTES.md`). Rend sa description.
fn attach(server: &Server, token: &str, vid: Uuid, item: Uuid, name: &str, data: &[u8]) -> Value {
    let http = reqwest::blocking::Client::new();
    let key = gc::SymmetricKey::random();
    let id = Uuid::new_v4();
    let chunks = gc::seal_attachment(&key, &id.to_string(), data).unwrap();
    let size: usize = chunks.iter().map(Vec::len).sum();
    let res = http
        .post(server.api(&format!("/vaults/{vid}/attachments")))
        .bearer_auth(token)
        .json(&CreateAttachmentRequest {
            id,
            item_id: item,
            size: size as i64,
            chunks: chunks.len() as i32,
        })
        .send()
        .unwrap();
    assert_eq!(res.status(), 201);
    for (i, c) in chunks.iter().enumerate() {
        let res = http
            .put(server.api(&format!("/vaults/{vid}/attachments/{id}/chunks/{i}")))
            .bearer_auth(token)
            .body(c.clone())
            .send()
            .unwrap();
        assert_eq!(res.status(), 204);
    }
    let res = http
        .post(server.api(&format!("/vaults/{vid}/attachments/{id}/complete")))
        .bearer_auth(token)
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    use base64::Engine;
    json!({ "id": id, "name": name, "size": data.len(), "key": base64::engine::general_purpose::STANDARD.encode(key.as_bytes()) })
}

#[test]
fn gv_downloads_attachments() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-test-{}", Uuid::new_v4().simple()));
    let home = Home(dir.clone());
    let (email, pw) = ("carol@t.io", "cli master password");
    let (key, vid, token) = seed(&server, email, pw);
    let http = reqwest::blocking::Client::new();

    // Une note, puis deux fichiers qu'on lui rattache (1,5 Mio : deux morceaux).
    let note = Uuid::new_v4();
    let put = |body: Value, base: Option<i64>| -> Item {
        let ct = gc::seal_item(
            &key,
            &vid.to_string(),
            &note.to_string(),
            "note",
            body.to_string().as_bytes(),
        )
        .unwrap();
        let res = http
            .put(server.api(&format!("/vaults/{vid}/items/{note}")))
            .bearer_auth(&token)
            .json(&PutItemRequest {
                item_type: "note".into(),
                ciphertext: ct,
                base_revision: base,
                manifest: None,
            })
            .send()
            .unwrap();
        assert!(res.status().is_success());
        res.json().unwrap()
    };
    let first = put(
        json!({ "kind": "note", "note": { "id": note, "name": "Contrat", "content": "voir le scan" } }),
        None,
    );
    let scan: Vec<u8> = (0..3 * 512 * 1024).map(|i| (i % 253) as u8).collect();
    let codes = b"1234-5678\n".to_vec();
    let a1 = attach(&server, &token, vid, note, "scan.pdf", &scan);
    let a2 = attach(&server, &token, vid, note, "codes.txt", &codes);
    put(
        json!({ "kind": "note", "note": { "id": note, "name": "Contrat", "content": "voir le scan", "attachments": [a1, a2] } }),
        Some(first.revision),
    );

    // La bibliothèque : trouver, désigner, télécharger.
    let session = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap();
    let (mut account, unlocked) = guivault_cli::unlocked(&home, Some(&session), None).unwrap();
    let (cache, _) = guivault_cli::cache(&home, &mut account).unwrap();
    let opened = vault::open(&unlocked, &cache);
    let entry = opened.find(None, "Contrat").unwrap();
    let list = guivault_cli::attachments(entry);
    assert_eq!(
        list.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        ["scan.pdf", "codes.txt"]
    );
    let err = guivault_cli::find_attachment(entry, None).unwrap_err().to_string();
    assert!(err.contains("précisez laquelle"), "{err}");
    assert!(guivault_cli::find_attachment(entry, Some("absent.pdf")).is_err());
    let scan_ref = guivault_cli::find_attachment(entry, Some("SCAN.PDF")).unwrap();
    let got = guivault_cli::download_attachment(&home, &mut account, vid, &scan_ref).unwrap();
    assert_eq!(got, scan);
    // Une clé qui n'est pas la sienne : le morceau ne s'ouvre pas.
    let mut forged = scan_ref.clone();
    use base64::Engine;
    forged.key = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
    let err = guivault_cli::download_attachment(&home, &mut account, vid, &forged)
        .unwrap_err()
        .to_string();
    assert!(err.contains("ne s'ouvre pas"), "{err}");

    // Le binaire : la liste, un fichier à son nom (jamais par-dessus), la sortie.
    let work = dir.join("out");
    std::fs::create_dir_all(&work).unwrap();
    let gv = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .current_dir(&work)
            .env("GV_HOME", &dir)
            .env("GUIVAULT_SESSION", &session)
            .output()
            .unwrap();
        (
            out.status.success(),
            out.stdout,
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (ok, out, err) = gv(&["attachment", "list", "Contrat"]);
    assert!(ok, "{err}");
    let listing = String::from_utf8(out).unwrap();
    assert!(
        listing.contains("scan.pdf\t1572864") && listing.contains("codes.txt\t10"),
        "{listing}"
    );
    let (ok, _, err) = gv(&["attachment", "get", "Contrat", "scan.pdf"]);
    assert!(ok, "{err}");
    assert_eq!(std::fs::read(work.join("scan.pdf")).unwrap(), scan);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(work.join("scan.pdf")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let (ok, _, err) = gv(&["attachment", "get", "Contrat", "scan.pdf"]);
    assert!(!ok && err.contains("existe déjà"), "{err}");
    let (ok, out, err) = gv(&["attachment", "get", "gv://Personnel/Contrat/codes.txt", "-o", "-"]);
    assert!(ok, "{err}");
    assert_eq!(out, codes);
    let (ok, _, err) = gv(&["attachment", "get", "Contrat"]);
    assert!(!ok && err.contains("précisez laquelle"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// `gv recover` : ce qu'on récupère d'une sauvegarde du serveur une fois le
/// serveur éteint et sa base effacée, d'un coffre local, d'un export — avec
/// le seul mot de passe.
#[test]
fn gv_recovers_without_a_server() {
    use guivault_cli::recover;
    let Some(server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-recover-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let (email, pw) = ("dora@t.io", "cli master password");
    let (key, vid, token) = seed(&server, email, pw);
    // Un autre compte sur le même serveur : la sauvegarde le contient aussi.
    seed(&server, "eve@t.io", "un autre mot de passe");

    // Une note avec une pièce jointe de deux morceaux.
    let http = reqwest::blocking::Client::new();
    let note = Uuid::new_v4();
    let put = |body: Value, base: Option<i64>| -> Item {
        let ct = gc::seal_item(
            &key,
            &vid.to_string(),
            &note.to_string(),
            "note",
            body.to_string().as_bytes(),
        )
        .unwrap();
        let res = http
            .put(server.api(&format!("/vaults/{vid}/items/{note}")))
            .bearer_auth(&token)
            .json(&PutItemRequest {
                item_type: "note".into(),
                ciphertext: ct,
                base_revision: base,
                manifest: None,
            })
            .send()
            .unwrap();
        assert!(res.status().is_success());
        res.json().unwrap()
    };
    let first = put(
        json!({ "kind": "note", "note": { "id": note, "name": "Contrat" } }),
        None,
    );
    let scan: Vec<u8> = (0..3 * 512 * 1024).map(|i| (i % 251) as u8).collect();
    let a = attach(&server, &token, vid, note, "scan/1.pdf", &scan);
    put(
        json!({ "kind": "note", "note": { "id": note, "name": "Contrat", "content": "voir le scan", "attachments": [a] } }),
        Some(first.revision),
    );

    // La sauvegarde, puis plus de serveur ni de base.
    let backup = dir.join("guivault-test.jsonl.gz");
    let mut url = url::Url::parse(&server.admin_url).unwrap();
    url.set_path(&server.db_name);
    server.rt.block_on(async {
        let pool = sqlx::PgPool::connect(url.as_str()).await.unwrap();
        guivault_server::backup::create_file(&pool, &backup).await.unwrap();
    });
    drop(server);

    assert_eq!(
        recover::Source::detect(&backup).unwrap(),
        recover::Source::Backup(backup.clone())
    );
    let err = recover::from_backup(&backup, email, "pas le bon")
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("mot de passe incorrect"), "{err}");
    let err = recover::from_backup(&backup, "nobody@t.io", pw)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("aucun compte"), "{err}");
    let rec = recover::from_backup(&backup, "DORA@t.io", pw).unwrap();
    assert!(rec.warnings.is_empty(), "{:?}", rec.warnings);
    assert_eq!(rec.vaults.len(), 1, "seulement les vaults de ce compte");
    assert_eq!(rec.vaults[0].name, "Personnel");
    assert_eq!(rec.item_count(), 10);
    assert_eq!(rec.vaults[0].files.len(), 1);
    assert_eq!(rec.vaults[0].files[0].data, scan);

    // Le dossier : un export réimportable, la pièce jointe à côté.
    let out = dir.join("sortie");
    recover::write(&rec, &out).unwrap();
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(out.join("Personnel.json")).unwrap()).unwrap();
    assert_eq!(doc["format"], "guivault-export");
    let items = doc["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["login"]["password"] == "gh-pass"));
    let contrat = items.iter().find(|i| i["note"]["name"] == "Contrat").unwrap();
    assert!(
        contrat["note"].get("attachments").is_none(),
        "pas de clé de fichier dans l'export"
    );
    assert_eq!(
        std::fs::read(out.join("Personnel").join("Contrat").join("scan_1.pdf")).unwrap(),
        scan
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&out), 0o700);
        assert_eq!(mode(&out.join("Personnel.json")), 0o600);
    }
    assert!(
        recover::write(&rec, &out).is_err(),
        "jamais par-dessus un dossier rempli"
    );

    // Le binaire, mot de passe sur l'entrée standard.
    let gv = |args: &[&str], stdin: &str| {
        use std::io::Write;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .current_dir(&dir)
            .env("GV_HOME", dir.join("home"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let backup_arg = backup.to_str().unwrap();
    let (ok, err) = gv(&["recover", backup_arg, "--password-stdin"], &format!("{pw}\n"));
    assert!(!ok && err.contains("--email"), "{err}");
    let (ok, err) = gv(
        &[
            "recover",
            backup_arg,
            "--email",
            email,
            "--password-stdin",
            "--out",
            "cli",
        ],
        &format!("{pw}\n"),
    );
    assert!(ok, "{err}");
    assert!(err.contains("10 élément(s), 1 pièce(s) jointe(s)"), "{err}");
    assert!(dir.join("cli").join("Personnel.json").is_file());

    // Un export en clair se relit sans mot de passe ; un export chiffré
    // (tel que l'interface l'écrit) avec le sien.
    let (ok, err) = gv(&["recover", "cli/Personnel.json", "--out", "relu"], "");
    assert!(ok, "{err}");
    let salt = gc::random_salt();
    let kdf = gc::KdfParams {
        m_cost: 19_456,
        t_cost: 2,
        p_cost: 1,
    };
    let export_key = gc::export_key("mot de passe d'export", &salt, kdf).unwrap();
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let encrypted = json!({
        "format": "guivault-export-encrypted", "version": 1, "kdf": kdf, "kdf_salt": b64(&salt),
        "blob": b64(&gc::seal(&export_key, doc.to_string().as_bytes(), gc::AAD_EXPORT).unwrap()),
    });
    let export_path = dir.join("export.json");
    std::fs::write(&export_path, encrypted.to_string()).unwrap();
    assert!(recover::from_export(&export_path, Some("faux")).is_err());
    let rec = recover::from_export(&export_path, Some("mot de passe d'export")).unwrap();
    assert_eq!(rec.item_count(), 10);

    // Un coffre local : le même contenu, dans un dossier.
    let coffre = dir.join("coffre");
    let (material, account) = gc::create_account("coffre pw").unwrap();
    let lvid = Uuid::new_v4();
    let lkey = gc::SymmetricKey::random();
    let store = guivault_local::LocalVault::create(
        &coffre,
        guivault_local::NewCoffre {
            account: guivault_local::LocalAccount::from(&material),
            personal: CreateVaultRequest {
                id: lvid,
                name_enc: gc::seal_vault_name(&lkey, &lvid.to_string(), "Maison").unwrap(),
                wrapped_vault_key: gc::wrap_vault_key(
                    &account.keypair,
                    &account.keypair.public,
                    &lvid.to_string(),
                    &lkey,
                )
                .unwrap(),
            },
        },
    )
    .unwrap();
    let item = Uuid::new_v4();
    let put_local = |body: Value, base: Option<i64>| -> Item {
        let ct = gc::seal_item(
            &lkey,
            &lvid.to_string(),
            &item.to_string(),
            "login",
            body.to_string().as_bytes(),
        )
        .unwrap();
        let req = PutItemRequest {
            item_type: "login".into(),
            ciphertext: ct,
            base_revision: base,
            manifest: None,
        };
        store.put_item(lvid, item, req).unwrap().0
    };
    let first = put_local(
        json!({ "kind": "login", "login": { "id": item, "name": "Wi-Fi" } }),
        None,
    );
    let att_key = gc::SymmetricKey::random();
    let att = Uuid::new_v4();
    let chunks = gc::seal_attachment(&att_key, &att.to_string(), b"le fichier").unwrap();
    let req = CreateAttachmentRequest {
        id: att,
        item_id: item,
        size: chunks.iter().map(Vec::len).sum::<usize>() as i64,
        chunks: chunks.len() as i32,
    };
    store.create_attachment(lvid, req).unwrap();
    store.put_chunk(lvid, att, 0, &chunks[0]).unwrap();
    store.complete_attachment(lvid, att).unwrap();
    put_local(
        json!({ "kind": "login", "login": { "id": item, "name": "Wi-Fi", "password": "wifi-pass",
            "attachments": [{ "id": att, "name": "box.txt", "size": 10, "key": b64(att_key.as_bytes()) }] } }),
        Some(first.revision),
    );
    assert_eq!(
        recover::Source::detect(&coffre).unwrap(),
        recover::Source::Local(coffre.clone())
    );
    assert!(recover::from_local(&coffre, "faux", None).is_err());
    let rec = recover::from_local(&coffre, "coffre pw", None).unwrap();
    assert_eq!(rec.vaults[0].name, "Maison");
    assert_eq!(rec.vaults[0].items[0]["login"]["password"], "wifi-pass");
    assert_eq!(rec.vaults[0].files[0].data, b"le fichier");

    // Son archive, comme l'exporte l'application Android : le dossier du
    // coffre dans un zip.
    let zip_of = |path: &std::path::Path, extra: Option<&str>| {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let mut stack = vec![coffre.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if !p.ends_with(".lock") {
                    let rel = p.strip_prefix(coffre.parent().unwrap()).unwrap();
                    zip.start_file(rel.to_string_lossy().replace('\\', "/"), opts).unwrap();
                    zip.write_all(&std::fs::read(&p).unwrap()).unwrap();
                }
            }
        }
        if let Some(name) = extra {
            zip.start_file(name, opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    };
    let archive = dir.join("Maison.zip");
    zip_of(&archive, None);
    assert_eq!(
        recover::Source::detect(&archive).unwrap(),
        recover::Source::Archive(archive.clone())
    );
    let rec = recover::from_archive(&archive, "coffre pw", None).unwrap();
    assert_eq!(rec.vaults[0].items[0]["login"]["password"], "wifi-pass");
    assert_eq!(rec.vaults[0].files[0].data, b"le fichier");
    let trapped = dir.join("piege.zip");
    zip_of(&trapped, Some("../../evil.txt"));
    let err = recover::from_archive(&trapped, "coffre pw", None)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("sort de son dossier"), "{err}");

    // Le même coffre, avec un fichier clé : rien sans lui, tout avec.
    let key_file = gc::generate_key_file();
    let rekey = gc::rekey_account_with(&account, "coffre pw", Some(&gc::key_file_key(&key_file).unwrap())).unwrap();
    store
        .change_password(guivault_local::PasswordChange {
            key_file: true,
            ..guivault_local::PasswordChange::from(&rekey)
        })
        .unwrap();
    let err = recover::from_local(&coffre, "coffre pw", None)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("--key-file"), "{err}");
    assert!(recover::from_local(&coffre, "coffre pw", Some(b"un autre fichier")).is_err());
    let rec = recover::from_local(&coffre, "coffre pw", Some(&key_file)).unwrap();
    assert_eq!(rec.vaults[0].items[0]["login"]["password"], "wifi-pass");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gv_writes_a_field() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-test-{}", Uuid::new_v4().simple()));
    let home = Home(dir.clone());
    let (email, pw) = ("carol@t.io", "cli master password");
    let (key, vid, token) = seed(&server, email, pw);
    // Un compte et l'identifiant qui le reprend ; un élément protégé.
    let put =
        |kind: &str, entity_key: &str, entity: Value| put_item(&server, &token, &key, vid, kind, entity_key, entity);
    let ldap = put(
        "account",
        "account",
        json!({ "name": "LDAP", "username": "jdupont", "password": "ldap-1" }),
    );
    put(
        "login",
        "login",
        json!({ "name": "Intranet", "accountId": ldap, "username": "jdupont", "password": "ldap-1" }),
    );
    put(
        "note",
        "note",
        json!({ "name": "Coffre-fort", "content": "combinaison 1", "reprompt": true }),
    );

    let session = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap();
    let (mut account, unlocked) = guivault_cli::unlocked(&home, Some(&session), None).unwrap();
    let cache = guivault_cli::sync(&home, &mut account).unwrap();
    let opened = vault::open(&unlocked, &cache);
    let id_of = |name: &str| opened.entries.iter().find(|e| e.name == name).unwrap().id;
    let (github, stripe) = (id_of("GitHub"), id_of("Stripe"));
    let github_before = cache.items[&vid]
        .items
        .iter()
        .find(|i| i.id == github)
        .unwrap()
        .ciphertext
        .clone();

    // Stripe à lecture restreinte (`docs/DROITS.md`) : scellé sous sa clé
    // propre, enveloppée pour son seul lecteur listé — posé dans la base,
    // plus court qu'un vault partagé.
    let stripe_key = gc::SymmetricKey::random();
    let stripe_payload = opened
        .entries
        .iter()
        .find(|e| e.id == stripe)
        .unwrap()
        .payload
        .to_string();
    let sealed = gc::seal_item(
        &stripe_key,
        &vid.to_string(),
        &stripe.to_string(),
        "api-key",
        stripe_payload.as_bytes(),
    )
    .unwrap();
    server.sql(
        &format!("UPDATE items SET ciphertext = $1 WHERE id = '{stripe}'"),
        Some(sealed),
    );
    server.sql(
        &format!(
            "INSERT INTO item_readers (vault_id, item_id, user_id) VALUES ('{vid}', '{stripe}', '{}')",
            account.user_id
        ),
        None,
    );
    let wrapped = gc::wrap_item_key(
        &unlocked.keypair,
        &unlocked.keypair.public,
        &vid.to_string(),
        &stripe.to_string(),
        &stripe_key,
    )
    .unwrap();
    server.sql(
        &format!(
            "INSERT INTO item_keys (vault_id, item_id, user_id, wrapped_key) VALUES ('{vid}', '{stripe}', '{}', $1)",
            account.user_id
        ),
        Some(wrapped),
    );
    server.sql(
        &format!("UPDATE vaults SET revision = revision + 1 WHERE id = '{vid}'"),
        None,
    );
    // Puis le manifeste, comme l'interface web le donne à tout vault.
    write_manifest(&server, &token, &key, vid, 0);

    let set = |account: &mut guivault_cli::store::Account, r: &str, value: &str, prompt: Option<&dyn Prompt>| {
        guivault_cli::set(
            &home,
            account,
            &unlocked,
            &guivault_cli::parse_ref(r).unwrap(),
            value,
            prompt,
        )
    };
    // Relu comme un autre client : le serveur, le manifeste vérifié.
    let read = |account: &mut guivault_cli::store::Account, r: &str| {
        let cache = guivault_cli::sync(&home, account).unwrap();
        let opened = guivault_cli::open(&home, account, &unlocked, &cache).unwrap();
        assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
        guivault_cli::resolve(&opened, &guivault_cli::parse_ref(r).unwrap()).unwrap()
    };
    // Le contenu d'un item tel que le serveur le sert, déchiffré.
    let served_payload = |id: Uuid| -> Vec<u8> {
        let item: Item = reqwest::blocking::Client::new()
            .get(server.api(&format!("/vaults/{vid}/items/{id}")))
            .bearer_auth(&token)
            .send()
            .unwrap()
            .json()
            .unwrap();
        gc::open_item(
            &key,
            &vid.to_string(),
            &id.to_string(),
            &item.item_type,
            &item.ciphertext,
        )
        .unwrap()
    };
    let served = |id: Uuid| -> Item {
        reqwest::blocking::Client::new()
            .get(server.api(&format!("/vaults/{vid}/items/{id}")))
            .bearer_auth(&token)
            .send()
            .unwrap()
            .json()
            .unwrap()
    };
    let seen = || home.manifest_counters(&server.root).unwrap().get(&vid).copied();
    assert_eq!(read(&mut account, "gv://Personnel/Stripe"), "sk_1");
    assert_eq!(seen(), Some(1));

    // Un mot de passe : écrit, l'ancien dans l'historique, les champs
    // inconnus gardés — relu avec les types des clients (`guivault-items`).
    let out = set(&mut account, "gv://Personnel/GitHub/password", "gh-new", None).unwrap();
    assert!(out.changed);
    assert_eq!((out.item.as_str(), out.vault.as_str()), ("GitHub", "Personnel"));
    assert_eq!(read(&mut account, "gv://Personnel/GitHub/password"), "gh-new");
    assert_eq!(seen(), Some(2), "le manifeste a suivi l'écriture");
    let item = served(github);
    let plain = gc::open_item(&key, &vid.to_string(), &github.to_string(), "login", &item.ciphertext).unwrap();
    let guivault_items::SecretItem::Login { login } = guivault_items::SecretItem::from_json(&plain).unwrap() else {
        panic!("pas un identifiant");
    };
    assert_eq!(login.password, "gh-new");
    assert_eq!(login.username, "alice");
    assert_eq!(login.password_history.len(), 1);
    assert_eq!(login.password_history[0].password, "gh-pass");
    assert_eq!(
        login.base.extra.get("futureField"),
        Some(&json!({ "from": "a newer client" }))
    );
    assert_eq!(login.base.fields.as_ref().unwrap()[0].value, "rc-1");
    // La même valeur : rien n'est écrit.
    assert!(
        !set(&mut account, "gv://Personnel/GitHub/password", "gh-new", None)
            .unwrap()
            .changed
    );
    assert_eq!(served(github).revision, item.revision);

    // Un élément restreint reste scellé sous sa clé propre.
    set(&mut account, "gv://Personnel/Stripe", "sk_2", None).unwrap();
    assert_eq!(read(&mut account, "gv://Personnel/Stripe"), "sk_2");
    let ct = served(stripe).ciphertext;
    assert!(gc::open_item(&key, &vid.to_string(), &stripe.to_string(), "api-key", &ct).is_err());
    assert!(gc::open_item(&stripe_key, &vid.to_string(), &stripe.to_string(), "api-key", &ct).is_ok());

    // La copie d'un compte ne s'écrit pas ; le compte, si, et ses copies suivent.
    let err = set(&mut account, "gv://Personnel/Intranet/password", "x", None).unwrap_err();
    assert!(err.to_string().contains("reprend un compte"), "{err}");
    let out = set(&mut account, "gv://Personnel/LDAP/password", "ldap-2", None).unwrap();
    assert_eq!(out.copies, 1, "{:?}", out.warnings);
    assert_eq!(read(&mut account, "gv://Personnel/Intranet/password"), "ldap-2");

    // Un élément protégé redemande le mot de passe maître.
    let err = set(&mut account, "gv://Personnel/Coffre-fort", "combinaison 2", None).unwrap_err();
    assert!(err.to_string().contains("protégé"), "{err}");
    let err = set(
        &mut account,
        "gv://Personnel/Coffre-fort",
        "combinaison 2",
        Some(&Fixed("wrong")),
    )
    .unwrap_err();
    assert!(err.to_string().contains("incorrect"), "{err}");
    set(
        &mut account,
        "gv://Personnel/Coffre-fort",
        "combinaison 2",
        Some(&Fixed(pw)),
    )
    .unwrap();
    assert_eq!(read(&mut account, "gv://Personnel/Coffre-fort"), "combinaison 2");

    // Ce qui ne s'écrit pas.
    for (r, v) in [
        ("gv://Personnel/GitHub/nope", "x"),
        ("gv://Personnel/GitHub/id", "x"),
        ("gv://Personnel/GitHub/password", ""),
        ("gv://Personnel/GitHub/totp", "pas un secret !"),
    ] {
        assert!(set(&mut account, r, v, None).is_err(), "{r} = {v:?}");
    }
    // Un lecteur n'écrit pas.
    server.sql(
        &format!("UPDATE vault_members SET role = 'reader' WHERE vault_id = '{vid}'"),
        None,
    );
    let err = set(&mut account, "gv://Personnel/GitHub/password", "x", None).unwrap_err();
    assert!(err.to_string().contains("lecture seule"), "{err}");
    server.sql(
        &format!("UPDATE vault_members SET role = 'owner' WHERE vault_id = '{vid}'"),
        None,
    );

    // Le binaire : la valeur sur l'entrée standard, jamais en argument par
    // défaut ; un élément protégé sans terminal est refusé.
    let gv = |args: &[&str], stdin: &str| {
        use std::io::Write as _;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .env("GV_HOME", &dir)
            .env("GUIVAULT_SESSION", &session)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (ok, _, err) = gv(&["set", "gv://Personnel/Stripe/key-id"], "pk_2\n");
    assert!(ok && err.contains("modifié"), "{err}");
    assert_eq!(gv(&["get", "gv://Personnel/Stripe/key-id", "-n"], "").1, "pk_2");
    let (ok, _, err) = gv(&["set", "Stripe", "key-id", "--value", "pk_3"], "");
    assert!(ok && err.contains("historique du shell"), "{err}");
    assert_eq!(gv(&["get", "Stripe", "key-id", "-n"], "").1, "pk_3");
    let (ok, _, err) = gv(&["set", "gv://Personnel/Coffre-fort"], "combinaison 3");
    assert!(!ok && err.contains("terminal"), "{err}");
    let (ok, _, err) = gv(&["set", "gv://Personnel/Stripe/key-id"], "");
    assert!(!ok && err.contains("vide"), "{err}");
    // Générée : tirée au hasard, jamais affichée, relue par `gv get`.
    let (ok, out, err) = gv(&["set", "Stripe", "--generate", "--length", "32", "--no-symbols"], "");
    assert!(ok && err.contains("32 caractères") && out.is_empty(), "{err}");
    let secret = gv(&["get", "Stripe", "-n"], "").1;
    assert!(
        secret.len() == 32 && secret.chars().all(|c| c.is_ascii_alphanumeric()),
        "{secret}"
    );
    assert!(!err.contains(&secret));
    let (ok, _, err) = gv(&["set", "Stripe", "--generate", "--value", "x"], "");
    assert!(!ok && err.contains("pas les deux"), "{err}");
    let (ok, _, err) = gv(&["set", "Stripe", "--length", "12"], "x");
    assert!(!ok && err.contains("--generate"), "{err}");

    // Créer : le secret tiré au hasard, lu sur l'entrée standard ou absent ;
    // l'id sur la sortie ; le manifeste suit (aucun écart à la relecture).
    let (ok, out, err) = gv(
        &[
            "create",
            "login",
            "Nouveau",
            "username=dan",
            "uri=https://new.example",
            "--generate",
        ],
        "",
    );
    assert!(ok && err.contains("créé dans « Personnel »"), "{err}");
    let new_id: Uuid = out.trim().parse().unwrap();
    assert_eq!(gv(&["get", &new_id.to_string(), "username", "-n"], "").1, "dan");
    assert_eq!(gv(&["get", "Nouveau", "-n"], "").1.len(), 20);
    let login: guivault_items::SecretItem = guivault_items::SecretItem::from_json(&served_payload(new_id)).unwrap();
    assert_eq!(login.name(), "Nouveau");
    let (ok, _, err) = gv(
        &["create", "note", "Mémo", "--vault", "personnel"],
        "ligne 1\nligne 2\n",
    );
    assert!(ok, "{err}");
    let (ok, got, err) = gv(&["get", "Mémo"], "");
    assert!(
        ok && got == "ligne 1\nligne 2\n" && !err.contains("manifeste"),
        "{got}{err}"
    );
    let (ok, _, err) = gv(&["create", "aws", "Prod 2", "access-key-id=AKIA2"], "wJal2");
    assert!(ok, "{err}");
    let (ok, got, err) = gv(&["aws", "credential-process", "Prod 2"], "");
    assert!(ok && got.contains("\"SecretAccessKey\":\"wJal2\""), "{got}{err}");
    let (ok, _, err) = gv(&["create", "identity", "Moi", "email=moi@t.io", "first-name=Dan"], "");
    assert!(ok, "{err}");
    assert_eq!(gv(&["get", "Moi", "-n"], "").1, "moi@t.io");
    let (ok, _, err) = gv(&["create", "widget", "x"], "");
    assert!(!ok && err.contains("type « widget » inconnu"), "{err}");
    let (ok, _, err) = gv(&["create", "login", "Mauvais", "couleur=bleu"], "");
    assert!(!ok && err.contains("couleur"), "{err}");
    let (ok, _, err) = gv(&["create", "login", "Visible", "password=p"], "");
    assert!(ok && err.contains("historique du shell"), "{err}");

    // Supprimer : à la corbeille, confirmation exigée sans terminal.
    let (ok, _, err) = gv(&["delete", "Mémo"], "");
    assert!(!ok && err.contains("--yes"), "{err}");
    let (ok, _, err) = gv(&["delete", "gv://Personnel/Mémo", "--yes"], "");
    assert!(ok && err.contains("corbeille"), "{err}");
    let (ok, _, err) = gv(&["get", "Mémo"], "");
    assert!(!ok && err.contains("aucun élément"), "{err}");
    let trash: Vec<Value> = reqwest::blocking::Client::new()
        .get(server.api(&format!("/vaults/{vid}/trash")))
        .bearer_auth(&token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(trash.len(), 1, "{trash:?}");
    let (ok, _, err) = gv(&["get", "Nouveau", "username"], "");
    assert!(ok && !err.contains("manifeste"), "{err}");

    // Un vault en écart (une ancienne version rejouée) : rien n'y est écrit.
    server.sql(
        &format!("UPDATE items SET ciphertext = $1 WHERE id = '{github}'"),
        Some(github_before),
    );
    server.sql(
        &format!("UPDATE vaults SET revision = revision + 1 WHERE id = '{vid}'"),
        None,
    );
    let rev = served(github).revision;
    let err = set(&mut account, "gv://Personnel/GitHub/password", "gh-3", None).unwrap_err();
    assert!(err.to_string().contains("manifeste"), "{err}");
    assert_eq!(served(github).revision, rev);

    let _ = std::fs::remove_dir_all(&dir);
}

/// `gv ssh` contre un vrai sshd à 2FA (mot de passe puis code TOTP, PAM
/// et Google Authenticator), si `GV_TEST_SSHD=hôte:port` le donne : un
/// utilisateur `ops`, mot de passe `ops-pass-123`, secret TOTP
/// `JBSWY3DPEHPK3PXP`. Un conteneur Alpine qui le fait :
/// `openssh-server-pam google-authenticator`, `/etc/pam.d/sshd` =
/// `pam_unix` puis `pam_google_authenticator`, `AuthenticationMethods
/// keyboard-interactive` ; puis
/// `GV_TEST_SSHD=127.0.0.1:2222 cargo test -p guivault-cli -- --ignored`.
#[test]
#[ignore = "demande un sshd à 2FA (GV_TEST_SSHD)"]
fn gv_ssh_against_a_real_server() {
    let Ok(target) = std::env::var("GV_TEST_SSHD") else {
        return;
    };
    let (host, port) = target.rsplit_once(':').expect("hôte:port");
    let Some(server) = Server::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("gv-test-{}", Uuid::new_v4().simple()));
    let home = Home(dir.clone());
    let (email, pw) = ("sam@t.io", "cli master password");
    let (key, vid, token) = seed(&server, email, pw);
    put_item(
        &server,
        &token,
        &key,
        vid,
        "login",
        "login",
        json!({ "name": "Bastion", "username": "ops", "password": "ops-pass-123",
            "uris": [{ "uri": format!("ssh://{host}") }], "totp": "JBSWY3DPEHPK3PXP" }),
    );
    let session = guivault_cli::login(&home, &server.root, email, "test", &Fixed(pw)).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "ssh",
            "-p",
            port,
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
            "-o",
            "LogLevel=ERROR",
            &format!("ops@{host}"),
            "echo connecté en tant que $(whoami)",
        ])
        .env("GV_HOME", &dir)
        .env("GUIVAULT_SESSION", &session)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{stdout}{stderr}");
    assert_eq!(stdout.trim(), "connecté en tant que ops");
    assert!(
        stderr.contains("mot de passe de « Bastion »") && stderr.contains("code 2FA de « Bastion »"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
