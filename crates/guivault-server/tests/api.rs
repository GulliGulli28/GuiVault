//! Tests d'intégration bout en bout : un vrai serveur sur un port libre, une
//! base Postgres jetable, et des clients qui font la vraie cryptographie
//! (`guivault-crypto`) — exactement ce que fera Guiterm.
//!
//! Ils demandent un Postgres joignable via `GUIVAULT_TEST_DATABASE_URL`
//! (défaut : le conteneur de `scripts/test-db.sh`). Sans base, ils sont
//! ignorés avec un message plutôt que d'échouer.
use guivault_crypto as gc;
use guivault_protocol::*;
use guivault_server::config::Config;
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use std::net::SocketAddr;
use std::time::Duration;
use uuid::Uuid;

const DEFAULT_DB: &str = "postgres://guivault:test@localhost:55432/guivault_test";

struct TestServer {
    base: String,
    /// La configuration du serveur lancé (pour ses tâches de fond).
    config: Config,
    db_name: String,
    admin_url: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl TestServer {
    async fn start(registration: RegistrationMode) -> Option<TestServer> {
        Self::start_with(registration, |_| {}).await
    }

    async fn start_with(registration: RegistrationMode, tweak: impl FnOnce(&mut Config)) -> Option<TestServer> {
        let admin_url = std::env::var("GUIVAULT_TEST_DATABASE_URL").unwrap_or_else(|_| DEFAULT_DB.into());
        let admin = match sqlx::PgPool::connect(&admin_url).await {
            Ok(p) => p,
            Err(e) => {
                eprintln!("⚠ pas de Postgres de test ({admin_url}) : {e} — test ignoré");
                return None;
            }
        };
        let db_name = format!("guivault_t_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {db_name}"))
            .execute(&admin)
            .await
            .unwrap();
        let database_url = {
            let mut u = url::Url::parse(&admin_url).unwrap();
            u.set_path(&db_name);
            u.to_string()
        };
        let mut config = Config {
            database_url,
            bind: "127.0.0.1:0".parse().unwrap(),
            registration,
            allowed_emails: vec!["alice@t.io".into()],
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
            max_attachment_bytes: 100 * 1024 * 1024,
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
        tweak(&mut config);
        let kept = config.clone();
        let (addr_tx, addr_rx) = tokio::sync::oneshot::channel::<SocketAddr>();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            guivault_server::serve(config, |a| addr_tx.send(a).unwrap(), async {
                let _ = stop_rx.await;
            })
            .await
            .unwrap();
        });
        let addr = addr_rx.await.unwrap();
        Some(TestServer {
            base: format!("http://{addr}/api/v1"),
            config: kept,
            db_name,
            admin_url,
            shutdown: Some(stop_tx),
        })
    }

    /// La base de ce serveur, pour simuler le temps qui passe.
    async fn db(&self) -> sqlx::PgPool {
        let mut u = url::Url::parse(&self.admin_url).unwrap();
        u.set_path(&self.db_name);
        sqlx::PgPool::connect(u.as_str()).await.unwrap()
    }

    fn db_url(&self) -> String {
        let mut u = url::Url::parse(&self.admin_url).unwrap();
        u.set_path(&self.db_name);
        u.to_string()
    }

    /// Une base vide de plus sur le même Postgres (restaurations) : son URL
    /// et son nom, pour `drop_database`.
    async fn fresh_database(&self) -> (String, String) {
        let admin = sqlx::PgPool::connect(&self.admin_url).await.unwrap();
        let name = format!("guivault_t_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut u = url::Url::parse(&self.admin_url).unwrap();
        u.set_path(&name);
        (u.to_string(), name)
    }

    async fn drop_database(&self, name: &str) {
        let admin = sqlx::PgPool::connect(&self.admin_url).await.unwrap();
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .execute(&admin)
            .await;
    }

    async fn stop(mut self) {
        if let Some(s) = self.shutdown.take() {
            let _ = s.send(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(admin) = sqlx::PgPool::connect(&self.admin_url).await {
            let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.db_name))
                .execute(&admin)
                .await;
        }
    }
}

/// Un client « Guiterm » : compte déverrouillé + jetons.
struct User {
    http: Client,
    base: String,
    email: String,
    password: String,
    account: gc::UnlockedAccount,
    tokens: TokenPair,
    profile: UserProfile,
}

macro_rules! status {
    ($resp:expr, $code:expr) => {{
        let r = $resp;
        let st = r.status();
        let body = r.text().await.unwrap();
        assert_eq!(st, $code, "réponse inattendue : {body}");
        body
    }};
}

impl User {
    async fn register(server: &TestServer, email: &str, password: &str) -> User {
        let (material, account) = gc::create_account(password).unwrap();
        let personal_key = gc::SymmetricKey::random();
        let personal_id = Uuid::new_v4();
        let req = RegisterRequest {
            email: email.into(),
            kdf: material.kdf,
            kdf_salt: material.kdf_salt,
            auth_key: material.auth_key,
            protected_user_key: material.protected_user_key,
            public_key: material.public_key,
            protected_private_key: material.protected_private_key,
            personal_vault: CreateVaultRequest {
                id: personal_id,
                name_enc: gc::seal_vault_name(&personal_key, &personal_id.to_string(), "Personnel").unwrap(),
                wrapped_vault_key: gc::wrap_vault_key(
                    &account.keypair,
                    &account.keypair.public,
                    &personal_id.to_string(),
                    &personal_key,
                )
                .unwrap(),
            },
            device_name: Some("test".into()),
        };
        let http = Client::new();
        let body = status!(
            http.post(format!("{}/auth/register", server.base))
                .json(&req)
                .send()
                .await
                .unwrap(),
            StatusCode::CREATED
        );
        let resp: LoginResponse = serde_json::from_str(&body).unwrap();
        User {
            http,
            base: server.base.clone(),
            email: email.into(),
            password: password.into(),
            account,
            tokens: resp.tokens,
            profile: resp.user,
        }
    }

    /// Connexion depuis un « nouvel appareil » : prelogin → dérivation →
    /// login → déverrouillage des blobs renvoyés.
    async fn login(server: &TestServer, email: &str, password: &str) -> Result<User, (StatusCode, String)> {
        let http = Client::new();
        let pre: PreloginResponse = http
            .post(format!("{}/auth/prelogin", server.base))
            .json(&PreloginRequest { email: email.into() })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let lm = gc::prepare_login(password, &pre.kdf_salt, pre.kdf).unwrap();
        let resp = http
            .post(format!("{}/auth/login", server.base))
            .json(&LoginRequest {
                email: email.into(),
                auth_key: lm.auth_key.as_bytes().to_vec(),
                device_name: Some("laptop".into()),
            })
            .send()
            .await
            .unwrap();
        if resp.status() != StatusCode::OK {
            return Err((resp.status(), resp.text().await.unwrap()));
        }
        let resp: LoginResponse = resp.json().await.unwrap();
        let account = gc::unlock_account(&lm.stretched_key, &resp.protected_user_key, &resp.protected_private_key)
            .expect("déverrouillage avec le bon mot de passe");
        Ok(User {
            http,
            base: server.base.clone(),
            email: email.into(),
            password: password.into(),
            account,
            tokens: resp.tokens,
            profile: resp.user,
        })
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.tokens.access_token)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        let body = status!(
            self.req(reqwest::Method::GET, path).send().await.unwrap(),
            StatusCode::OK
        );
        serde_json::from_str(&body).unwrap()
    }

    async fn sync(&self) -> SyncResponse {
        self.get("/sync").await
    }

    fn vault_key(&self, v: &Vault) -> gc::SymmetricKey {
        gc::unwrap_vault_key(&self.account, &v.id.to_string(), &v.wrapped_vault_key)
            .expect("clé de vault ouvrable")
            .key
    }

    async fn create_vault(&self, name: &str) -> (Vault, gc::SymmetricKey) {
        let key = gc::SymmetricKey::random();
        let id = Uuid::new_v4();
        let req = CreateVaultRequest {
            id,
            name_enc: gc::seal_vault_name(&key, &id.to_string(), name).unwrap(),
            wrapped_vault_key: gc::wrap_vault_key(
                &self.account.keypair,
                &self.account.keypair.public,
                &id.to_string(),
                &key,
            )
            .unwrap(),
        };
        let body = status!(
            self.req(reqwest::Method::POST, "/vaults")
                .json(&req)
                .send()
                .await
                .unwrap(),
            StatusCode::CREATED
        );
        (serde_json::from_str(&body).unwrap(), key)
    }

    async fn put_item(
        &self,
        vault_id: Uuid,
        key: &gc::SymmetricKey,
        item_id: Uuid,
        item_type: &str,
        plaintext: &str,
        base_revision: Option<i64>,
    ) -> reqwest::Response {
        let ct = gc::seal_item(
            key,
            &vault_id.to_string(),
            &item_id.to_string(),
            item_type,
            plaintext.as_bytes(),
        )
        .unwrap();
        self.req(reqwest::Method::PUT, &format!("/vaults/{vault_id}/items/{item_id}"))
            .json(&PutItemRequest {
                item_type: item_type.into(),
                ciphertext: ct,
                base_revision,
                manifest: None,
            })
            .send()
            .await
            .unwrap()
    }

    fn open_item(&self, key: &gc::SymmetricKey, item: &Item) -> String {
        let pt = gc::open_item(
            key,
            &item.vault_id.to_string(),
            &item.id.to_string(),
            &item.item_type,
            &item.ciphertext,
        )
        .expect("item déchiffrable");
        String::from_utf8(pt).unwrap()
    }
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[tokio::test]
async fn health_and_registration_mode() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let h: HealthResponse = Client::new()
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h.status, "ok");
    assert_eq!(h.protocol_version, PROTOCOL_VERSION);
    assert_eq!(h.registration, RegistrationMode::Open);
    server.stop().await;
}

#[tokio::test]
async fn web_ui_is_served_at_root_and_api_404_stays_json() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let origin = server.base.trim_end_matches("/api/v1").to_string();
    let client = Client::new();

    // Une route d'API inconnue est une erreur d'API, jamais la page.
    let res = client.get(format!("{origin}/api/v1/nope")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let err: ApiError = res.json().await.unwrap();
    assert_eq!(err.code, "not_found");

    // CORS : une origine quelconque (l'extension de navigateur) peut appeler
    // l'API avec son jeton ; la page, elle, n'en a pas besoin.
    let res = client
        .request(reqwest::Method::OPTIONS, format!("{origin}/api/v1/sync"))
        .header("Origin", "chrome-extension://abcdef")
        .header("Access-Control-Request-Method", "GET")
        .header("Access-Control-Request-Headers", "authorization")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    assert!(
        res.headers()["access-control-allow-headers"]
            .to_str()
            .unwrap()
            .contains("authorization")
    );

    // La racine : la page si le build Vite est embarqué, sinon un texte qui
    // explique comment l'obtenir — les deux cas sont légitimes en test.
    let res = client.get(format!("{origin}/")).send().await.unwrap();
    let ct = res.headers()[reqwest::header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .to_string();
    if guivault_server::web::is_built() {
        assert_eq!(res.status(), StatusCode::OK);
        assert!(ct.starts_with("text/html"), "{ct}");
        assert!(res.headers().contains_key(reqwest::header::CONTENT_SECURITY_POLICY));
        assert_eq!(res.headers()[reqwest::header::CACHE_CONTROL], "no-cache");
        // Un chemin inconnu hors API renvoie aussi la page (routage côté client).
        let res = client.get(format!("{origin}/whatever")).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(
            res.headers()[reqwest::header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
    } else {
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert!(ct.starts_with("text/plain"), "{ct}");
    }
    server.stop().await;
}

#[tokio::test]
async fn security_txt_names_the_operator_then_the_project() {
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.public_url = Some("https://vault.exemple.fr".into());
        c.security_contact = Some("mailto:secu@exemple.fr".into());
    })
    .await
    else {
        return;
    };
    let origin = server.base.trim_end_matches("/api/v1").to_string();
    let res = Client::new()
        .get(format!("{origin}/.well-known/security.txt"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()[reqwest::header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    let body = res.text().await.unwrap();
    let contacts: Vec<&str> = body.lines().filter_map(|l| l.strip_prefix("Contact: ")).collect();
    assert_eq!(
        contacts,
        [
            "mailto:secu@exemple.fr",
            guivault_server::routes::well_known::PROJECT_CONTACT
        ]
    );
    // RFC 9116 : `Expires` obligatoire, dans le futur, à moins d'un an.
    let expires = body.lines().find_map(|l| l.strip_prefix("Expires: ")).unwrap();
    let expires = chrono::DateTime::parse_from_rfc3339(expires).unwrap();
    let left = expires.signed_duration_since(chrono::Utc::now());
    assert!(
        left > chrono::Duration::days(30) && left < chrono::Duration::days(365),
        "{left}"
    );
    assert!(body.contains("Canonical: https://vault.exemple.fr/.well-known/security.txt\n"));
    assert!(body.contains("Policy: https://"));
    server.stop().await;
}

#[tokio::test]
async fn register_login_unlock_and_personal_vault() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "Alice@Example.com", "alice-master-pw").await;
    assert_eq!(alice.profile.email, "alice@example.com", "e-mail normalisé");

    // Nouvel appareil : tout se re-dérive depuis le mot de passe.
    let alice2 = User::login(&server, "alice@example.com", "alice-master-pw")
        .await
        .unwrap();
    assert_eq!(alice2.account.user_key.as_bytes(), alice.account.user_key.as_bytes());

    let sync = alice2.sync().await;
    assert_eq!(sync.vaults.len(), 1);
    let pv = &sync.vaults[0];
    assert_eq!(pv.kind, VaultKind::Personal);
    assert_eq!(pv.role, Role::Owner);
    let key = alice2.vault_key(pv);
    assert_eq!(
        gc::open_vault_name(&key, &pv.id.to_string(), &pv.name_enc).unwrap(),
        "Personnel"
    );

    // Mauvais mot de passe → 401 sans détail, e-mail inconnu → même 401.
    let Err(err) = User::login(&server, "alice@example.com", "wrong").await else {
        panic!("mauvais mot de passe accepté")
    };
    assert_eq!(err.0, StatusCode::UNAUTHORIZED);
    assert!(err.1.contains("invalid_credentials"));
    let Err(err) = User::login(&server, "nobody@example.com", "wrong").await else {
        panic!("compte inexistant accepté")
    };
    assert_eq!(err.0, StatusCode::UNAUTHORIZED);

    // Prelogin d'un inconnu : déterministe (pas d'oracle « le sel change »).
    let http = Client::new();
    let p1: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest {
            email: "ghost@x.io".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p2: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest {
            email: "ghost@x.io".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p1.kdf_salt, p2.kdf_salt);
    assert_eq!(p1.kdf_salt.len(), 16);
    // Les paramètres fictifs passent le plancher des clients : sinon un
    // e-mail inconnu échouerait côté client avant le 401, et se trahirait.
    assert!(p1.kdf.is_sane());

    // Doublon d'e-mail.
    let (m, a) = gc::create_account("x").unwrap();
    let k = gc::SymmetricKey::random();
    let pid = Uuid::new_v4();
    let dup = RegisterRequest {
        email: "ALICE@example.com".into(),
        kdf: m.kdf,
        kdf_salt: m.kdf_salt,
        auth_key: m.auth_key,
        protected_user_key: m.protected_user_key,
        public_key: m.public_key,
        protected_private_key: m.protected_private_key,
        personal_vault: CreateVaultRequest {
            id: pid,
            name_enc: gc::seal_vault_name(&k, &pid.to_string(), "P").unwrap(),
            wrapped_vault_key: gc::wrap_vault_key(&a.keypair, &a.keypair.public, &pid.to_string(), &k).unwrap(),
        },
        device_name: None,
    };
    status!(
        http.post(format!("{}/auth/register", server.base))
            .json(&dup)
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );

    // Sans jeton → 401.
    status!(
        http.get(format!("{}/sync", server.base)).send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    server.stop().await;
}

#[tokio::test]
async fn items_sync_conflicts_and_tombstones() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let sync = alice.sync().await;
    let pv = sync.vaults[0].clone();
    let key = alice.vault_key(&pv);
    assert_eq!(pv.revision, 0);

    let host = Uuid::new_v4();
    let r = alice
        .put_item(pv.id, &key, host, "host", r#"{"host":"db1","user":"root"}"#, None)
        .await;
    let body = status!(r, StatusCode::CREATED);
    let created: Item = serde_json::from_str(&body).unwrap();
    assert_eq!(created.revision, 1);

    // Mise à jour avec la bonne base → OK, révision 2.
    let r = alice
        .put_item(pv.id, &key, host, "host", r#"{"host":"db1","user":"admin"}"#, Some(1))
        .await;
    let body = status!(r, StatusCode::OK);
    let updated: Item = serde_json::from_str(&body).unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(alice.open_item(&key, &updated), r#"{"host":"db1","user":"admin"}"#);

    // Base périmée → 409 avec l'item courant.
    let r = alice.put_item(pv.id, &key, host, "host", "stale", Some(1)).await;
    let body = status!(r, StatusCode::CONFLICT);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["code"], "revision_mismatch");
    assert_eq!(v["current"]["revision"], 2);

    // Créer un id déjà pris (base None) → 409 aussi. Changer de type → 400.
    status!(
        alice.put_item(pv.id, &key, host, "host", "x", None).await,
        StatusCode::CONFLICT
    );
    status!(
        alice.put_item(pv.id, &key, host, "ssh-key", "x", Some(2)).await,
        StatusCode::BAD_REQUEST
    );

    // Deuxième item, puis sync incrémentale depuis la révision 2.
    let key_item = Uuid::new_v4();
    status!(
        alice
            .put_item(pv.id, &key, key_item, "ssh-key", "-----BEGIN…", None)
            .await,
        StatusCode::CREATED
    );
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items?since=2", pv.id)).await;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, key_item);
    assert_eq!(page.revision, 3);

    // Suppression : tombale visible en incrémental, absente en complet.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{host}", pv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items?since=3", pv.id)).await;
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].deleted && page.items[0].ciphertext.is_empty());
    assert_eq!(page.revision, 4);
    let full: ItemsPage = alice.get(&format!("/vaults/{}/items", pv.id)).await;
    assert_eq!(full.items.len(), 1);
    assert_eq!(full.items[0].id, key_item);
    // Supprimer deux fois → 404 et pas de bump.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{host}", pv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    let sync = alice.sync().await;
    assert_eq!(sync.vaults[0].revision, 4);

    // Item trop gros → 413.
    let big = "x".repeat(65 * 1024);
    status!(
        alice.put_item(pv.id, &key, Uuid::new_v4(), "blob", &big, None).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    server.stop().await;
}

#[tokio::test]
async fn shared_vault_invite_existing_user_roles_and_rotation() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-a").await;
    let bob = User::register(&server, "bob@t.io", "pw-b").await;

    let (vault, vkey) = alice.create_vault("Équipe infra").await;
    assert_eq!(vault.kind, VaultKind::Shared);
    assert_eq!(vault.role, Role::Owner);
    let item = Uuid::new_v4();
    status!(
        alice.put_item(vault.id, &vkey, item, "host", "prod-1", None).await,
        StatusCode::CREATED
    );

    // Bob n'a pas accès : 404 (pas 403, pour ne pas confirmer l'existence).
    status!(
        bob.req(reqwest::Method::GET, &format!("/vaults/{}/items", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );

    // Alice cherche Bob, vérifie l'empreinte (hors bande), enveloppe la clé.
    let lookup: UserLookupResponse = alice.get("/users/lookup?email=BOB@t.io").await;
    assert_eq!(lookup.id, bob.profile.id);
    assert_eq!(lookup.fingerprint, gc::fingerprint(&bob.account.keypair.public));
    let bob_pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "bob@t.io".into(),
                role: Role::Reader,
                wrapped_vault_key: Some(
                    gc::wrap_vault_key(&alice.account.keypair, &bob_pk, &vault.id.to_string(), &vkey).unwrap()
                ),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert!(inv.has_key && inv.status == InvitationStatus::Pending);

    // Doublon → 409.
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "bob@t.io".into(),
                role: Role::Reader,
                wrapped_vault_key: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );

    // Bob voit l'invitation dans son sync, accepte, lit l'item.
    let s = bob.sync().await;
    assert_eq!(s.invitations.len(), 1);
    assert_eq!(s.invitations[0].inviter_email, "alice@t.io");
    // Avant d'accepter, Bob ouvre l'enveloppe qui accompagne l'invitation :
    // elle vient bien de la clé d'Alice (dont il vérifiera l'empreinte).
    let envelope = s.invitations[0].wrapped_vault_key.as_deref().expect("enveloppe jointe");
    let opened = gc::unwrap_vault_key(&bob.account, &vault.id.to_string(), envelope).unwrap();
    assert_eq!(opened.sender.as_ref(), Some(&alice.account.keypair.public));
    assert_eq!(opened.key.as_bytes(), vkey.as_bytes());
    let body = status!(
        bob.req(reqwest::Method::POST, &format!("/invitations/{}/accept", inv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert_eq!(inv.status, InvitationStatus::Accepted);
    let s = bob.sync().await;
    let shared = s.vaults.iter().find(|v| v.id == vault.id).expect("Bob est membre");
    assert_eq!(shared.role, Role::Reader);
    let bob_key = bob.vault_key(shared);
    assert_eq!(
        gc::open_vault_name(&bob_key, &shared.id.to_string(), &shared.name_enc).unwrap(),
        "Équipe infra"
    );
    let page: ItemsPage = bob.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(bob.open_item(&bob_key, &page.items[0]), "prod-1");

    // Reader : pas d'écriture, pas de gestion des membres.
    status!(
        bob.put_item(vault.id, &bob_key, Uuid::new_v4(), "host", "x", None)
            .await,
        StatusCode::FORBIDDEN
    );
    status!(
        bob.req(reqwest::Method::GET, &format!("/vaults/{}/invitations", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );

    // Promotion en writer → écriture OK.
    status!(
        alice
            .req(
                reqwest::Method::PATCH,
                &format!("/vaults/{}/members/{}", vault.id, bob.profile.id)
            )
            .json(&UpdateMemberRequest { role: Role::Writer })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let bob_item = Uuid::new_v4();
    status!(
        bob.put_item(vault.id, &bob_key, bob_item, "snippet", "ls -la", None)
            .await,
        StatusCode::CREATED
    );
    // Alice lit ce que Bob a écrit.
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items?since=1", vault.id)).await;
    assert_eq!(alice.open_item(&vkey, &page.items[0]), "ls -la");

    // Le vault personnel ne se partage pas.
    let pv = alice
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.kind == VaultKind::Personal)
        .unwrap();
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", pv.id))
            .json(&CreateInvitationRequest {
                email: "bob@t.io".into(),
                role: Role::Reader,
                wrapped_vault_key: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );

    // Audit du vault : réservé admin+, et Bob (writer) n'y a pas droit.
    status!(
        bob.req(reqwest::Method::GET, &format!("/vaults/{}/audit", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    let audit: Vec<serde_json::Value> = alice.get(&format!("/vaults/{}/audit", vault.id)).await;
    assert!(
        audit
            .iter()
            .any(|e| e["action"] == "member.update" && e["actor_email"] == "alice@t.io")
    );

    // Alice retire Bob et fait tourner la clé.
    status!(
        alice
            .req(
                reqwest::Method::DELETE,
                &format!("/vaults/{}/members/{}", vault.id, bob.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let current = alice
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.id == vault.id)
        .unwrap();
    let all: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    let new_key = gc::SymmetricKey::random();
    let rotated: Vec<RotatedItem> = all
        .items
        .iter()
        .map(|it| {
            let pt = alice.open_item(&vkey, it);
            RotatedItem {
                id: it.id,
                ciphertext: gc::seal_item(
                    &new_key,
                    &vault.id.to_string(),
                    &it.id.to_string(),
                    &it.item_type,
                    pt.as_bytes(),
                )
                .unwrap(),
            }
        })
        .collect();
    let rotate = RotateVaultKeyRequest {
        name_enc: gc::seal_vault_name(&new_key, &vault.id.to_string(), "Équipe infra").unwrap(),
        members: vec![RotatedMemberKey {
            user_id: alice.profile.id,
            wrapped_vault_key: gc::wrap_vault_key(
                &alice.account.keypair,
                &alice.account.keypair.public,
                &vault.id.to_string(),
                &new_key,
            )
            .unwrap(),
        }],
        items: rotated,
        versions: None,
        emergency: None,
        manifest: None,
        groups: None,
        base_revision: current.revision,
    };
    // Un item manquant → refus.
    let mut incomplete = rotate.clone();
    incomplete.items.pop();
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/rotate-key", vault.id))
            .json(&incomplete)
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/rotate-key", vault.id))
            .json(&rotate)
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let after: Vault = serde_json::from_str(&body).unwrap();
    assert_eq!(after.revision, current.revision + 1);
    let k2 = alice.vault_key(&after);
    assert_eq!(k2.as_bytes(), new_key.as_bytes());
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(page.items.len(), 2);
    for it in &page.items {
        assert!(
            gc::open_item(
                &vkey,
                &vault.id.to_string(),
                &it.id.to_string(),
                &it.item_type,
                &it.ciphertext
            )
            .is_err(),
            "l'ancienne clé n'ouvre plus rien"
        );
        alice.open_item(&k2, it);
    }
    // Bob est dehors.
    status!(
        bob.req(reqwest::Method::GET, &format!("/vaults/{}/items", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    assert!(!bob.sync().await.vaults.iter().any(|v| v.id == vault.id));

    // Le propriétaire ne quitte pas, mais peut supprimer.
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/leave", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}", pv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    server.stop().await;
}

#[tokio::test]
async fn invite_only_registration_and_deferred_key() {
    let Some(server) = TestServer::start(RegistrationMode::InviteOnly).await else {
        return;
    };
    let http = Client::new();
    let h: HealthResponse = http
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h.registration, RegistrationMode::InviteOnly);

    // Personne n'est invité : impossible de s'inscrire… sauf les adresses de
    // `GUIVAULT_ALLOWED_EMAILS` (ici alice@t.io), qui amorcent le serveur.
    let (m, a) = gc::create_account("pw-x").unwrap();
    let k = gc::SymmetricKey::random();
    let pid = Uuid::new_v4();
    let req = RegisterRequest {
        email: "stranger@t.io".into(),
        kdf: m.kdf,
        kdf_salt: m.kdf_salt,
        auth_key: m.auth_key,
        protected_user_key: m.protected_user_key,
        public_key: m.public_key,
        protected_private_key: m.protected_private_key,
        personal_vault: CreateVaultRequest {
            id: pid,
            name_enc: gc::seal_vault_name(&k, &pid.to_string(), "P").unwrap(),
            wrapped_vault_key: gc::wrap_vault_key(&a.keypair, &a.keypair.public, &pid.to_string(), &k).unwrap(),
        },
        device_name: None,
    };
    let body = status!(
        http.post(format!("{}/auth/register", server.base))
            .json(&req)
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("invitation_required"));
    User::register(&server, "alice@t.io", "pw-a").await;

    let alice = User::login(&server, "alice@t.io", "pw-a").await.unwrap();
    let (vault, vkey) = alice.create_vault("Ops").await;
    let item = Uuid::new_v4();
    status!(
        alice.put_item(vault.id, &vkey, item, "host", "bastion", None).await,
        StatusCode::CREATED
    );

    // Invitation sans clé (Carol n'existe pas encore). Avec clé → refusé.
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "carol@t.io".into(),
                role: Role::Writer,
                wrapped_vault_key: Some(vec![0u8; 81])
            })
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "carol@t.io".into(),
                role: Role::Writer,
                wrapped_vault_key: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert!(!inv.has_key && inv.invitee_public_key.is_none());

    // Carol peut maintenant s'inscrire (invitée), accepte → awaiting_key.
    let carol = User::register(&server, "carol@t.io", "pw-c").await;
    let s = carol.sync().await;
    assert_eq!(s.invitations.len(), 1);
    let body = status!(
        carol
            .req(reqwest::Method::POST, &format!("/invitations/{}/accept", inv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert_eq!(inv.status, InvitationStatus::AwaitingKey);
    assert!(
        carol.sync().await.vaults.iter().all(|v| v.id != vault.id),
        "pas encore membre"
    );

    // Alice voit l'invitation avec la clé publique de Carol, vérifie
    // l'empreinte, complète → Carol devient membre.
    let list: Vec<Invitation> = alice.get(&format!("/vaults/{}/invitations", vault.id)).await;
    let pending = list.iter().find(|i| i.id == inv.id).unwrap();
    assert_eq!(pending.status, InvitationStatus::AwaitingKey);
    let carol_pk = gc::PublicKey::try_from(pending.invitee_public_key.as_deref().unwrap()).unwrap();
    assert_eq!(
        pending.invitee_fingerprint.as_deref(),
        Some(gc::fingerprint(&carol.account.keypair.public).as_str())
    );
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/invitations/{}/complete", inv.id))
            .json(&CompleteInvitationRequest {
                wrapped_vault_key: gc::wrap_vault_key(&alice.account.keypair, &carol_pk, &vault.id.to_string(), &vkey)
                    .unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert_eq!(inv.status, InvitationStatus::Accepted);
    let s = carol.sync().await;
    let v = s.vaults.iter().find(|v| v.id == vault.id).unwrap();
    assert_eq!(v.role, Role::Writer);
    let ck = carol.vault_key(v);
    let page: ItemsPage = carol.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(carol.open_item(&ck, &page.items[0]), "bastion");

    // Carol (writer) ne peut pas inviter ; elle peut partir.
    status!(
        carol
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "dave@t.io".into(),
                role: Role::Reader,
                wrapped_vault_key: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    status!(
        carol
            .req(reqwest::Method::POST, &format!("/vaults/{}/leave", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert!(carol.sync().await.vaults.iter().all(|v| v.id != vault.id));
    server.stop().await;
}

#[tokio::test]
async fn sessions_refresh_rotation_and_password_change() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let mut alice = User::register(&server, "alice@t.io", "pw").await;
    let phone = User::login(&server, "alice@t.io", "pw").await.unwrap();

    let sessions: Vec<Session> = alice.get("/auth/sessions").await;
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions.iter().filter(|s| s.current).count(), 1);

    // Rotation du refresh : l'ancien refresh ne marche plus, et le rejouer
    // révoque la session entière (détection de vol).
    let old = alice.tokens.clone();
    let body = status!(
        alice
            .http
            .post(format!("{}/auth/refresh", server.base))
            .json(&RefreshRequest {
                refresh_token: old.refresh_token.clone()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let fresh: TokenPair = serde_json::from_str(&body).unwrap();
    assert_ne!(fresh.access_token, old.access_token);
    // L'ancien access est mort, le nouveau vit.
    status!(
        alice
            .http
            .get(format!("{}/users/me", server.base))
            .bearer_auth(&old.access_token)
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    status!(
        alice
            .http
            .get(format!("{}/users/me", server.base))
            .bearer_auth(&fresh.access_token)
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    // Rejeu de l'ancien refresh → 401 ET le nouveau access tombe aussi.
    status!(
        alice
            .http
            .post(format!("{}/auth/refresh", server.base))
            .json(&RefreshRequest {
                refresh_token: old.refresh_token
            })
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    status!(
        alice
            .http
            .get(format!("{}/users/me", server.base))
            .bearer_auth(&fresh.access_token)
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );

    // Reconnexion, puis changement de mot de passe : le téléphone est déconnecté.
    alice = User::login(&server, "alice@t.io", "pw").await.unwrap();
    let pre: PreloginResponse = alice
        .http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest {
            email: "alice@t.io".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let current = gc::prepare_login("pw", &pre.kdf_salt, pre.kdf).unwrap();
    let rk = gc::rekey_account(&alice.account, "pw-2").unwrap();
    status!(
        alice
            .req(reqwest::Method::POST, "/auth/password")
            .json(&ChangePasswordRequest {
                current_auth_key: current.auth_key.as_bytes().to_vec(),
                kdf: rk.kdf,
                kdf_salt: rk.kdf_salt,
                auth_key: rk.auth_key,
                protected_user_key: rk.protected_user_key,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        phone.req(reqwest::Method::GET, "/users/me").send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    status!(
        alice.req(reqwest::Method::GET, "/users/me").send().await.unwrap(),
        StatusCode::OK
    );
    assert!(User::login(&server, "alice@t.io", "pw").await.is_err());
    let again = User::login(&server, "alice@t.io", "pw-2").await.unwrap();
    assert_eq!(
        again.account.user_key.as_bytes(),
        alice.account.user_key.as_bytes(),
        "la user key survit au changement"
    );
    let _ = (&alice.email, &alice.password);

    // Déconnexion.
    status!(
        alice.req(reqwest::Method::POST, "/auth/logout").send().await.unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        alice.req(reqwest::Method::GET, "/users/me").send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    server.stop().await;
}

#[tokio::test]
async fn session_pin_gives_its_share_for_five_tries_then_forgets_it() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let laptop = User::login(&server, "alice@t.io", "pw").await.unwrap();
    let db = server.db().await;
    let pins = |session: &User| {
        let req = session.req(reqwest::Method::POST, "/auth/sessions/current/pin/unlock");
        move |verifier: [u8; 32]| {
            req.json(&SessionPinUnlockRequest {
                verifier: verifier.to_vec(),
            })
            .send()
        }
    };
    let put = |session: &User, verifier: [u8; 32], share: [u8; 32]| {
        session
            .req(reqwest::Method::PUT, "/auth/sessions/current/pin")
            .json(&SessionPinRequest {
                verifier: verifier.to_vec(),
                share: share.to_vec(),
            })
            .send()
    };
    let (good, bad, share) = ([1u8; 32], [2u8; 32], [7u8; 32]);

    // Sans PIN : rien à rendre. Une taille fausse : refusée.
    let body = status!(pins(&alice)(good).await.unwrap(), StatusCode::NOT_FOUND);
    assert!(body.contains("no_pin"), "{body}");
    status!(
        alice
            .req(reqwest::Method::PUT, "/auth/sessions/current/pin")
            .json(&serde_json::json!({ "verifier": "AAAA", "share": "AAAA" }))
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );

    // Poser, ouvrir : la part revient telle quelle, le serveur ne garde que
    // le SHA-256 du vérificateur.
    status!(put(&alice, good, share).await.unwrap(), StatusCode::NO_CONTENT);
    let got: SessionPinShare = pins(&alice)(good).await.unwrap().json().await.unwrap();
    assert_eq!(got.share, share);
    let (stored,): (Vec<u8>,) = sqlx::query_as("SELECT verifier_hash FROM session_pins")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(stored, gc::token_hash(&good));

    // Une autre session du même compte n'a pas de part.
    status!(pins(&laptop)(good).await.unwrap(), StatusCode::NOT_FOUND);

    // Quatre erreurs, puis le bon PIN : le compteur repart de zéro.
    for remaining in (1..=4).rev() {
        let r = pins(&alice)(bad).await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let e: serde_json::Value = r.json().await.unwrap();
        assert_eq!(e["code"], "invalid_pin");
        assert_eq!(e["remaining"], remaining);
    }
    let got: SessionPinShare = pins(&alice)(good).await.unwrap().json().await.unwrap();
    assert_eq!(got.share, share);
    let (failed,): (i32,) = sqlx::query_as("SELECT failed_attempts FROM session_pins")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(failed, 0);

    // Cinq erreurs : la part est effacée, le bon PIN n'y peut plus rien.
    for _ in 0..4 {
        status!(pins(&alice)(bad).await.unwrap(), StatusCode::FORBIDDEN);
    }
    let body = status!(pins(&alice)(bad).await.unwrap(), StatusCode::GONE);
    assert!(body.contains("pin_locked"), "{body}");
    status!(pins(&alice)(good).await.unwrap(), StatusCode::NOT_FOUND);
    let audit: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM audit_log WHERE action LIKE 'session.pin%' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
    let audit: Vec<&str> = audit.iter().map(|(a,)| a.as_str()).collect();
    assert_eq!(audit.first(), Some(&"session.pin_set"));
    assert_eq!(audit.iter().filter(|a| **a == "session.pin_failed").count(), 8);
    assert_eq!(audit.last(), Some(&"session.pin_locked"));

    // Retirer : idempotent.
    status!(put(&alice, good, share).await.unwrap(), StatusCode::NO_CONTENT);
    for _ in 0..2 {
        status!(
            alice
                .req(reqwest::Method::DELETE, "/auth/sessions/current/pin")
                .send()
                .await
                .unwrap(),
            StatusCode::NO_CONTENT
        );
    }
    status!(pins(&alice)(good).await.unwrap(), StatusCode::NOT_FOUND);

    // Une session révoquée d'ailleurs, ou déconnectée, perd sa part.
    status!(put(&laptop, good, share).await.unwrap(), StatusCode::NO_CONTENT);
    let laptop_id = laptop
        .get::<Vec<Session>>("/auth/sessions")
        .await
        .into_iter()
        .find(|s| s.current)
        .unwrap()
        .id;
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/auth/sessions/{laptop_id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM session_pins")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 0, "révoquée : part effacée");
    status!(put(&alice, good, share).await.unwrap(), StatusCode::NO_CONTENT);
    status!(
        alice.req(reqwest::Method::POST, "/auth/logout").send().await.unwrap(),
        StatusCode::NO_CONTENT
    );
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM session_pins")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 0, "déconnectée : part effacée");
    server.stop().await;
}

#[tokio::test]
async fn auth_routes_are_rate_limited_per_ip() {
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.auth_rate_burst = 3;
        c.auth_rate_per_second = 1;
    })
    .await
    else {
        return;
    };
    let http = Client::new();
    let mut codes = vec![];
    let started = std::time::Instant::now();
    for _ in 0..8 {
        let r = http
            .post(format!("{}/auth/prelogin", server.base))
            .json(&PreloginRequest { email: "a@b.io".into() })
            .send()
            .await
            .unwrap();
        codes.push(r.status());
    }
    // Trois d'un coup, puis un par seconde : borné par le temps réellement
    // écoulé, pour ne pas dépendre de la vitesse de la machine (une machine
    // chargée laissait passer la quatrième).
    let elapsed = started.elapsed().as_secs();
    let accepted = codes.iter().filter(|c| **c == StatusCode::OK).count() as u64;
    assert_eq!(codes[..3], [StatusCode::OK, StatusCode::OK, StatusCode::OK]);
    assert!(
        accepted <= 3 + elapsed + 1,
        "{accepted} acceptées en {elapsed} s : {codes:?}"
    );
    assert!(
        codes
            .iter()
            .all(|c| *c == StatusCode::OK || *c == StatusCode::TOO_MANY_REQUESTS),
        "{codes:?}"
    );
    if elapsed < 4 {
        assert!(codes.contains(&StatusCode::TOO_MANY_REQUESTS), "{codes:?}");
    }
    // Les routes authentifiées ne sont pas concernées.
    status!(
        http.get(format!("{}/health", server.base)).send().await.unwrap(),
        StatusCode::OK
    );
    server.stop().await;
}

#[tokio::test]
async fn totp_second_factor_and_recovery_codes() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let st: TotpStatus = alice.get("/auth/totp").await;
    assert!(!st.enabled);

    let body = status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/setup")
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let setup: TotpSetupResponse = serde_json::from_str(&body).unwrap();
    assert!(
        setup.otpauth_url.starts_with("otpauth://totp/GuiVault:alice%40t.io?")
            || setup.otpauth_url.contains("issuer=GuiVault"),
        "{}",
        setup.otpauth_url
    );
    let totp = totp_rs::TOTP::new(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        totp_rs::Secret::Encoded(setup.secret.clone()).to_bytes().unwrap(),
        Some("GuiVault".into()),
        "alice@t.io".into(),
    )
    .unwrap();

    // Tant que rien n'est confirmé, la connexion reste en une étape.
    User::login(&server, "alice@t.io", "pw").await.unwrap();
    status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/enable")
            .json(&TotpCodeRequest { code: "000000".into() })
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let body = status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/enable")
            .json(&TotpCodeRequest {
                code: totp.generate_current().unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let enabled: TotpEnableResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(enabled.recovery_codes.len(), 8);
    let st: TotpStatus = alice.get("/auth/totp").await;
    assert!(st.enabled);

    // Connexion en deux temps : 202 + défi, puis le code.
    let http = Client::new();
    let pre: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest {
            email: "alice@t.io".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lm = gc::prepare_login("pw", &pre.kdf_salt, pre.kdf).unwrap();
    let login = || {
        http.post(format!("{}/auth/login", server.base)).json(&LoginRequest {
            email: "alice@t.io".into(),
            auth_key: lm.auth_key.as_bytes().to_vec(),
            device_name: Some("phone".into()),
        })
    };
    let body = status!(login().send().await.unwrap(), StatusCode::ACCEPTED);
    let ch: TotpChallenge = serde_json::from_str(&body).unwrap();
    let verify = |token: String, code: String| {
        http.post(format!("{}/auth/totp/verify", server.base))
            .json(&TotpVerifyRequest {
                totp_token: token,
                code,
            })
    };
    status!(
        verify(ch.totp_token.clone(), "123456".into()).send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let body = status!(
        verify(ch.totp_token.clone(), totp.generate_current().unwrap())
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let session: LoginResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(session.user.email, "alice@t.io");
    // Le défi est consommé.
    status!(
        verify(ch.totp_token, totp.generate_current().unwrap())
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    // La session obtenue marche, et son appareil est celui du premier temps.
    let sessions: Vec<Session> = http
        .get(format!("{}/auth/sessions", server.base))
        .bearer_auth(&session.tokens.access_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        sessions
            .iter()
            .any(|s| s.current && s.device_name.as_deref() == Some("phone"))
    );

    // Code de récupération : une fois, pas deux.
    let body = status!(login().send().await.unwrap(), StatusCode::ACCEPTED);
    let ch: TotpChallenge = serde_json::from_str(&body).unwrap();
    let rc = enabled.recovery_codes[0].clone();
    status!(
        verify(ch.totp_token, rc.to_uppercase()).send().await.unwrap(),
        StatusCode::OK
    );
    let body = status!(login().send().await.unwrap(), StatusCode::ACCEPTED);
    let ch: TotpChallenge = serde_json::from_str(&body).unwrap();
    status!(
        verify(ch.totp_token.clone(), rc).send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    // Cinq échecs et le défi meurt.
    for _ in 0..4 {
        status!(
            verify(ch.totp_token.clone(), "000000".into()).send().await.unwrap(),
            StatusCode::UNAUTHORIZED
        );
    }
    let body = status!(
        verify(ch.totp_token, totp.generate_current().unwrap())
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    assert!(body.contains("challenge_expired"), "{body}");

    // Désactivation avec un code, puis connexion en une étape.
    status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/disable")
            .json(&TotpCodeRequest {
                code: totp.generate_current().unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(login().send().await.unwrap(), StatusCode::OK);
    server.stop().await;
}

#[tokio::test]
async fn events_stream_notifies_vault_members() {
    use futures_util::StreamExt;
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-a").await;
    let bob = User::register(&server, "bob@t.io", "pw-b").await;
    let (vault, vkey) = alice.create_vault("Ops").await;
    let lookup: UserLookupResponse = alice.get("/users/lookup?email=bob@t.io").await;
    let bob_pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();

    // Bob écoute avant que quoi que ce soit n'arrive.
    let resp = bob.req(reqwest::Method::GET, "/events").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    // Lit jusqu'à une ligne `data:` complète (ignore les `: ping`).
    async fn next_event<S>(stream: &mut S, buf: &mut String) -> ServerEvent
    where
        S: futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin,
    {
        loop {
            if let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_string();
                buf.replace_range(..pos + 2, "");
                if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data:")) {
                    return serde_json::from_str::<ServerEvent>(data.trim()).unwrap();
                }
                continue;
            }
            let chunk = tokio::time::timeout(Duration::from_secs(10), stream.next())
                .await
                .expect("événement attendu")
                .unwrap()
                .unwrap();
            buf.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }

    // Invitation → Bob est prévenu.
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", vault.id))
            .json(&CreateInvitationRequest {
                email: "bob@t.io".into(),
                role: Role::Writer,
                wrapped_vault_key: Some(
                    gc::wrap_vault_key(&alice.account.keypair, &bob_pk, &vault.id.to_string(), &vkey).unwrap()
                )
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let inv: Invitation = serde_json::from_str(&body).unwrap();
    assert_eq!(
        next_event(&mut stream, &mut buf).await,
        ServerEvent::InvitationReceived {
            invitation_id: inv.id,
            vault_id: vault.id
        }
    );

    // Acceptation → les membres (dont Bob lui-même, désormais) sont prévenus.
    status!(
        bob.req(reqwest::Method::POST, &format!("/invitations/{}/accept", inv.id))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    assert_eq!(
        next_event(&mut stream, &mut buf).await,
        ServerEvent::MembershipChanged { vault_id: vault.id }
    );

    // Écriture d'Alice → Bob reçoit la nouvelle révision.
    status!(
        alice.put_item(vault.id, &vkey, Uuid::new_v4(), "host", "x", None).await,
        StatusCode::CREATED
    );
    assert_eq!(
        next_event(&mut stream, &mut buf).await,
        ServerEvent::VaultChanged {
            vault_id: vault.id,
            revision: 1
        }
    );

    // Un vault dont Bob n'est pas membre ne le concerne pas : rien ne vient
    // (le prochain événement est celui de la suppression de son vault).
    let (other, okey) = alice.create_vault("Privé").await;
    status!(
        alice.put_item(other.id, &okey, Uuid::new_v4(), "host", "y", None).await,
        StatusCode::CREATED
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        next_event(&mut stream, &mut buf).await,
        ServerEvent::MembershipChanged { vault_id: vault.id }
    );
    server.stop().await;
}

#[tokio::test]
async fn user_settings_follow_the_account_across_devices() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let desk = User::register(&server, "alice@t.io", "pw-a").await;
    let laptop = User::login(&server, "alice@t.io", "pw-a").await.unwrap();
    let bob = User::register(&server, "bob@t.io", "pw-b").await;

    // Rien d'envoyé : `null`.
    let none: Option<UserSettings> = desk.get("/users/me/settings").await;
    assert!(none.is_none());

    // Le bureau envoie ses réglages, scellés sous la user key.
    let json = br#"{"appearance":{"uiAccent":"violet"}}"#;
    let blob = gc::seal_user_settings(&desk.account.user_key, json).unwrap();
    let body = status!(
        desk.req(reqwest::Method::PUT, "/users/me/settings")
            .json(&PutUserSettingsRequest {
                blob: blob.clone(),
                base_revision: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let saved: UserSettings = serde_json::from_str(&body).unwrap();
    assert_eq!(saved.revision, 1);

    // L'autre appareil les relit et les ouvre avec la même user key.
    let got: Option<UserSettings> = laptop.get("/users/me/settings").await;
    let got = got.expect("réglages présents");
    assert_eq!(got.revision, 1);
    assert_eq!(
        gc::open_user_settings(&laptop.account.user_key, &got.blob).unwrap(),
        json
    );

    // Écrire sans avoir lu la dernière révision : 409, avec la courante.
    let blob2 = gc::seal_user_settings(&laptop.account.user_key, br#"{"appearance":{}}"#).unwrap();
    let body = status!(
        laptop
            .req(reqwest::Method::PUT, "/users/me/settings")
            .json(&PutUserSettingsRequest {
                blob: blob2.clone(),
                base_revision: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(
        body.contains("revision_mismatch") && body.contains("\"revision\":1"),
        "{body}"
    );
    let body = status!(
        laptop
            .req(reqwest::Method::PUT, "/users/me/settings")
            .json(&PutUserSettingsRequest {
                blob: blob2,
                base_revision: Some(1)
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    assert_eq!(serde_json::from_str::<UserSettings>(&body).unwrap().revision, 2);

    // Chacun les siens.
    let theirs: Option<UserSettings> = bob.get("/users/me/settings").await;
    assert!(theirs.is_none());

    // Un blob qui n'en est pas un est refusé.
    status!(
        bob.req(reqwest::Method::PUT, "/users/me/settings")
            .json(&PutUserSettingsRequest {
                blob: vec![1, 2, 3],
                base_revision: None
            })
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    server.stop().await;
}

#[tokio::test]
async fn item_history_trash_restore_and_rotation() {
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| c.item_history = 3).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let (vault, key) = alice.create_vault("Équipe").await;
    let vid = vault.id;
    let open = |key: &gc::SymmetricKey, item_id: Uuid, item_type: &str, ct: &[u8]| {
        String::from_utf8(gc::open_item(key, &vid.to_string(), &item_id.to_string(), item_type, ct).unwrap()).unwrap()
    };
    let put_raw = |item_id: Uuid, ciphertext: Vec<u8>, base_revision: Option<i64>| {
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item_id}"))
            .json(&PutItemRequest {
                item_type: "note".into(),
                ciphertext,
                base_revision,
                manifest: None,
            })
            .send()
    };
    let trash_path = format!("/vaults/{vid}/trash");
    let trash = || alice.get::<Vec<TrashedItem>>(&trash_path);

    // v1 … v5 : l'historique garde les trois dernières versions remplacées.
    let id = Uuid::new_v4();
    let mut rev = None;
    for n in 1..=5 {
        let expected = if n == 1 { StatusCode::CREATED } else { StatusCode::OK };
        let body = status!(
            alice.put_item(vid, &key, id, "note", &format!("v{n}"), rev).await,
            expected
        );
        rev = Some(serde_json::from_str::<Item>(&body).unwrap().revision);
    }
    let versions: Vec<ItemVersion> = alice.get(&format!("/vaults/{vid}/items/{id}/versions")).await;
    let texts: Vec<String> = versions.iter().map(|v| open(&key, id, "note", &v.ciphertext)).collect();
    assert_eq!(texts, ["v4", "v3", "v2"]);
    assert_eq!(versions[0].replaced_by.as_deref(), Some("alice@t.io"));

    // Restaurer v2 : la renvoyer telle quelle (même clé, même AAD).
    let body = status!(
        put_raw(id, versions[2].ciphertext.clone(), rev).await.unwrap(),
        StatusCode::OK
    );
    let restored: Item = serde_json::from_str(&body).unwrap();
    assert_eq!(alice.open_item(&key, &restored), "v2");

    // Supprimer → la corbeille, avec la dernière version et qui l'a supprimé.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{vid}/items/{id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let t = trash().await;
    assert_eq!(t.len(), 1);
    assert_eq!(open(&key, id, "note", &t[0].ciphertext), "v2");
    assert_eq!(t[0].deleted_by.as_deref(), Some("alice@t.io"));
    assert!(t[0].expires_at > t[0].deleted_at);

    // … d'où il revient (création : base None), et n'y est plus.
    status!(
        put_raw(id, t[0].ciphertext.clone(), None).await.unwrap(),
        StatusCode::CREATED
    );
    assert!(trash().await.is_empty());

    // Un déplacement vers un autre vault n'est pas une suppression.
    let moved = Uuid::new_v4();
    status!(
        alice.put_item(vid, &key, moved, "note", "partira", None).await,
        StatusCode::CREATED
    );
    status!(
        alice
            .req(
                reqwest::Method::DELETE,
                &format!("/vaults/{vid}/items/{moved}?moved=true")
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert!(trash().await.is_empty());

    // Supprimer définitivement ; un item vivant n'est pas dans la corbeille.
    let gone = Uuid::new_v4();
    status!(
        alice.put_item(vid, &key, gone, "note", "à jeter", None).await,
        StatusCode::CREATED
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{vid}/trash/{id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{vid}/items/{gone}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(trash().await.len(), 1);
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{vid}/trash/{gone}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert!(trash().await.is_empty());

    // Une corbeille non vide et un historique, pour la rotation.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{vid}/items/{id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let all: Vec<ItemVersion> = alice.get(&format!("/vaults/{vid}/versions")).await;
    assert!(!all.is_empty());

    // Rotation (plus aucun item vivant : seules les versions sont à
    // re-chiffrer) : toutes sous la nouvelle clé, sinon refus.
    let rotation =
        |new_key: &gc::SymmetricKey, versions: Option<Vec<RotatedVersion>>, base: i64| RotateVaultKeyRequest {
            name_enc: gc::seal_vault_name(new_key, &vid.to_string(), "Équipe").unwrap(),
            members: vec![RotatedMemberKey {
                user_id: alice.profile.id,
                wrapped_vault_key: gc::wrap_vault_key(
                    &alice.account.keypair,
                    &alice.account.keypair.public,
                    &vid.to_string(),
                    new_key,
                )
                .unwrap(),
            }],
            items: vec![],
            versions,
            emergency: None,
            manifest: None,
            groups: None,
            base_revision: base,
        };
    let new_key = gc::SymmetricKey::random();
    let reseal = |v: &ItemVersion| RotatedVersion {
        item_id: v.item_id,
        revision: v.revision,
        ciphertext: gc::seal_item(
            &new_key,
            &vid.to_string(),
            &v.item_id.to_string(),
            &v.item_type,
            &gc::open_item(
                &key,
                &vid.to_string(),
                &v.item_id.to_string(),
                &v.item_type,
                &v.ciphertext,
            )
            .unwrap(),
        )
        .unwrap(),
    };
    let base = alice.get::<Vault>(&format!("/vaults/{vid}")).await.revision;
    let mut partial: Vec<RotatedVersion> = all.iter().map(reseal).collect();
    partial.pop();
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{vid}/rotate-key"))
            .json(&rotation(&new_key, Some(partial), base))
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("incomplete_rotation"), "{body}");
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{vid}/rotate-key"))
            .json(&rotation(&new_key, Some(all.iter().map(reseal).collect()), base))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let t = trash().await;
    assert_eq!(t.len(), 1);
    assert_eq!(
        open(&new_key, id, "note", &t[0].ciphertext),
        "v2",
        "la corbeille survit à la rotation"
    );
    let after: Vec<ItemVersion> = alice.get(&format!("/vaults/{vid}/versions")).await;
    assert_eq!(after.len(), all.len());
    for v in &after {
        open(&new_key, v.item_id, &v.item_type, &v.ciphertext);
    }

    // Un client d'avant l'historique ne sait pas les re-chiffrer : effacées.
    let newer_key = gc::SymmetricKey::random();
    let base = alice.get::<Vault>(&format!("/vaults/{vid}")).await.revision;
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{vid}/rotate-key"))
            .json(&rotation(&newer_key, None, base))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    assert!(
        alice
            .get::<Vec<ItemVersion>>(&format!("/vaults/{vid}/versions"))
            .await
            .is_empty()
    );
    server.stop().await;
}

// ─── Liens de partage ───────────────────────────────────────────────────────

fn fast_kdf() -> KdfParams {
    KdfParams {
        m_cost: 19_456,
        t_cost: 2,
        p_cost: 1,
    }
}

/// Ce que fait le client pour créer un lien : secret, clés, contenu scellé,
/// fiche de l'auteur sous sa user key.
fn new_send(
    user: &User,
    text: &str,
    password: Option<&str>,
    max_views: Option<u32>,
    expires_in_secs: u64,
) -> (CreateSendRequest, Vec<u8>) {
    let id = Uuid::new_v4();
    let secret = gc::random_bytes(gc::SEND_SECRET_LEN);
    let (pw_key, password) = match password {
        Some(pw) => {
            let salt = gc::random_salt().to_vec();
            let key = gc::send_password_key(pw, &salt, fast_kdf()).unwrap();
            (Some(key), Some(SendPassword { kdf: fast_kdf(), salt }))
        }
        None => (None, None),
    };
    let keys = gc::send_keys(&secret, pw_key.as_ref()).unwrap();
    let owner = serde_json::json!({ "name": text, "secret": secret }).to_string();
    let req = CreateSendRequest {
        id,
        ciphertext: gc::seal_send(&keys, &id.to_string(), text.as_bytes()).unwrap(),
        access_hash: gc::token_hash(keys.access.as_bytes()).to_vec(),
        owner_blob: gc::seal_send_owner(&user.account.user_key, &id.to_string(), owner.as_bytes()).unwrap(),
        password,
        max_views,
        expires_in_secs,
        file: None,
    };
    (req, secret)
}

#[tokio::test]
async fn send_links_need_their_key_count_views_and_expire() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let bob = User::register(&server, "bob@t.io", "pw").await;
    let anon = Client::new();
    let h: HealthResponse = anon
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h.send_max_days, 30);
    let create = |req: &CreateSendRequest| alice.req(reqwest::Method::POST, "/sends").json(req).send();
    let info = |id: Uuid| anon.get(format!("{}/sends/{id}/access", server.base)).send();
    let access = |id: Uuid, key: Vec<u8>| {
        anon.post(format!("{}/sends/{id}/access", server.base))
            .json(&SendAccessRequest { access_key: key })
            .send()
    };

    // Deux vues au plus, sans mot de passe.
    let (req, secret) = new_send(&alice, "code du portail : 4321", None, Some(2), 3600);
    let id = req.id;
    let body = status!(create(&req).await.unwrap(), StatusCode::CREATED);
    let summary: SendSummary = serde_json::from_str(&body).unwrap();
    assert!(summary.available && !summary.has_password);
    assert_eq!((summary.views, summary.max_views), (0, Some(2)));
    status!(create(&req).await.unwrap(), StatusCode::CONFLICT);

    let body = status!(info(id).await.unwrap(), StatusCode::OK);
    let i: SendInfo = serde_json::from_str(&body).unwrap();
    assert!(i.password.is_none());
    assert_eq!(i.views_left, Some(2));

    // Sans la clé (le serveur n'a que l'identifiant) : refusé, rien de consommé.
    let body = status!(access(id, gc::random_bytes(32)).await.unwrap(), StatusCode::FORBIDDEN);
    assert!(body.contains("invalid_send_key"));
    status!(access(id, vec![1; 12]).await.unwrap(), StatusCode::BAD_REQUEST);

    // Avec : le contenu, qui s'ouvre avec le secret du lien.
    let keys = gc::send_keys(&secret, None).unwrap();
    for left in [1, 0] {
        let body = status!(
            access(id, keys.access.as_bytes().to_vec()).await.unwrap(),
            StatusCode::OK
        );
        let content: SendContent = serde_json::from_str(&body).unwrap();
        assert_eq!(content.views_left, Some(left));
        assert_eq!(
            gc::open_send(&keys, &id.to_string(), &content.ciphertext).unwrap(),
            b"code du portail : 4321"
        );
    }
    // Épuisé : introuvable, et le chiffré n'est plus gardé.
    let body = status!(
        access(id, keys.access.as_bytes().to_vec()).await.unwrap(),
        StatusCode::NOT_FOUND
    );
    assert!(body.contains("send_unavailable"));
    status!(info(id).await.unwrap(), StatusCode::NOT_FOUND);
    let db = server.db().await;
    let (kept,): (bool,) = sqlx::query_as("SELECT ciphertext IS NOT NULL FROM sends WHERE id = $1")
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!kept);

    // L'auteur voit ses liens et en relit la fiche.
    let mine: Vec<SendSummary> = alice.get("/sends").await;
    assert_eq!(mine.len(), 1);
    assert!(!mine[0].available);
    assert_eq!(mine[0].views, 2);
    let owner = gc::open_send_owner(&alice.account.user_key, &id.to_string(), &mine[0].owner_blob).unwrap();
    assert!(String::from_utf8(owner).unwrap().contains("portail"));
    assert!(bob.get::<Vec<SendSummary>>("/sends").await.is_empty());

    // Avec mot de passe : il faut les deux ; le lien seul ne donne pas la clé.
    let (req, secret) = new_send(&alice, "PIN 0000", Some("fromage"), None, 86_400);
    let id = req.id;
    status!(create(&req).await.unwrap(), StatusCode::CREATED);
    let i: SendInfo = serde_json::from_str(&status!(info(id).await.unwrap(), StatusCode::OK)).unwrap();
    let pw = i.password.expect("mot de passe annoncé");
    assert_eq!(i.views_left, None);
    let without = gc::send_keys(&secret, None).unwrap();
    status!(
        access(id, without.access.as_bytes().to_vec()).await.unwrap(),
        StatusCode::FORBIDDEN
    );
    let wrong = gc::send_keys(&secret, Some(&gc::send_password_key("brie", &pw.salt, pw.kdf).unwrap())).unwrap();
    status!(
        access(id, wrong.access.as_bytes().to_vec()).await.unwrap(),
        StatusCode::FORBIDDEN
    );
    let right = gc::send_keys(
        &secret,
        Some(&gc::send_password_key("fromage", &pw.salt, pw.kdf).unwrap()),
    )
    .unwrap();
    let body = status!(
        access(id, right.access.as_bytes().to_vec()).await.unwrap(),
        StatusCode::OK
    );
    let content: SendContent = serde_json::from_str(&body).unwrap();
    assert_eq!(
        gc::open_send(&right, &id.to_string(), &content.ciphertext).unwrap(),
        b"PIN 0000"
    );

    // Bornes : durée de vie, vues, tailles.
    let (mut bad, _) = new_send(&alice, "x", None, None, 60);
    status!(create(&bad).await.unwrap(), StatusCode::BAD_REQUEST);
    bad.expires_in_secs = 31 * 86_400;
    status!(create(&bad).await.unwrap(), StatusCode::BAD_REQUEST);
    bad.expires_in_secs = 3600;
    bad.max_views = Some(0);
    status!(create(&bad).await.unwrap(), StatusCode::BAD_REQUEST);
    bad.max_views = None;
    bad.access_hash.pop();
    status!(create(&bad).await.unwrap(), StatusCode::BAD_REQUEST);

    // Supprimer : l'auteur seul ; ensuite, plus rien.
    status!(
        bob.req(reqwest::Method::DELETE, &format!("/sends/{id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/sends/{id}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(info(id).await.unwrap(), StatusCode::NOT_FOUND);

    // Expiré : introuvable tout de suite, effacé au passage suivant.
    let (req, _) = new_send(&alice, "bientôt périmé", None, None, 3600);
    status!(create(&req).await.unwrap(), StatusCode::CREATED);
    sqlx::query("UPDATE sends SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(req.id)
        .execute(&db)
        .await
        .unwrap();
    status!(info(req.id).await.unwrap(), StatusCode::NOT_FOUND);
    assert!(guivault_server::routes::sends::prune(&db).await.unwrap() >= 1);
    assert!(
        alice
            .get::<Vec<SendSummary>>("/sends")
            .await
            .iter()
            .all(|s| s.id != req.id)
    );

    // Chaque création et ouverture laisse une trace ; celles de l'auteur
    // sont dans son journal.
    let audit: Vec<serde_json::Value> = alice.get("/users/me/audit").await;
    assert!(audit.iter().any(|e| e["action"] == "send.create"));
    assert!(audit.iter().any(|e| e["action"] == "send.delete"));
    server.stop().await;

    // Désactivés sur ce serveur : ni création, ni ouverture.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| c.send_max_days = 0).await else {
        return;
    };
    let carol = User::register(&server, "carol@t.io", "pw").await;
    let (req, _) = new_send(&carol, "x", None, None, 3600);
    status!(
        carol
            .req(reqwest::Method::POST, "/sends")
            .json(&req)
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    status!(
        Client::new()
            .get(format!("{}/sends/{}/access", server.base, req.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    server.stop().await;
}

// ─── Accès d'urgence ────────────────────────────────────────────────────────

#[tokio::test]
async fn emergency_access_waits_then_opens_owned_vaults_read_only() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let bob = User::register(&server, "bob@t.io", "pw").await;
    let carol = User::register(&server, "carol@t.io", "pw").await;
    let db = server.db().await;

    // Alice : son vault personnel et un vault « Famille » avec un item.
    let personal = alice.sync().await.vaults.remove(0);
    let personal_key = alice.vault_key(&personal);
    let (famille, famille_key) = alice.create_vault("Famille").await;
    let item_id = Uuid::new_v4();
    status!(
        alice
            .put_item(famille.id, &famille_key, item_id, "login", "banque", None)
            .await,
        StatusCode::CREATED
    );

    // Elle désigne Bob (clé publique vérifiée) pour ces deux vaults, 7 jours.
    let lookup: UserLookupResponse = alice.get("/users/lookup?email=bob@t.io").await;
    let bob_pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();
    let envelope = |vault_id: Uuid, key: &gc::SymmetricKey| EmergencyVaultKey {
        vault_id,
        wrapped_vault_key: gc::wrap_emergency_key(&alice.account.keypair, &bob_pk, &vault_id.to_string(), key).unwrap(),
    };
    let create = |req: &CreateEmergencyGrantRequest| alice.req(reqwest::Method::POST, "/emergency").json(req).send();
    let mut req = CreateEmergencyGrantRequest {
        grantee_id: bob.profile.id,
        wait_days: 0,
        vaults: vec![envelope(personal.id, &personal_key), envelope(famille.id, &famille_key)],
    };
    status!(create(&req).await.unwrap(), StatusCode::BAD_REQUEST);
    req.wait_days = 7;
    // On ne confie que ce qu'on possède.
    let bob_personal = bob.sync().await.vaults.remove(0);
    let mut foreign = req.clone();
    foreign
        .vaults
        .push(envelope(bob_personal.id, &gc::SymmetricKey::random()));
    status!(create(&foreign).await.unwrap(), StatusCode::FORBIDDEN);
    let mut to_self = req.clone();
    to_self.grantee_id = alice.profile.id;
    status!(create(&to_self).await.unwrap(), StatusCode::BAD_REQUEST);
    let body = status!(create(&req).await.unwrap(), StatusCode::CREATED);
    let grant: EmergencyGrant = serde_json::from_str(&body).unwrap();
    assert_eq!(grant.status, EmergencyStatus::Invited);
    assert_eq!(grant.vaults.len(), 2);
    status!(create(&req).await.unwrap(), StatusCode::CONFLICT);
    let gid = grant.id;

    let post = |u: &User, what: &str| u.req(reqwest::Method::POST, &format!("/emergency/{gid}/{what}")).send();
    let bob_vaults = || {
        bob.req(reqwest::Method::GET, &format!("/emergency/{gid}/vaults"))
            .send()
    };

    // Bob le voit, avec l'empreinte d'Alice à vérifier.
    let ov: EmergencyOverview = bob.get("/emergency").await;
    assert!(ov.granted_by_me.is_empty());
    let mine = &ov.granted_to_me[0];
    assert_eq!(mine.grantor.email, "alice@t.io");
    assert_eq!(mine.grantor.fingerprint, gc::fingerprint(&alice.account.keypair.public));
    // Carol, étrangère à l'affaire, ne voit rien et ne peut rien.
    assert!(
        carol
            .get::<EmergencyOverview>("/emergency")
            .await
            .granted_to_me
            .is_empty()
    );
    status!(post(&carol, "accept").await.unwrap(), StatusCode::NOT_FOUND);

    // Demander avant d'accepter : non. Accepter, demander : il faut attendre.
    status!(post(&bob, "request").await.unwrap(), StatusCode::CONFLICT);
    status!(post(&alice, "accept").await.unwrap(), StatusCode::FORBIDDEN);
    let g: EmergencyGrant =
        serde_json::from_str(&status!(post(&bob, "accept").await.unwrap(), StatusCode::OK)).unwrap();
    assert_eq!(g.status, EmergencyStatus::Accepted);
    let g: EmergencyGrant =
        serde_json::from_str(&status!(post(&bob, "request").await.unwrap(), StatusCode::OK)).unwrap();
    assert_eq!(g.status, EmergencyStatus::Requested);
    let wait = g.access_at.unwrap() - g.requested_at.unwrap();
    assert_eq!(wait.num_days(), 7);
    status!(post(&bob, "request").await.unwrap(), StatusCode::CONFLICT);
    let body = status!(bob_vaults().await.unwrap(), StatusCode::FORBIDDEN);
    assert!(body.contains("emergency_not_granted"));

    // Alice refuse ; Bob redemande ; elle accorde sans attendre.
    status!(post(&bob, "approve").await.unwrap(), StatusCode::FORBIDDEN);
    let g: EmergencyGrant =
        serde_json::from_str(&status!(post(&alice, "reject").await.unwrap(), StatusCode::OK)).unwrap();
    assert_eq!(g.status, EmergencyStatus::Accepted);
    // Bob peut aussi retirer sa propre demande.
    status!(post(&bob, "request").await.unwrap(), StatusCode::OK);
    let g: EmergencyGrant =
        serde_json::from_str(&status!(post(&bob, "reject").await.unwrap(), StatusCode::OK)).unwrap();
    assert_eq!(g.status, EmergencyStatus::Accepted);
    status!(post(&bob, "reject").await.unwrap(), StatusCode::CONFLICT);
    status!(post(&bob, "request").await.unwrap(), StatusCode::OK);
    let g: EmergencyGrant =
        serde_json::from_str(&status!(post(&alice, "approve").await.unwrap(), StatusCode::OK)).unwrap();
    assert_eq!(g.status, EmergencyStatus::Granted);

    // Bob ouvre les vaults : enveloppes d'urgence signées d'Alice, en lecture.
    let read_all = || async {
        let vaults: Vec<EmergencyVault> =
            serde_json::from_str(&status!(bob_vaults().await.unwrap(), StatusCode::OK)).unwrap();
        vaults
    };
    let vaults = read_all().await;
    assert_eq!(vaults.len(), 2);
    let v = vaults.iter().find(|v| v.id == famille.id).unwrap();
    let opened = gc::unwrap_emergency_key(&bob.account, &v.id.to_string(), &v.wrapped_vault_key).unwrap();
    assert_eq!(opened.sender.as_ref(), Some(&alice.account.keypair.public));
    assert_eq!(
        gc::open_vault_name(&opened.key, &v.id.to_string(), &v.name_enc).unwrap(),
        "Famille"
    );
    // Pas une enveloppe de membre : le serveur ne peut pas l'installer comme telle.
    assert!(gc::unwrap_vault_key(&bob.account, &v.id.to_string(), &v.wrapped_vault_key).is_err());
    let page: ItemsPage = bob.get(&format!("/emergency/{gid}/vaults/{}/items", famille.id)).await;
    assert_eq!(bob.open_item(&opened.key, &page.items[0]), "banque");
    // Lecture seule : Bob n'est pas membre.
    status!(
        bob.put_item(famille.id, &opened.key, Uuid::new_v4(), "login", "x", None)
            .await,
        StatusCode::NOT_FOUND
    );
    status!(
        carol
            .req(reqwest::Method::GET, &format!("/emergency/{gid}/vaults"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    // Alice le voit dans le journal du vault — une fois, même relu.
    read_all().await;
    let audit: Vec<serde_json::Value> = alice.get(&format!("/vaults/{}/audit", famille.id)).await;
    let accesses: Vec<_> = audit.iter().filter(|e| e["action"] == "emergency.access").collect();
    assert_eq!(accesses.len(), 1);
    assert_eq!(accesses[0]["actor_email"], "bob@t.io");

    // Elle reprend la main ; Bob redemande, et au bout du délai l'accès
    // s'ouvre sans elle.
    status!(post(&alice, "reject").await.unwrap(), StatusCode::OK);
    status!(bob_vaults().await.unwrap(), StatusCode::FORBIDDEN);
    status!(post(&bob, "request").await.unwrap(), StatusCode::OK);
    status!(bob_vaults().await.unwrap(), StatusCode::FORBIDDEN);
    sqlx::query("UPDATE emergency_grants SET requested_at = now() - interval '8 days' WHERE id = $1")
        .bind(gid)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        bob.get::<EmergencyOverview>("/emergency").await.granted_to_me[0].status,
        EmergencyStatus::Granted
    );
    assert_eq!(read_all().await.len(), 2);

    // Rotation de la clé de « Famille » par Alice.
    let rotate = |new_key: &gc::SymmetricKey, emergency: Option<Vec<RotatedEmergencyKey>>| {
        rotate_as_owner(&alice, famille.id, "Famille", new_key.clone(), emergency)
    };
    // Sans les enveloppes d'urgence : celle de Bob est à renouveler, et le
    // vault ne lui est plus remis (elle ouvrirait l'ancienne clé).
    let k2 = gc::SymmetricKey::random();
    status!(rotate(&k2, None).await, StatusCode::OK);
    let g = &alice.get::<EmergencyOverview>("/emergency").await.granted_by_me[0];
    assert!(!g.vaults.iter().find(|v| v.vault_id == famille.id).unwrap().has_key);
    assert!(read_all().await.iter().all(|v| v.id != famille.id));
    // Alice ré-enveloppe (remplacement de l'ensemble).
    let patch = |req: &UpdateEmergencyGrantRequest| {
        alice
            .req(reqwest::Method::PATCH, &format!("/emergency/{gid}"))
            .json(req)
            .send()
    };
    status!(
        patch(&UpdateEmergencyGrantRequest {
            wait_days: Some(3),
            vaults: Some(vec![envelope(personal.id, &personal_key), envelope(famille.id, &k2)]),
        })
        .await
        .unwrap(),
        StatusCode::OK
    );
    assert_eq!(read_all().await.len(), 2);
    // Avec les enveloppes : il les faut toutes, et elles suivent la clé.
    let k3 = gc::SymmetricKey::random();
    let body = status!(rotate(&k3, Some(vec![])).await, StatusCode::BAD_REQUEST);
    assert!(body.contains("incomplete_rotation"));
    let fresh = RotatedEmergencyKey {
        grant_id: gid,
        wrapped_vault_key: envelope(famille.id, &k3).wrapped_vault_key,
    };
    status!(rotate(&k3, Some(vec![fresh])).await, StatusCode::OK);
    let v = read_all().await.into_iter().find(|v| v.id == famille.id).unwrap();
    let opened = gc::unwrap_emergency_key(&bob.account, &v.id.to_string(), &v.wrapped_vault_key).unwrap();
    assert_eq!(opened.key.as_bytes(), k3.as_bytes());

    // Bob renonce : plus rien, d'un côté comme de l'autre.
    status!(
        bob.req(reqwest::Method::DELETE, &format!("/emergency/{gid}"))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert!(
        alice
            .get::<EmergencyOverview>("/emergency")
            .await
            .granted_by_me
            .is_empty()
    );
    status!(bob_vaults().await.unwrap(), StatusCode::NOT_FOUND);
    let audit: Vec<serde_json::Value> = alice.get("/users/me/audit").await;
    for action in [
        "emergency.create",
        "emergency.approve",
        "emergency.reject",
        "emergency.update",
    ] {
        assert!(audit.iter().any(|e| e["action"] == action), "{action} manquant");
    }
    let audit: Vec<serde_json::Value> = bob.get("/users/me/audit").await;
    for action in [
        "emergency.accept",
        "emergency.request",
        "emergency.cancel",
        "emergency.delete",
    ] {
        assert!(audit.iter().any(|e| e["action"] == action), "{action} manquant");
    }
    server.stop().await;
}

/// Rotation de la clé d'un vault dont `owner` est le seul membre : items
/// re-chiffrés, historique renvoyé tel quel, enveloppes d'urgence fournies
/// ou non.
async fn rotate_as_owner(
    owner: &User,
    vault_id: Uuid,
    name: &str,
    new_key: gc::SymmetricKey,
    emergency: Option<Vec<RotatedEmergencyKey>>,
) -> reqwest::Response {
    rotate_as_owner_with_groups(owner, vault_id, name, new_key, emergency, None).await
}

async fn rotate_as_owner_with_groups(
    owner: &User,
    vault_id: Uuid,
    name: &str,
    new_key: gc::SymmetricKey,
    emergency: Option<Vec<RotatedEmergencyKey>>,
    groups: Option<Vec<RotatedGroupName>>,
) -> reqwest::Response {
    let cur: Vault = owner.get(&format!("/vaults/{vault_id}")).await;
    let page: ItemsPage = owner.get(&format!("/vaults/{vault_id}/items")).await;
    let versions: Vec<ItemVersion> = owner.get(&format!("/vaults/{vault_id}/versions")).await;
    let vid = vault_id.to_string();
    let old_key = owner.vault_key(&cur);
    let req = RotateVaultKeyRequest {
        name_enc: gc::seal_vault_name(&new_key, &vid, name).unwrap(),
        members: vec![RotatedMemberKey {
            user_id: owner.profile.id,
            wrapped_vault_key: gc::wrap_vault_key(
                &owner.account.keypair,
                &owner.account.keypair.public,
                &vid,
                &new_key,
            )
            .unwrap(),
        }],
        items: page
            .items
            .iter()
            .map(|it| RotatedItem {
                id: it.id,
                ciphertext: gc::seal_item(
                    &new_key,
                    &vid,
                    &it.id.to_string(),
                    &it.item_type,
                    owner.open_item(&old_key, it).as_bytes(),
                )
                .unwrap(),
            })
            .collect(),
        versions: Some(
            versions
                .iter()
                .map(|v| RotatedVersion {
                    item_id: v.item_id,
                    revision: v.revision,
                    ciphertext: v.ciphertext.clone(),
                })
                .collect(),
        ),
        emergency,
        manifest: None,
        groups,
        base_revision: cur.revision,
    };
    owner
        .req(reqwest::Method::POST, &format!("/vaults/{vault_id}/rotate-key"))
        .json(&req)
        .send()
        .await
        .unwrap()
}

// ─── Rapport de santé : relais ──────────────────────────────────────────────

/// Un faux Have I Been Pwned et un faux 2fa.directory, sur un port local :
/// les tests ne sortent pas sur Internet. Rend l'adresse et le compte des
/// requêtes reçues (préfixe, et en-tête de remplissage).
async fn fake_lookups() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::routing::get;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    let app = axum::Router::new()
        .route(
            "/range/{prefix}",
            get(move |axum::extract::Path(prefix): axum::extract::Path<String>, headers: axum::http::HeaderMap| {
                let log = log.clone();
                async move {
                    let padded = headers.get("add-padding").map(|v| v == "true").unwrap_or(false);
                    log.lock().unwrap().push(format!("{prefix} padding={padded}"));
                    // SHA-1("password") = 5BAA6 1E4C9B93F3F0682250B6CF8331B7EE68FD8
                    "1D2DA4053E34E76F6576ED1DA63134B5E2A:2\r\n1E4C9B93F3F0682250B6CF8331B7EE68FD8:9659365\r\n0000000000000000000000000000000000A:0"
                }
            }),
        )
        .route(
            "/totp.json",
            get(|| async {
                axum::Json(serde_json::json!([
                    ["Exemple", { "domain": "exemple.com", "tfa": ["totp"], "documentation": "https://exemple.com/2fa" }]
                ]))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn health_lookups_are_relayed_without_the_password() {
    let (fake, seen) = fake_lookups().await;
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.health_lookups = true;
        c.hibp_url = fake.clone();
        c.twofa_directory_url = format!("{fake}/totp.json");
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let h: HealthResponse = Client::new()
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(h.health_lookups);

    // k-anonymat : 5 caractères seulement, en majuscules, avec remplissage.
    let body = status!(
        alice
            .req(reqwest::Method::GET, "/lookups/pwned-passwords/5baa6")
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    assert!(body.contains("1E4C9B93F3F0682250B6CF8331B7EE68FD8:9659365"));
    assert_eq!(seen.lock().unwrap().as_slice(), ["5BAA6 padding=true"]);
    for bad in ["5BAA", "5BAA61", "ZZZZZ"] {
        status!(
            alice
                .req(reqwest::Method::GET, &format!("/lookups/pwned-passwords/{bad}"))
                .send()
                .await
                .unwrap(),
            StatusCode::BAD_REQUEST
        );
    }
    // Réservé aux comptes : ce n'est pas un relais ouvert.
    status!(
        Client::new()
            .get(format!("{}/lookups/pwned-passwords/5BAA6", server.base))
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );

    let sites: Vec<TwoFactorSite> = alice.get("/lookups/2fa-directory").await;
    assert_eq!(sites[0].domains, ["exemple.com"]);
    assert_eq!(sites[0].documentation.as_deref(), Some("https://exemple.com/2fa"));
    server.stop().await;

    // Désactivé : aucune requête sortante.
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let bob = User::register(&server, "bob@t.io", "pw").await;
    let before = seen.lock().unwrap().len();
    let body = status!(
        bob.req(reqwest::Method::GET, "/lookups/pwned-passwords/5BAA6")
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    assert!(body.contains("lookups_disabled"));
    status!(
        bob.req(reqwest::Method::GET, "/lookups/2fa-directory")
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(seen.lock().unwrap().len(), before);
    server.stop().await;
}

// ─── Suppression de compte ──────────────────────────────────────────────────

#[tokio::test]
async fn account_deletion_needs_the_password_and_no_orphaned_shared_vault() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let db = server.db().await;
    let delete = |u: &User, password: &str| {
        let pre_email = u.email.clone();
        let http = u.http.clone();
        let base = u.base.clone();
        let token = u.tokens.access_token.clone();
        let password = password.to_string();
        async move {
            let pre: PreloginResponse = http
                .post(format!("{base}/auth/prelogin"))
                .json(&PreloginRequest { email: pre_email })
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let lm = gc::prepare_login(&password, &pre.kdf_salt, pre.kdf).unwrap();
            http.delete(format!("{base}/users/me"))
                .bearer_auth(token)
                .json(&DeleteAccountRequest {
                    auth_key: lm.auth_key.as_bytes().to_vec(),
                    totp_code: None,
                })
                .send()
                .await
                .unwrap()
        }
    };

    // Un vault partagé d'Alice, où Bob est membre ; un item ; un lien.
    let (shared, key) = alice.create_vault("Équipe").await;
    let lookup: UserLookupResponse = alice.get("/users/lookup?email=bob@t.io").await;
    let bob_pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/members", shared.id))
            .json(&AddMemberRequest {
                user_id: bob.profile.id,
                role: Role::Writer,
                wrapped_vault_key: gc::wrap_vault_key(&alice.account.keypair, &bob_pk, &shared.id.to_string(), &key)
                    .unwrap(),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    status!(
        alice
            .put_item(shared.id, &key, Uuid::new_v4(), "note", "partagée", None)
            .await,
        StatusCode::CREATED
    );
    let (send, _) = new_send(&alice, "lien d'Alice", None, None, 3600);
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&send)
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );

    // Mauvais mot de passe : refusé.
    status!(delete(&alice, "pas-le-bon").await, StatusCode::UNAUTHORIZED);
    // Bob perdrait son propriétaire : refusé, et le vault est nommé.
    let body = status!(delete(&alice, "pw-alice").await, StatusCode::CONFLICT);
    assert!(body.contains("owns_shared_vaults") && body.contains(&shared.id.to_string()));

    // Propriété transférée à Bob : la suppression passe.
    status!(
        alice
            .req(
                reqwest::Method::POST,
                &format!("/vaults/{}/members/{}/transfer", shared.id, bob.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(delete(&alice, "pw-alice").await, StatusCode::NO_CONTENT);

    // Alice n'existe plus : ni connexion, ni session.
    assert_eq!(
        User::login(&server, "alice@t.io", "pw-alice").await.err().map(|e| e.0),
        Some(StatusCode::UNAUTHORIZED)
    );
    status!(
        alice.req(reqwest::Method::GET, "/sync").send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    // Son vault personnel et son lien ont disparu ; le vault d'équipe reste à
    // Bob, avec l'item.
    let (vaults,): (i64,) = sqlx::query_as("SELECT count(*) FROM vaults")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(vaults, 2, "les vaults personnel et d'équipe de Bob");
    let (sends,): (i64,) = sqlx::query_as("SELECT count(*) FROM sends")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(sends, 0);
    let sync = bob.sync().await;
    let team = sync
        .vaults
        .iter()
        .find(|v| v.id == shared.id)
        .expect("le vault d'équipe reste à Bob");
    assert_eq!(team.role, Role::Owner);
    let page: ItemsPage = bob.get(&format!("/vaults/{}/items", shared.id)).await;
    assert_eq!(page.items.len(), 1);
    // Le journal du vault garde l'histoire, sans l'adresse IP d'Alice.
    let (with_ip,): (i64,) = sqlx::query_as("SELECT count(*) FROM audit_log WHERE actor_id = $1 AND ip IS NOT NULL")
        .bind(alice.profile.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(with_ip, 0);
    let audit: Vec<serde_json::Value> = bob.get(&format!("/vaults/{}/audit", shared.id)).await;
    assert!(
        audit
            .iter()
            .any(|e| e["action"] == "vault.create" && e["actor_email"].is_null())
    );
    server.stop().await;
}

/// Une demande d'inscription complète, pour les cas où elle doit échouer.
fn register_request(email: &str) -> RegisterRequest {
    let (m, a) = gc::create_account("pw-x").unwrap();
    let k = gc::SymmetricKey::random();
    let pid = Uuid::new_v4();
    RegisterRequest {
        email: email.into(),
        kdf: m.kdf,
        kdf_salt: m.kdf_salt,
        auth_key: m.auth_key,
        protected_user_key: m.protected_user_key,
        public_key: m.public_key,
        protected_private_key: m.protected_private_key,
        personal_vault: CreateVaultRequest {
            id: pid,
            name_enc: gc::seal_vault_name(&k, &pid.to_string(), "P").unwrap(),
            wrapped_vault_key: gc::wrap_vault_key(&a.keypair, &a.keypair.public, &pid.to_string(), &k).unwrap(),
        },
        device_name: None,
    }
}

/// Ajoute `member` au vault partagé de `owner`, avec la vraie enveloppe.
async fn add_member(owner: &User, vault: &Vault, key: &gc::SymmetricKey, member: &User, role: Role) {
    let lookup: UserLookupResponse = owner.get(&format!("/users/lookup?email={}", member.email)).await;
    let pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();
    status!(
        owner
            .req(reqwest::Method::POST, &format!("/vaults/{}/members", vault.id))
            .json(&AddMemberRequest {
                user_id: member.profile.id,
                role,
                wrapped_vault_key: gc::wrap_vault_key(&owner.account.keypair, &pk, &vault.id.to_string(), key).unwrap(),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn server_admin_accounts_quotas_and_registrations() {
    let Some(server) = TestServer::start(RegistrationMode::InviteOnly).await else {
        return;
    };
    let db = server.db().await;
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    assert!(!alice.profile.is_admin);
    // Pas encore administratrice : rien.
    let body = status!(
        alice.req(reqwest::Method::GET, "/admin/overview").send().await.unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("\"forbidden\""), "{body}");

    // Le rôle se donne depuis le shell du serveur, pas par l'API.
    assert!(
        !guivault_server::admin::set_admin(&db, "personne@t.io", true)
            .await
            .unwrap()
    );
    assert!(
        guivault_server::admin::set_admin(&db, "Alice@t.io", true)
            .await
            .unwrap()
    );
    assert_eq!(guivault_server::admin::list(&db).await.unwrap(), vec!["alice@t.io"]);
    let me: UserProfile = alice.get("/users/me").await;
    assert!(me.is_admin);

    // Inscriptions : Bob n'a ni invitation de vault ni place dans la liste
    // blanche ; l'administratrice lui ouvre la porte, qui sert une fois.
    let body = status!(
        Client::new()
            .post(format!("{}/auth/register", server.base))
            .json(&register_request("bob@t.io"))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("invitation_required"), "{body}");
    for email in ["bob@t.io", "carol@t.io"] {
        status!(
            alice
                .req(reqwest::Method::POST, "/admin/registrations")
                .json(&CreateRegistrationInvite {
                    email: email.into(),
                    days: Some(3),
                })
                .send()
                .await
                .unwrap(),
            StatusCode::CREATED
        );
    }
    let body = status!(
        alice
            .req(reqwest::Method::POST, "/admin/registrations")
            .json(&CreateRegistrationInvite {
                email: "alice@t.io".into(),
                days: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("email_taken"));
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let carol = User::register(&server, "carol@t.io", "pw-carol").await;
    let open: Vec<RegistrationInvite> = alice.get("/admin/registrations").await;
    assert!(open.is_empty(), "consommées à l'inscription : {open:?}");

    // Un peu de contenu : un vault partagé de Bob où Carol écrit.
    let (team, team_key) = bob.create_vault("Équipe").await;
    add_member(&bob, &team, &team_key, &carol, Role::Writer).await;
    status!(
        bob.put_item(team.id, &team_key, Uuid::new_v4(), "note", "consignes", None)
            .await,
        StatusCode::CREATED
    );

    let users: Vec<AdminUserInfo> = alice.get("/admin/users").await;
    assert_eq!(users.len(), 3);
    let b = users.iter().find(|u| u.email == "bob@t.io").unwrap();
    assert_eq!((b.vaults_owned, b.vaults_joined, b.items), (2, 0, 1));
    assert!(b.storage_bytes > 0 && b.active_sessions == 1 && b.last_seen_at.is_some());
    assert_eq!(b.effective_quota_bytes, 0, "aucun quota par défaut");
    let c = users.iter().find(|u| u.email == "carol@t.io").unwrap();
    assert_eq!((c.vaults_owned, c.vaults_joined, c.items), (1, 1, 0));
    let overview: AdminOverview = alice.get("/admin/overview").await;
    assert_eq!((overview.users, overview.admins, overview.shared_vaults), (3, 1, 1));

    // Quota : le vault d'équipe compte pour Bob, son propriétaire — même
    // quand c'est Carol qui écrit.
    let body = status!(
        alice
            .req(reqwest::Method::PUT, &format!("/admin/users/{}/quota", bob.profile.id))
            .json(&SetQuotaRequest {
                quota_bytes: Some(b.storage_bytes as u64 + 200),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let b: AdminUserInfo = serde_json::from_str(&body).unwrap();
    assert_eq!(b.effective_quota_bytes, b.storage_bytes as u64 + 200);
    status!(
        carol
            .put_item(team.id, &team_key, Uuid::new_v4(), "note", "court", None)
            .await,
        StatusCode::CREATED
    );
    let big = "x".repeat(400);
    let body = status!(
        carol
            .put_item(team.id, &team_key, Uuid::new_v4(), "note", &big, None)
            .await,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert!(body.contains("quota_exceeded") && body.contains("\"quota\""), "{body}");
    // Le vault personnel de Carol n'est pas concerné.
    let carol_personal = carol
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.kind == VaultKind::Personal)
        .unwrap();
    let carol_key = carol.vault_key(&carol_personal);
    status!(
        carol
            .put_item(carol_personal.id, &carol_key, Uuid::new_v4(), "note", &big, None)
            .await,
        StatusCode::CREATED
    );
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/admin/users/{}/quota", bob.profile.id))
            .json(&SetQuotaRequest { quota_bytes: None })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    status!(
        carol
            .put_item(team.id, &team_key, Uuid::new_v4(), "note", &big, None)
            .await,
        StatusCode::CREATED
    );

    // Désactiver : sessions coupées, connexion refusée en le disant (le mot
    // de passe une fois prouvé), puis réactiver.
    let body = status!(
        alice
            .req(
                reqwest::Method::POST,
                &format!("/admin/users/{}/disable", alice.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("self_action"));
    let body = status!(
        alice
            .req(
                reqwest::Method::POST,
                &format!("/admin/users/{}/disable", bob.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let b: AdminUserInfo = serde_json::from_str(&body).unwrap();
    assert!(b.disabled_at.is_some() && b.active_sessions == 0);
    status!(
        bob.req(reqwest::Method::GET, "/sync").send().await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let (st, body) = User::login(&server, "bob@t.io", "pw-bob").await.err().unwrap();
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(body.contains("account_disabled"), "{body}");
    let (st, body) = User::login(&server, "bob@t.io", "mauvais").await.err().unwrap();
    assert_eq!(
        st,
        StatusCode::UNAUTHORIZED,
        "sans le mot de passe, rien de plus : {body}"
    );
    status!(
        alice
            .req(
                reqwest::Method::POST,
                &format!("/admin/users/{}/enable", bob.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let bob = User::login(&server, "bob@t.io", "pw-bob").await.unwrap();

    // Un autre administrateur est intouchable depuis l'API.
    guivault_server::admin::set_admin(&db, "carol@t.io", true)
        .await
        .unwrap();
    let body = status!(
        alice
            .req(
                reqwest::Method::POST,
                &format!("/admin/users/{}/disable", carol.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("target_is_admin"));
    guivault_server::admin::set_admin(&db, "carol@t.io", false)
        .await
        .unwrap();

    // Supprimer Bob : son vault personnel part, le vault d'équipe passe à
    // Carol (seule autre membre), avec ses items.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/admin/users/{}", bob.profile.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let team_now = carol
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.id == team.id)
        .expect("le vault reste");
    assert_eq!(team_now.role, Role::Owner);
    let page: ItemsPage = carol.get(&format!("/vaults/{}/items", team.id)).await;
    assert_eq!(page.items.len(), 3);
    assert!(User::login(&server, "bob@t.io", "pw-bob").await.is_err());
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'admin.%' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(
        actions,
        vec![
            "admin.grant",
            "admin.registration_open",
            "admin.registration_open",
            "admin.user_quota",
            "admin.user_quota",
            "admin.user_disable",
            "admin.user_enable",
            "admin.grant",
            "admin.revoke",
            "admin.user_delete",
        ]
    );
    server.stop().await;
}

#[tokio::test]
async fn ip_allow_lists_for_the_server_and_its_administration() {
    // Tout le serveur fermé à 127.0.0.1 : ni l'API, ni l'interface — la
    // sonde de santé seule répond.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.allowed_ips = guivault_server::config::IpAllowList::parse("X", "10.0.0.0/8").unwrap();
    })
    .await
    else {
        return;
    };
    let http = Client::new();
    let root = server.base.trim_end_matches("/api/v1").to_string();
    status!(
        http.get(format!("{}/health", server.base)).send().await.unwrap(),
        StatusCode::OK
    );
    let body = status!(
        http.post(format!("{}/auth/prelogin", server.base))
            .json(&PreloginRequest { email: "a@t.io".into() })
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("ip_not_allowed"), "{body}");
    status!(
        http.get(format!("{root}/")).send().await.unwrap(),
        StatusCode::FORBIDDEN
    );
    server.stop().await;

    // Derrière un proxy de confiance, c'est l'adresse du client qui compte.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.allowed_ips = guivault_server::config::IpAllowList::parse("X", "10.0.0.0/8").unwrap();
        c.trust_proxy = guivault_server::config::TrustProxy::parse("127.0.0.1").unwrap();
    })
    .await
    else {
        return;
    };
    for (xff, expected) in [("10.1.2.3", StatusCode::OK), ("192.0.2.9", StatusCode::FORBIDDEN)] {
        status!(
            http.post(format!("{}/auth/prelogin", server.base))
                .header("x-forwarded-for", xff)
                .json(&PreloginRequest { email: "a@t.io".into() })
                .send()
                .await
                .unwrap(),
            expected
        );
    }
    server.stop().await;

    // L'administration seule restreinte : le reste répond, `/admin` non —
    // même pour un administrateur.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.admin_allowed_ips = guivault_server::config::IpAllowList::parse("X", "10.0.0.0/8").unwrap();
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    guivault_server::admin::set_admin(&server.db().await, "alice@t.io", true)
        .await
        .unwrap();
    alice.sync().await;
    let body = status!(
        alice.req(reqwest::Method::GET, "/admin/users").send().await.unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("ip_not_allowed"), "{body}");
    server.stop().await;
}

/// Décompresse une sauvegarde, applique `edit` à ses lignes, recompresse.
fn tamper(src: &std::path::Path, dst: &std::path::Path, edit: impl FnOnce(&mut Vec<String>)) {
    use std::io::{Read, Write};
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(src).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    edit(&mut lines);
    let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(dst).unwrap(), flate2::Compression::fast());
    for l in &lines {
        writeln!(gz, "{l}").unwrap();
    }
    gz.finish().unwrap();
}

#[tokio::test]
async fn backups_are_verified_by_restoring_them() {
    use guivault_server::backup::{self, Trigger, Verified};
    use guivault_server::config::BackupConfig;
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    // Un peu de tout : deux comptes, un vault partagé, des items dont un
    // modifié (historique), un lien de partage.
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let (team, team_key) = alice.create_vault("Équipe").await;
    add_member(&alice, &team, &team_key, &bob, Role::Writer).await;
    let note = Uuid::new_v4();
    let body = status!(
        alice.put_item(team.id, &team_key, note, "note", "v1", None).await,
        StatusCode::CREATED
    );
    let item: Item = serde_json::from_str(&body).unwrap();
    status!(
        alice
            .put_item(team.id, &team_key, note, "note", "consignes v2", Some(item.revision))
            .await,
        StatusCode::OK
    );
    let (send, _) = new_send(&alice, "à transmettre", None, None, 3600);
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&send)
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let db = server.db().await;
    let dir = std::env::temp_dir().join(format!("guivault-backups-{}", Uuid::new_v4()));
    let (scratch_url, scratch) = server.fresh_database().await;
    let cfg = BackupConfig {
        dir: dir.clone(),
        interval: Duration::from_secs(3600),
        keep: 2,
        verify_database_url: Some(scratch_url.clone()),
    };

    // Écrite, relue, restaurée dans la base d'essai et re-sauvegardée à
    // l'identique.
    let out = backup::run(&db, &cfg, &server.db_url(), Trigger::Shell).await.unwrap();
    assert_eq!(out.verified, Verified::Restore);
    assert_eq!(out.summary.tables["users"].rows, 2);
    assert_eq!(out.summary.tables["item_versions"].rows, 1);
    assert_eq!(out.summary.tables["sends"].rows, 1);
    let (verified, error, rows): (Option<String>, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT verified, error, row_count FROM backup_runs WHERE id = $1")
            .bind(out.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!((verified.as_deref(), error), (Some("restore"), None));
    assert_eq!(rows, Some(out.summary.rows() as i64));
    // La base d'essai de nouveau vérifiable (marquée) : un second passage passe.
    backup::restore_check(&scratch_url, &out.path, &out.summary)
        .await
        .unwrap();
    // Un serveur tournant sur la base, pas celle d'essai.
    let err = backup::run(
        &db,
        &BackupConfig {
            verify_database_url: Some(server.db_url()),
            ..cfg.clone()
        },
        &server.db_url(),
        Trigger::Shell,
    )
    .await
    .unwrap_err();
    assert!(format!("{err:#}").contains("base du serveur"), "{err:#}");

    // Restaurée pour de vrai, puis servie : Alice se connecte avec son mot
    // de passe et relit son vault.
    let (restored_url, restored) = server.fresh_database().await;
    let pool = sqlx::PgPool::connect(&restored_url).await.unwrap();
    backup::restore(&pool, &out.path, true).await.unwrap();
    let err = backup::restore(&pool, &out.path, true).await.unwrap_err();
    assert!(format!("{err:#}").contains("contient déjà des données"), "{err:#}");
    pool.close().await;
    let url = restored_url.clone();
    let again = TestServer::start_with(RegistrationMode::Open, move |c| c.database_url = url)
        .await
        .unwrap();
    let alice2 = User::login(&again, "alice@t.io", "pw-alice").await.unwrap();
    let v = alice2
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.id == team.id)
        .unwrap();
    let key = alice2.vault_key(&v);
    let page: ItemsPage = alice2.get(&format!("/vaults/{}/items", team.id)).await;
    assert_eq!(alice2.open_item(&key, &page.items[0]), "consignes v2");
    let versions: Vec<ItemVersion> = alice2.get(&format!("/vaults/{}/items/{note}/versions", team.id)).await;
    let v1 = gc::open_item(
        &key,
        &team.id.to_string(),
        &note.to_string(),
        "note",
        &versions[0].ciphertext,
    )
    .unwrap();
    assert_eq!(v1, b"v1");
    // Le journal reprend après sa plus grande ligne.
    status!(
        alice2
            .put_item(team.id, &key, Uuid::new_v4(), "note", "après", None)
            .await,
        StatusCode::CREATED
    );
    again.stop().await;

    // Tronquée, altérée, sans fin, ou pas une sauvegarde : refusée.
    let bad = dir.join("mauvaise.jsonl.gz");
    let bytes = std::fs::read(&out.path).unwrap();
    std::fs::write(&bad, &bytes[..bytes.len() / 2]).unwrap();
    assert!(backup::verify_file(&bad).is_err(), "tronquée");
    tamper(&out.path, &bad, |lines| {
        let l = lines.iter_mut().find(|l| l.starts_with("items\t")).unwrap();
        *l = l.replacen("\"note\"", "\"nota\"", 1);
    });
    let err = backup::verify_file(&bad).unwrap_err().to_string();
    assert!(err.contains("« items »") && err.contains("altéré"), "{err}");
    tamper(&out.path, &bad, |lines| {
        lines.pop();
    });
    let err = backup::verify_file(&bad).unwrap_err().to_string();
    assert!(err.contains("tronquée"), "{err}");
    tamper(&out.path, &bad, |lines| {
        let i = lines.iter().position(|l| l.starts_with("sends\t")).unwrap();
        let l = lines.remove(i);
        lines.insert(1, l);
    });
    let err = backup::verify_file(&bad).unwrap_err().to_string();
    assert!(err.contains("hors d'ordre"), "{err}");
    std::fs::write(&bad, b"pas du tout une sauvegarde").unwrap();
    assert!(backup::verify_file(&bad).is_err());
    std::fs::remove_file(&bad).unwrap();

    // Une base d'essai qui contient autre chose n'est pas effacée.
    let (other_url, other) = server.fresh_database().await;
    let other_pool = sqlx::PgPool::connect(&other_url).await.unwrap();
    sqlx::raw_sql("CREATE TABLE compta (x int); INSERT INTO compta VALUES (42)")
        .execute(&other_pool)
        .await
        .unwrap();
    let err = backup::restore_check(&other_url, &out.path, &out.summary)
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("refus de l'effacer"), "{err:#}");
    let (kept,): (i32,) = sqlx::query_as("SELECT x FROM compta")
        .fetch_one(&other_pool)
        .await
        .unwrap();
    assert_eq!(kept, 42);
    // Une table inconnue des sauvegardes les fait échouer plutôt que de
    // l'oublier.
    backup::migrate_to(&other_pool, 6).await.unwrap();
    let err = backup::dump(&other_pool, &mut std::io::sink()).await.unwrap_err();
    assert!(err.to_string().contains("« compta »"), "{err}");
    sqlx::query("DROP TABLE compta").execute(&other_pool).await.unwrap();

    // Une sauvegarde d'un schéma plus ancien (6) se restaure, puis monte.
    sqlx::query(
        "INSERT INTO users (id, email, kdf_m_cost, kdf_t_cost, kdf_p_cost, kdf_salt, auth_hash,
                            protected_user_key, public_key, protected_private_key)
         VALUES ($1, 'ancien@t.io', 65536, 3, 1, '\\x00', 'x', '\\x01', '\\x02', '\\x03')",
    )
    .bind(Uuid::new_v4())
    .execute(&other_pool)
    .await
    .unwrap();
    let old = dir.join("ancienne.jsonl.gz");
    let summary = backup::create_file(&other_pool, &old).await.unwrap();
    assert_eq!(summary.header.schema, 6);
    assert!(!summary.header.tables.contains(&"registration_invites".to_string()));
    other_pool.close().await;
    let (up_url, up) = server.fresh_database().await;
    let up_pool = sqlx::PgPool::connect(&up_url).await.unwrap();
    backup::restore(&up_pool, &old, true).await.unwrap();
    let (email, is_admin): (String, bool) = sqlx::query_as("SELECT email::text, is_admin FROM users")
        .fetch_one(&up_pool)
        .await
        .unwrap();
    assert_eq!((email.as_str(), is_admin), ("ancien@t.io", false));
    let latest: i64 = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
        .fetch_one(&up_pool)
        .await
        .unwrap();
    assert_eq!(
        latest,
        guivault_server::MIGRATOR.iter().map(|m| m.version).max().unwrap()
    );
    up_pool.close().await;
    std::fs::remove_file(&old).unwrap();

    // Une seule à la fois ; et on n'en garde que `keep`.
    let quick = BackupConfig {
        verify_database_url: None,
        ..cfg.clone()
    };
    let mut holder = db.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(backup::LOCK_KEY)
        .execute(&mut *holder)
        .await
        .unwrap();
    assert!(backup::running(&db).await.unwrap());
    let err = backup::run(&db, &quick, &server.db_url(), Trigger::Shell)
        .await
        .unwrap_err();
    assert!(err.downcast_ref::<backup::Busy>().is_some(), "{err:#}");
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(backup::LOCK_KEY)
        .execute(&mut *holder)
        .await
        .unwrap();
    drop(holder);
    for _ in 0..2 {
        backup::run(&db, &quick, &server.db_url(), Trigger::Schedule)
            .await
            .unwrap();
    }
    let files = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(files, 2, "rétention : 2 gardées sur 3");

    // Une base d'essai qui n'existe pas encore est créée à côté.
    let missing = format!("guivault_t_{}", Uuid::new_v4().simple());
    let mut missing_url = url::Url::parse(&server.db_url()).unwrap();
    missing_url.set_path(&missing);
    let out = backup::run(
        &db,
        &BackupConfig {
            verify_database_url: Some(missing_url.to_string()),
            keep: 10,
            ..cfg.clone()
        },
        &server.db_url(),
        Trigger::Schedule,
    )
    .await
    .unwrap();
    assert_eq!(out.verified, Verified::Restore);
    server.drop_database(&missing).await;

    for name in [&scratch, &restored, &other, &up] {
        server.drop_database(name).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    server.stop().await;
}

#[tokio::test]
async fn admin_starts_a_backup_and_follows_it() {
    use guivault_server::config::BackupConfig;
    let dir = std::env::temp_dir().join(format!("guivault-backups-{}", Uuid::new_v4()));
    let d = dir.clone();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| {
        c.backup = Some(BackupConfig {
            dir: d,
            interval: Duration::from_secs(24 * 3600),
            keep: 3,
            verify_database_url: None,
        })
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    guivault_server::admin::set_admin(&server.db().await, "alice@t.io", true)
        .await
        .unwrap();
    let st: BackupsStatus = alice.get("/admin/backups").await;
    assert!(st.enabled && !st.restore_check && st.runs.is_empty());
    assert_eq!((st.interval_hours, st.keep), (24, 3));
    status!(
        alice.req(reqwest::Method::POST, "/admin/backups").send().await.unwrap(),
        StatusCode::ACCEPTED
    );
    let mut done = None;
    for _ in 0..100 {
        let st: BackupsStatus = alice.get("/admin/backups").await;
        if let Some(r) = st.runs.first().filter(|r| r.finished_at.is_some()) {
            done = Some(r.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let run = done.expect("sauvegarde terminée");
    assert_eq!(run.triggered_by, "admin");
    assert_eq!((run.verified.as_deref(), run.error.as_deref()), (Some("file"), None));
    assert!(dir.join(run.file.unwrap()).exists());
    let _ = std::fs::remove_dir_all(&dir);
    server.stop().await;
}

/// Un serveur SMTP de test : accepte tout et garde chaque message brut.
struct FakeSmtp {
    url: String,
    mails: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeSmtp {
    async fn start() -> FakeSmtp {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("smtp://{}", listener.local_addr().unwrap());
        let mails = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = mails.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let store = store.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut lines = BufReader::new(r).lines();
                    w.write_all(b"220 faux ESMTP\r\n").await.unwrap();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let cmd = line.to_ascii_uppercase();
                        if cmd.starts_with("EHLO") {
                            w.write_all(b"250-faux\r\n250 8BITMIME\r\n").await.unwrap();
                        } else if cmd == "DATA" {
                            w.write_all(b"354 allez\r\n").await.unwrap();
                            let mut data = String::new();
                            while let Ok(Some(l)) = lines.next_line().await {
                                if l == "." {
                                    break;
                                }
                                data.push_str(l.strip_prefix('.').filter(|_| l.starts_with("..")).unwrap_or(&l));
                                data.push_str("\r\n");
                            }
                            store.lock().unwrap().push(data);
                            w.write_all(b"250 recu\r\n").await.unwrap();
                        } else if cmd == "QUIT" {
                            let _ = w.write_all(b"221 au revoir\r\n").await;
                            break;
                        } else {
                            w.write_all(b"250 OK\r\n").await.unwrap();
                        }
                    }
                });
            }
        });
        FakeSmtp { url, mails }
    }

    /// Attend au moins `n` messages (l'envoi part en arrière-plan).
    async fn wait(&self, n: usize) -> Vec<Received> {
        for _ in 0..100 {
            if self.mails.lock().unwrap().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.mails.lock().unwrap().iter().map(|m| Received::parse(m)).collect()
    }
}

/// Un message reçu, en-têtes et corps décodés (RFC 2047, quoted-printable,
/// base64 : ce que `lettre` choisit selon le texte).
#[derive(Debug)]
struct Received {
    to: String,
    subject: String,
    body: String,
}

impl Received {
    fn parse(raw: &str) -> Received {
        use base64::Engine;
        let b64 = |s: &str| {
            base64::engine::general_purpose::STANDARD
                .decode(s.split_whitespace().collect::<String>())
                .unwrap()
        };
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let mut headers: Vec<(String, String)> = Vec::new();
        for line in head.split("\r\n") {
            if line.starts_with([' ', '\t']) {
                // Dépliage (RFC 5322) : seul le saut de ligne disparaît.
                headers.last_mut().unwrap().1.push_str(line);
            } else if let Some((k, v)) = line.split_once(':') {
                headers.push((k.to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        let header = |k: &str| {
            headers
                .iter()
                .find(|(h, _)| h == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let qp = |s: &str, underscore: bool| {
            let s = s.replace("=\r\n", "");
            let bytes = s.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'='
                    && i + 2 < bytes.len()
                    && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
                {
                    out.push(b);
                    i += 3;
                    continue;
                }
                out.push(if underscore && bytes[i] == b'_' { b' ' } else { bytes[i] });
                i += 1;
            }
            out
        };
        // Mots encodés `=?utf-8?b?…?=` / `=?utf-8?q?…?=` : l'espace entre deux
        // d'entre eux ne compte pas, les autres si.
        let mut subject = Vec::new();
        let mut previous_encoded = None;
        for word in header("subject").split_whitespace() {
            let encoded = word.strip_prefix("=?").and_then(|w| w.strip_suffix("?="));
            if previous_encoded.is_some() && !(previous_encoded == Some(true) && encoded.is_some()) {
                subject.push(b' ');
            }
            match encoded {
                Some(enc) => {
                    let mut parts = enc.splitn(3, '?');
                    let (_, kind, data) = (parts.next(), parts.next().unwrap(), parts.next().unwrap());
                    subject.extend(if kind.eq_ignore_ascii_case("b") {
                        b64(data)
                    } else {
                        qp(data, true)
                    });
                }
                None => subject.extend(word.as_bytes()),
            }
            previous_encoded = Some(encoded.is_some());
        }
        let body = match header("content-transfer-encoding").to_ascii_lowercase().as_str() {
            "quoted-printable" => qp(body, false),
            "base64" => b64(body),
            _ => body.as_bytes().to_vec(),
        };
        Received {
            to: header("to"),
            subject: String::from_utf8(subject).unwrap(),
            body: String::from_utf8(body).unwrap().replace("\r\n", "\n"),
        }
    }
}

/// Connexion en se disant venir de `from` (derrière un proxy de confiance).
async fn login_from(server: &TestServer, email: &str, password: &str, from: &str) -> StatusCode {
    let http = Client::new();
    let pre: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest { email: email.into() })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lm = gc::prepare_login(password, &pre.kdf_salt, pre.kdf).unwrap();
    http.post(format!("{}/auth/login", server.base))
        .header("x-forwarded-for", from)
        .header("user-agent", "Firefox de test")
        .json(&LoginRequest {
            email: email.into(),
            auth_key: lm.auth_key.as_bytes().to_vec(),
            device_name: Some("portable".into()),
        })
        .send()
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn mail_goes_out_when_configured_and_never_blocks() {
    use guivault_server::config::{MailConfig, TrustProxy};
    let smtp = FakeSmtp::start().await;
    let url = smtp.url.clone();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| {
        c.trust_proxy = TrustProxy::parse("127.0.0.1").unwrap();
        c.mail = Some(MailConfig {
            smtp_url: url,
            from: "GuiVault <coffre@vault.test>".into(),
            public_url: Some("https://vault.test".into()),
        });
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    assert!(smtp.wait(1).await.is_empty(), "l'inscription n'envoie rien");
    // Les interfaces disent leur langue : les e-mails la suivent.
    for u in [&alice, &bob] {
        status!(
            u.req(reqwest::Method::PUT, "/users/me/language")
                .json(&LanguageRequest { language: "fr".into() })
                .send()
                .await
                .unwrap(),
            StatusCode::NO_CONTENT
        );
    }

    // Une invitation vers quelqu'un qui n'a pas de compte.
    let (team, _) = alice.create_vault("Équipe").await;
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", team.id))
            .json(&CreateInvitationRequest {
                email: "carol@t.io".into(),
                role: Role::Writer,
                wrapped_vault_key: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let mails = smtp.wait(1).await;
    let m = &mails[0];
    assert_eq!(m.to, "carol@t.io");
    // Carol n'a pas de compte : sa langue est inconnue, elle reçoit les deux.
    assert_eq!(
        m.subject,
        "alice@t.io vous invite dans un vault GuiVault · alice@t.io invites you to a GuiVault vault"
    );
    assert!(
        m.body.contains("rôle « éditeur »")
            && m.body.contains("créez-le avec cette adresse")
            && m.body.contains("“editor” role")
            && m.body.find("rôle « éditeur »") < m.body.find("“editor” role"),
        "{}",
        m.body
    );
    assert!(
        m.body.contains("https://vault.test") && m.body.contains("empreinte"),
        "{}",
        m.body
    );
    assert!(!m.body.contains("Équipe"), "jamais le nom d'un vault (chiffré)");

    // Connexion depuis une adresse inconnue : alerte ; la même ensuite, ou
    // celle de l'inscription : rien.
    assert_eq!(
        login_from(&server, "alice@t.io", "pw-alice", "203.0.113.7").await,
        StatusCode::OK
    );
    let mails = smtp.wait(2).await;
    let m = &mails[1];
    assert_eq!(
        (m.to.as_str(), m.subject.as_str()),
        ("alice@t.io", "Nouvelle connexion à votre compte GuiVault")
    );
    assert!(m.body.contains("203.0.113.7") && m.body.contains("« portable »") && m.body.contains("Firefox de test"));
    assert_eq!(
        login_from(&server, "alice@t.io", "pw-alice", "203.0.113.7").await,
        StatusCode::OK
    );
    User::login(&server, "alice@t.io", "pw-alice").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(smtp.mails.lock().unwrap().len(), 2, "adresse déjà vue : pas d'alerte");

    // Accès d'urgence : chaque étape prévient l'autre partie.
    let personal = alice
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.kind == VaultKind::Personal)
        .unwrap();
    let lookup: UserLookupResponse = alice.get("/users/lookup?email=bob@t.io").await;
    let bob_pk = gc::PublicKey::try_from(lookup.public_key.as_slice()).unwrap();
    let envelope = EmergencyVaultKey {
        vault_id: personal.id,
        wrapped_vault_key: gc::wrap_emergency_key(
            &alice.account.keypair,
            &bob_pk,
            &personal.id.to_string(),
            &alice.vault_key(&personal),
        )
        .unwrap(),
    };
    let grant: EmergencyGrant = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/emergency")
            .json(&CreateEmergencyGrantRequest {
                grantee_id: bob.profile.id,
                wait_days: 3,
                vaults: vec![envelope],
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    ))
    .unwrap();
    for (who, action) in [(&bob, "accept"), (&bob, "request"), (&alice, "reject")] {
        status!(
            who.req(reqwest::Method::POST, &format!("/emergency/{}/{action}", grant.id))
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        );
    }
    let mails = smtp.wait(6).await;
    // Envoyés en arrière-plan après chaque action : deux actions rapprochées
    // (la demande, puis le refus) peuvent arriver dans l'autre ordre.
    let mut got: Vec<(&str, &str)> = mails[2..].iter().map(|m| (m.to.as_str(), m.subject.as_str())).collect();
    got.sort();
    let mut want = vec![
        ("bob@t.io", "alice@t.io vous désigne comme contact d'urgence"),
        ("alice@t.io", "bob@t.io a accepté d'être votre contact d'urgence"),
        ("alice@t.io", "bob@t.io demande l'accès d'urgence à votre coffre"),
        ("bob@t.io", "alice@t.io a refusé votre demande d'accès d'urgence"),
    ];
    want.sort();
    assert_eq!(got, want);
    let request = mails[2..]
        .iter()
        .find(|m| m.subject == "bob@t.io demande l'accès d'urgence à votre coffre")
        .unwrap();
    assert!(
        request.body.contains("Sans refus de votre part, il lui sera ouvert le"),
        "{}",
        request.body
    );

    // Nouvelle demande, puis le délai s'écoule sans réponse : les deux
    // parties sont prévenues par la tâche de fond — une seule fois.
    status!(
        bob.req(reqwest::Method::POST, &format!("/emergency/{}/request", grant.id))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let db = server.db().await;
    let background = guivault_server::app_state(server.config.clone(), db.clone());
    assert_eq!(
        guivault_server::routes::emergency::notify_opened(&background)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE emergency_grants SET requested_at = now() - interval '4 days' WHERE id = $1")
        .bind(grant.id)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        guivault_server::routes::emergency::notify_opened(&background)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        guivault_server::routes::emergency::notify_opened(&background)
            .await
            .unwrap(),
        0
    );
    let mails = smtp.wait(9).await;
    assert_eq!(mails[6].subject, "bob@t.io demande l'accès d'urgence à votre coffre");
    // Les deux avis partent ensemble : dans n'importe quel ordre.
    let mut got: Vec<(&str, &str)> = mails[7..9]
        .iter()
        .map(|m| (m.to.as_str(), m.subject.as_str()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            (
                "alice@t.io",
                "bob@t.io a maintenant accès à votre coffre (accès d'urgence)"
            ),
            ("bob@t.io", "L'accès d'urgence au coffre de alice@t.io vous est ouvert"),
        ]
    );

    // L'administration : état et e-mail d'essai.
    guivault_server::admin::set_admin(&server.db().await, "alice@t.io", true)
        .await
        .unwrap();
    let overview: AdminOverview = alice.get("/admin/overview").await;
    assert!(overview.mail_enabled && overview.mail_error.is_none());
    status!(
        alice
            .req(reqwest::Method::POST, "/admin/mail-test")
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let mails = smtp.wait(10).await;
    assert_eq!(mails[9].subject, "Essai d'envoi GuiVault");

    // L'interface d'Alice passe en anglais : ses e-mails aussi, en anglais
    // seulement.
    status!(
        alice
            .req(reqwest::Method::PUT, "/users/me/language")
            .json(&LanguageRequest { language: "en".into() })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        login_from(&server, "alice@t.io", "pw-alice", "198.51.100.9").await,
        StatusCode::OK
    );
    let mails = smtp.wait(11).await;
    let m = &mails[10];
    assert_eq!(m.subject, "New sign-in to your GuiVault account");
    assert!(
        m.body.contains("198.51.100.9") && m.body.contains("Sent by") && !m.body.contains("Quelqu'un"),
        "{}",
        m.body
    );
    server.stop().await;

    // SMTP qui accepte la connexion et ne répond jamais : un envoi attendu
    // bloquerait au moins 20 s (délai de `lettre`). L'invitation et la
    // connexion (qui déclencherait une alerte) répondent quand même.
    let hole = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hole_addr = hole.local_addr().unwrap();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| {
        c.trust_proxy = TrustProxy::parse("127.0.0.1").unwrap();
        c.mail = Some(MailConfig {
            smtp_url: format!("smtp://{hole_addr}"),
            from: "GuiVault <coffre@vault.test>".into(),
            public_url: None,
        });
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let (team, _) = alice.create_vault("Équipe").await;
    let started = std::time::Instant::now();
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/invitations", team.id))
            .json(&CreateInvitationRequest {
                email: "carol@t.io".into(),
                role: Role::Reader,
                wrapped_vault_key: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "l'envoi n'est jamais attendu"
    );
    assert_eq!(
        login_from(&server, "alice@t.io", "pw-alice", "198.51.100.4").await,
        StatusCode::OK
    );
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "l'alerte de connexion non plus"
    );
    server.stop().await;
    drop(hole);

    // SMTP injoignable : l'e-mail d'essai, lui, le dit.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| {
        c.mail = Some(MailConfig {
            smtp_url: format!("smtp://{closed}"),
            from: "GuiVault <coffre@vault.test>".into(),
            public_url: None,
        });
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    guivault_server::admin::set_admin(&server.db().await, "alice@t.io", true)
        .await
        .unwrap();
    let body = status!(
        alice
            .req(reqwest::Method::POST, "/admin/mail-test")
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_GATEWAY
    );
    assert!(body.contains("mail_failed"), "{body}");
    server.stop().await;

    // Réglage illisible : le serveur démarre quand même, sans e-mails, et le dit.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.mail = Some(MailConfig {
            smtp_url: "n'importe quoi".into(),
            from: "GuiVault <coffre@vault.test>".into(),
            public_url: None,
        });
    })
    .await
    else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    guivault_server::admin::set_admin(&server.db().await, "alice@t.io", true)
        .await
        .unwrap();
    let overview: AdminOverview = alice.get("/admin/overview").await;
    assert!(!overview.mail_enabled);
    assert!(overview.mail_error.unwrap().contains("GUIVAULT_SMTP_URL"));
    let body = status!(
        alice
            .req(reqwest::Method::POST, "/admin/mail-test")
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("mail_disabled"), "{body}");
    server.stop().await;
}

/// Écrit un item avec (ou sans) le manifeste qui l'accompagne.
/// Un vault copié d'ailleurs (coffre local, autre compte) : items, historique
/// et corbeille gardent leurs dates ; rien d'existant ne se réécrit ; le
/// manifeste de la source arrive avec le dernier lot et ferme l'import.
#[tokio::test]
async fn vault_import_keeps_history_trash_and_dates() {
    use chrono::{Duration as Days, Utc};
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| c.item_history = 3).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let bob = User::register(&server, "bob@t.io", "pw").await;
    // Le vault d'arrivée : même id et même clé que la source, enveloppe pour alice.
    let (vault, key) = alice.create_vault("Copié").await;
    let vid = vault.id;
    add_member(&alice, &vault, &key, &bob, Role::Admin).await;
    let seal =
        |id: Uuid, text: &str| gc::seal_item(&key, &vid.to_string(), &id.to_string(), "note", text.as_bytes()).unwrap();
    let open = |id: Uuid, ct: &[u8]| {
        String::from_utf8(gc::open_item(&key, &vid.to_string(), &id.to_string(), "note", ct).unwrap()).unwrap()
    };
    let at = |days: i64| Utc::now() - Days::days(days);
    let version = |id: Uuid, text: &str, written: i64, replaced: i64| ImportedVersion {
        item_type: "note".into(),
        ciphertext: seal(id, text),
        written_at: at(written),
        replaced_at: at(replaced),
    };
    let import = |user: &User, req: &ImportItemsRequest| {
        user.req(reqwest::Method::POST, &format!("/vaults/{vid}/import"))
            .json(req)
            .send()
    };

    // A : vivant, cinq versions précédentes (le serveur en garde trois).
    let a = Uuid::new_v4();
    let a_ct = seal(a, "a6");
    let item_a = ImportedItem {
        id: a,
        item_type: "note".into(),
        ciphertext: a_ct.clone(),
        created_at: at(100),
        updated_at: at(1),
        deleted_at: None,
        versions: (1..=5)
            .map(|n| version(a, &format!("a{n}"), 100 - n * 10, 90 - n * 10))
            .collect(),
    };
    let batch = ImportItemsRequest {
        items: vec![item_a.clone()],
        manifest: None,
    };

    // Seul le propriétaire importe — un admin non.
    status!(import(&bob, &batch).await.unwrap(), StatusCode::FORBIDDEN);
    let body = status!(import(&alice, &batch).await.unwrap(), StatusCode::OK);
    let res: ImportItemsResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(res.imported, 1);

    let page: ItemsPage = alice.get(&format!("/vaults/{vid}/items")).await;
    assert_eq!(page.revision, res.revision);
    let got = page.items.iter().find(|i| i.id == a).unwrap();
    assert_eq!(got.ciphertext, a_ct);
    assert!(
        (got.created_at - at(100)).num_seconds().abs() < 5,
        "date de création conservée"
    );
    let versions: Vec<ItemVersion> = alice.get(&format!("/vaults/{vid}/items/{a}/versions")).await;
    let texts: Vec<String> = versions.iter().map(|v| open(a, &v.ciphertext)).collect();
    assert_eq!(
        texts,
        ["a5", "a4", "a3"],
        "les trois plus récentes, la plus récente d'abord"
    );
    assert!(
        (versions[0].written_at - at(50)).num_seconds().abs() < 5,
        "date d'écriture conservée"
    );
    assert!(versions.iter().all(|v| v.revision < got.revision));

    // Rien d'existant ne se réécrit : le même lot une deuxième fois est refusé, et dit quoi.
    let body = status!(import(&alice, &batch).await.unwrap(), StatusCode::CONFLICT);
    assert!(body.contains("item_exists") && body.contains(&a.to_string()), "{body}");
    // … ni un item créé normalement.
    let c = Uuid::new_v4();
    status!(
        alice.put_item(vid, &key, c, "note", "c1", None).await,
        StatusCode::CREATED
    );
    let mut item_c = item_a.clone();
    item_c.id = c;
    item_c.ciphertext = seal(c, "c0");
    item_c.versions.clear();
    let body = status!(
        import(
            &alice,
            &ImportItemsRequest {
                items: vec![item_c],
                manifest: None
            }
        )
        .await
        .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("item_exists"), "{body}");

    // Lots mal formés.
    let b = Uuid::new_v4();
    let trashed = ImportedItem {
        id: b,
        item_type: "note".into(),
        ciphertext: vec![],
        created_at: at(40),
        updated_at: at(10),
        deleted_at: Some(at(10)),
        versions: vec![version(b, "b1", 40, 20), version(b, "b2", 20, 10)],
    };
    let mut bad = trashed.clone();
    bad.versions.clear();
    let body = status!(
        import(
            &alice,
            &ImportItemsRequest {
                items: vec![bad],
                manifest: None
            }
        )
        .await
        .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_import"), "{body}");
    let mut bad = item_a.clone();
    bad.id = Uuid::new_v4();
    bad.item_type = gc::MANIFEST_TYPE.into();
    let body = status!(
        import(
            &alice,
            &ImportItemsRequest {
                items: vec![bad],
                manifest: None
            }
        )
        .await
        .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_item_type"), "{body}");
    let body = status!(
        import(
            &alice,
            &ImportItemsRequest {
                items: vec![trashed.clone(), trashed.clone()],
                manifest: None
            }
        )
        .await
        .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_import"), "{body}");

    // Dernier lot : B à la corbeille (supprimé il y a dix jours), et le
    // manifeste de la source (A et C : ses chiffrés sont ceux d'ici).
    let page: ItemsPage = alice.get(&format!("/vaults/{vid}/items")).await;
    let c_ct = page.items.iter().find(|i| i.id == c).unwrap().ciphertext.clone();
    let manifest = gc::Manifest::of(
        7,
        [
            (a.to_string().as_str(), a_ct.as_slice()),
            (c.to_string().as_str(), c_ct.as_slice()),
        ],
    );
    let last = ImportItemsRequest {
        items: vec![trashed],
        manifest: Some(VaultManifest {
            ciphertext: gc::seal_manifest(&key, &vid.to_string(), &manifest).unwrap(),
            revision: 7,
        }),
    };
    status!(import(&alice, &last).await.unwrap(), StatusCode::OK);
    let trash: Vec<TrashedItem> = alice.get(&format!("/vaults/{vid}/trash")).await;
    assert_eq!(trash.len(), 1);
    assert_eq!(open(b, &trash[0].ciphertext), "b2");
    assert!(
        (trash[0].deleted_at - at(10)).num_seconds().abs() < 5,
        "date de suppression conservée"
    );
    let page: ItemsPage = alice.get(&format!("/vaults/{vid}/items")).await;
    let verified = verify_page(&key, vid, &page, None);
    assert!(verified.problems.is_empty(), "{:?}", verified.problems);
    assert_eq!(page.manifest.as_ref().unwrap().revision, 7);

    // Le vault a un manifeste : l'import est fermé.
    let mut more = item_a;
    more.id = Uuid::new_v4();
    more.ciphertext = seal(more.id, "x");
    more.versions.clear();
    let body = status!(
        import(
            &alice,
            &ImportItemsRequest {
                items: vec![more],
                manifest: None
            }
        )
        .await
        .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("import_closed"), "{body}");

    let db = server.db().await;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM audit_log WHERE action = 'vault.import' AND vault_id = $1")
        .bind(vid)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 2);
    server.stop().await;
}

async fn put_with_manifest(
    user: &User,
    vault: Uuid,
    key: &gc::SymmetricKey,
    item_id: Uuid,
    text: &str,
    base: Option<i64>,
    manifest: Option<ManifestWrite>,
) -> (reqwest::Response, Vec<u8>) {
    let ct = gc::seal_item(key, &vault.to_string(), &item_id.to_string(), "note", text.as_bytes()).unwrap();
    let resp = user
        .req(reqwest::Method::PUT, &format!("/vaults/{vault}/items/{item_id}"))
        .json(&PutItemRequest {
            item_type: "note".into(),
            ciphertext: ct.clone(),
            base_revision: base,
            manifest,
        })
        .send()
        .await
        .unwrap();
    (resp, ct)
}

/// Ce qu'un client vérifie après une lecture complète.
fn verify_page(key: &gc::SymmetricKey, vault: Uuid, page: &ItemsPage, seen: Option<i64>) -> gc::Verified {
    gc::verify_manifest(
        key,
        &vault.to_string(),
        page.manifest.as_ref().map(|m| (m.revision, m.ciphertext.as_slice())),
        page.items
            .iter()
            .filter(|i| !i.deleted)
            .map(|i| (i.id.to_string(), i.ciphertext.clone()))
            .collect::<Vec<_>>()
            .iter()
            .map(|(i, c)| (i.as_str(), c.as_slice()))
            .collect::<Vec<_>>(),
        seen,
    )
}

#[tokio::test]
async fn vault_manifest_is_written_with_every_change_and_catches_a_lying_server() {
    use gc::{Manifest, ManifestProblem};
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let (vault, key) = alice.create_vault("Équipe").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    let vid = vault.id.to_string();
    let seal = |m: &Manifest| gc::seal_manifest(&key, &vid, m).unwrap();

    // Un vault d'avant les manifestes : on y écrit comme avant.
    let a = Uuid::new_v4();
    let (r, ct_a) = put_with_manifest(&alice, vault.id, &key, a, "A", None, None).await;
    status!(r, StatusCode::CREATED);
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert!(page.manifest.is_none());
    let none: Option<VaultManifest> = alice.get(&format!("/vaults/{}/manifest", vault.id)).await;
    assert!(none.is_none());

    // Un client capable y met le manifeste, sur la révision qu'il a lue.
    let m1 = Manifest::of(1, [(a.to_string().as_str(), ct_a.as_slice())]);
    let put_manifest = |ciphertext: Vec<u8>, base_revision: i64, vault_revision: i64| {
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/manifest", vault.id))
            .json(&PutManifestRequest {
                ciphertext,
                base_revision,
                vault_revision,
            })
            .send()
    };
    status!(
        put_manifest(seal(&m1), 0, page.revision - 1).await.unwrap(),
        StatusCode::CONFLICT
    );
    let body = status!(
        bob.req(reqwest::Method::PUT, &format!("/vaults/{}/manifest", vault.id))
            .json(&PutManifestRequest {
                ciphertext: seal(&m1),
                base_revision: 0,
                vault_revision: page.revision,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(
        body.contains("forbidden"),
        "un lecteur n'écrit pas le manifeste : {body}"
    );
    let created: VaultManifest = serde_json::from_str(&status!(
        put_manifest(seal(&m1), 0, page.revision).await.unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert_eq!(created.revision, 1);

    // Désormais : pas d'écriture sans manifeste, ni sur une base dépassée.
    let b = Uuid::new_v4();
    let (r, _) = put_with_manifest(&alice, vault.id, &key, b, "B", None, None).await;
    assert!(status!(r, StatusCode::CONFLICT).contains("manifest_required"));
    let (_, ct_b) = put_with_manifest(&alice, vault.id, &key, b, "B", None, None).await;
    let mut m2 = m1.next(1);
    m2.put(&b.to_string(), &ct_b);
    let (r, ct_b) = {
        let ct = ct_b.clone();
        let resp = alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/items/{b}", vault.id))
            .json(&PutItemRequest {
                item_type: "note".into(),
                ciphertext: ct.clone(),
                base_revision: None,
                manifest: Some(ManifestWrite {
                    ciphertext: seal(&m2),
                    base_revision: 1,
                }),
            })
            .send()
            .await
            .unwrap();
        (resp, ct)
    };
    status!(r, StatusCode::CREATED);
    let c = Uuid::new_v4();
    let (r, _) = put_with_manifest(
        &alice,
        vault.id,
        &key,
        c,
        "C",
        None,
        Some(ManifestWrite {
            ciphertext: seal(&m2),
            base_revision: 1,
        }),
    )
    .await;
    let body = status!(r, StatusCode::CONFLICT);
    let conflict: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(conflict["code"], "manifest_conflict");
    assert_eq!(conflict["current"]["revision"], 2, "le manifeste courant est joint");
    // Un item ne se fait pas passer pour le manifeste.
    let r = alice
        .req(
            reqwest::Method::PUT,
            &format!("/vaults/{}/items/{}", vault.id, Uuid::nil()),
        )
        .json(&PutItemRequest {
            item_type: "manifest".into(),
            ciphertext: seal(&m2),
            base_revision: None,
            manifest: None,
        })
        .send()
        .await
        .unwrap();
    assert!(status!(r, StatusCode::BAD_REQUEST).contains("invalid_item_type"));

    // Ce que sert le serveur se vérifie, pour Alice comme pour Bob (lecteur).
    let page: ItemsPage = bob.get(&format!("/vaults/{}/items", vault.id)).await;
    let v = verify_page(&key, vault.id, &page, Some(1));
    assert!(v.problems.is_empty(), "{:?}", v.problems);
    assert_eq!(v.manifest.unwrap(), m2);

    // Supprimer : sans manifeste, refusé ; avec, le manifeste perd l'item.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{a}", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    let mut m3 = m2.next(2);
    m3.remove(&a.to_string());
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{a}", vault.id))
            .json(&DeleteItemRequest {
                manifest: Some(ManifestWrite {
                    ciphertext: seal(&m3),
                    base_revision: 2,
                }),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert!(verify_page(&key, vault.id, &page, Some(3)).problems.is_empty());

    // Un serveur qui ment — simulé en touchant la base.
    let db = server.db().await;
    let manifest_blob: Vec<u8> = sqlx::query_scalar("SELECT manifest FROM vaults WHERE id = $1")
        .bind(vault.id)
        .fetch_one(&db)
        .await
        .unwrap();
    // 1. Il rejoue l'ancienne version de B.
    let old_b = gc::seal_item(&key, &vid, &b.to_string(), "note", b"B d'avant").unwrap();
    sqlx::query("UPDATE items SET ciphertext = $3 WHERE vault_id = $1 AND id = $2")
        .bind(vault.id)
        .bind(b)
        .bind(&old_b)
        .execute(&db)
        .await
        .unwrap();
    // 2. Il ressuscite A.
    sqlx::query("UPDATE items SET deleted_at = NULL, ciphertext = $3 WHERE vault_id = $1 AND id = $2")
        .bind(vault.id)
        .bind(a)
        .bind(&ct_a)
        .execute(&db)
        .await
        .unwrap();
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(
        verify_page(&key, vault.id, &page, Some(3)).problems,
        vec![
            ManifestProblem::Altered { item_id: b.to_string() },
            ManifestProblem::Unexpected { item_id: a.to_string() },
        ]
    );
    // 3. Il retient B.
    sqlx::query("UPDATE items SET deleted_at = now() WHERE vault_id = $1 AND id = $2")
        .bind(vault.id)
        .bind(b)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE items SET deleted_at = now() WHERE vault_id = $1 AND id = $2")
        .bind(vault.id)
        .bind(a)
        .execute(&db)
        .await
        .unwrap();
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(
        verify_page(&key, vault.id, &page, Some(3)).problems,
        vec![ManifestProblem::Withheld { item_id: b.to_string() }]
    );
    // 4. Il ressert un ancien manifeste (et la révision qui va avec) : vu
    // d'ici, il a reculé.
    sqlx::query("UPDATE vaults SET manifest = $2, manifest_revision = 2 WHERE id = $1")
        .bind(vault.id)
        .bind(seal(&m2))
        .execute(&db)
        .await
        .unwrap();
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert!(
        verify_page(&key, vault.id, &page, Some(3))
            .problems
            .contains(&ManifestProblem::Rollback { counter: 2, seen: 3 })
    );
    // 5. Il ne sert plus de manifeste du tout.
    sqlx::query("UPDATE vaults SET manifest = NULL, manifest_revision = 0 WHERE id = $1")
        .bind(vault.id)
        .execute(&db)
        .await
        .unwrap();
    let page: ItemsPage = alice.get(&format!("/vaults/{}/items", vault.id)).await;
    assert_eq!(
        verify_page(&key, vault.id, &page, Some(3)).problems,
        vec![ManifestProblem::Missing { seen: 3 }]
    );
    // Remis en état (restauration « honnête »), pour la suite.
    sqlx::query("UPDATE items SET deleted_at = NULL, ciphertext = $3 WHERE vault_id = $1 AND id = $2")
        .bind(vault.id)
        .bind(b)
        .bind(&ct_b)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE vaults SET manifest = $2, manifest_revision = 3 WHERE id = $1")
        .bind(vault.id)
        .bind(&manifest_blob)
        .execute(&db)
        .await
        .unwrap();

    // La rotation de clé emporte le manifeste, re-scellé sous la nouvelle clé.
    let current: Vault = alice.get(&format!("/vaults/{}", vault.id)).await;
    let new_key = gc::SymmetricKey::random();
    let new_b = gc::seal_item(&new_key, &vid, &b.to_string(), "note", b"B").unwrap();
    let rotate = |manifest: Option<Vec<u8>>| RotateVaultKeyRequest {
        name_enc: gc::seal_vault_name(&new_key, &vid, "Équipe").unwrap(),
        members: [&alice, &bob]
            .iter()
            .map(|u| RotatedMemberKey {
                user_id: u.profile.id,
                wrapped_vault_key: gc::wrap_vault_key(
                    &alice.account.keypair,
                    &u.account.keypair.public,
                    &vid,
                    &new_key,
                )
                .unwrap(),
            })
            .collect(),
        items: vec![RotatedItem {
            id: b,
            ciphertext: new_b.clone(),
        }],
        versions: None,
        emergency: None,
        manifest,
        groups: None,
        base_revision: current.revision,
    };
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/rotate-key", vault.id))
            .json(&rotate(None))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("manifest_required"), "{body}");
    let m4 = Manifest::of(4, [(b.to_string().as_str(), new_b.as_slice())]);
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/rotate-key", vault.id))
            .json(&rotate(Some(gc::seal_manifest(&new_key, &vid, &m4).unwrap())))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let page: ItemsPage = bob.get(&format!("/vaults/{}/items", vault.id)).await;
    let v = verify_page(&new_key, vault.id, &page, Some(3));
    assert!(v.problems.is_empty(), "{:?}", v.problems);
    assert_eq!(page.manifest.unwrap().revision, 4);
    server.stop().await;
}

/// Une pièce jointe annoncée puis envoyée morceau par morceau (`docs/PIECES-JOINTES.md`).
async fn upload_attachment(user: &User, vault: Uuid, item: Uuid, id: Uuid, chunks: &[Vec<u8>]) -> reqwest::Response {
    let size: usize = chunks.iter().map(Vec::len).sum();
    let r = user
        .req(reqwest::Method::POST, &format!("/vaults/{vault}/attachments"))
        .json(&CreateAttachmentRequest {
            id,
            item_id: item,
            size: size as i64,
            chunks: chunks.len() as i32,
        })
        .send()
        .await
        .unwrap();
    if r.status() != StatusCode::CREATED {
        return r;
    }
    for (i, c) in chunks.iter().enumerate() {
        status!(
            user.req(
                reqwest::Method::PUT,
                &format!("/vaults/{vault}/attachments/{id}/chunks/{i}")
            )
            .body(c.clone())
            .send()
            .await
            .unwrap(),
            StatusCode::NO_CONTENT
        );
    }
    user.req(
        reqwest::Method::POST,
        &format!("/vaults/{vault}/attachments/{id}/complete"),
    )
    .send()
    .await
    .unwrap()
}

async fn download_attachment(user: &User, vault: Uuid, id: Uuid, count: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for i in 0..count {
        let r = user
            .req(
                reqwest::Method::GET,
                &format!("/vaults/{vault}/attachments/{id}/chunks/{i}"),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        out.push(r.bytes().await.unwrap().to_vec());
    }
    out
}

#[tokio::test]
async fn attachments_are_chunked_bounded_moved_and_cleaned() {
    const MIB: u64 = 1024 * 1024;
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| c.max_attachment_bytes = 3 * MIB).await
    else {
        return;
    };
    let h: HealthResponse = reqwest::get(format!("{}/health", server.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h.max_attachment_bytes, 3 * MIB);
    let alice = User::register(&server, "alice-att@test.local", "alice-pw").await;
    let bob = User::register(&server, "bob-att@test.local", "bob-pw").await;
    let personal = alice
        .sync()
        .await
        .vaults
        .into_iter()
        .find(|v| v.kind == VaultKind::Personal)
        .unwrap();
    let pkey = alice.vault_key(&personal);
    let item = Uuid::new_v4();
    status!(
        alice
            .put_item(personal.id, &pkey, item, "note", r#"{"kind":"note"}"#, None)
            .await,
        StatusCode::CREATED
    );

    // 2,5 Mio en trois morceaux, sous une clé propre à la pièce jointe.
    let data: Vec<u8> = (0..(5 * MIB / 2) as usize).map(|i| (i * 31 % 251) as u8).collect();
    let fkey = gc::SymmetricKey::random();
    let aid = Uuid::new_v4();
    let chunks = gc::seal_attachment(&fkey, &aid.to_string(), &data).unwrap();
    assert_eq!(chunks.len(), 3);
    let size: usize = chunks.iter().map(Vec::len).sum();
    let announce = |id: Uuid, item: Uuid, size: i64, chunks: i32| {
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/attachments", personal.id))
            .json(&CreateAttachmentRequest {
                id,
                item_id: item,
                size,
                chunks,
            })
            .send()
    };
    // Incohérente, trop grosse, pour un item qui n'existe pas : refusée.
    status!(
        announce(aid, item, size as i64, 2).await.unwrap(),
        StatusCode::BAD_REQUEST
    );
    status!(
        announce(aid, item, (4 * MIB) as i64, 4).await.unwrap(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    status!(
        announce(aid, Uuid::new_v4(), size as i64, 3).await.unwrap(),
        StatusCode::NOT_FOUND
    );

    // Annoncée, deux morceaux sur trois : ni terminée, ni servie.
    status!(announce(aid, item, size as i64, 3).await.unwrap(), StatusCode::CREATED);
    for (i, chunk) in chunks.iter().enumerate().take(2) {
        status!(
            alice
                .req(
                    reqwest::Method::PUT,
                    &format!("/vaults/{}/attachments/{aid}/chunks/{i}", personal.id)
                )
                .body(chunk.clone())
                .send()
                .await
                .unwrap(),
            StatusCode::NO_CONTENT
        );
    }
    let path = |v: Uuid, rest: &str| format!("/vaults/{v}/attachments/{aid}{rest}");
    let body = status!(
        alice
            .req(reqwest::Method::POST, &path(personal.id, "/complete"))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("attachment_incomplete"), "{body}");
    status!(
        alice
            .req(reqwest::Method::GET, &path(personal.id, "/chunks/0"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    status!(
        alice
            .req(reqwest::Method::PUT, &path(personal.id, "/chunks/2"))
            .body(chunks[2].clone())
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let done: Attachment = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, &path(personal.id, "/complete"))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert!(done.complete && done.size == size as i64 && done.chunks == 3);
    // Terminée : plus de morceau accepté, et rien pour qui n'est pas membre.
    status!(
        alice
            .req(reqwest::Method::PUT, &path(personal.id, "/chunks/0"))
            .body(chunks[0].clone())
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    status!(
        bob.req(reqwest::Method::GET, &path(personal.id, "/chunks/0"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    let got = download_attachment(&alice, personal.id, aid, 3).await;
    assert_eq!(gc::open_attachment(&fkey, &aid.to_string(), &got).unwrap(), data);
    let listed: Vec<Attachment> = alice
        .get(&format!("/vaults/{}/attachments?item_id={item}", personal.id))
        .await;
    assert_eq!(listed, vec![done.clone()]);

    // L'item part dans un vault partagé : la pièce jointe suit, sans rien
    // re-chiffrer.
    let (shared, skey) = alice.create_vault("Équipe").await;
    status!(
        alice
            .put_item(shared.id, &skey, item, "note", r#"{"kind":"note"}"#, None)
            .await,
        StatusCode::CREATED
    );
    let moved: Attachment = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, &path(personal.id, "/move"))
            .json(&MoveAttachmentRequest {
                vault_id: shared.id,
                item_id: item
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert_eq!(moved.vault_id, shared.id);
    let got = download_attachment(&alice, shared.id, aid, 3).await;
    assert_eq!(gc::open_attachment(&fkey, &aid.to_string(), &got).unwrap(), data);
    status!(
        alice
            .req(reqwest::Method::GET, &path(personal.id, "/chunks/0"))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );

    // Le quota compte les pièces jointes.
    let db = server.db().await;
    sqlx::query("UPDATE users SET quota_bytes = $1 WHERE id = $2")
        .bind((3 * MIB) as i64)
        .bind(alice.profile.id)
        .execute(&db)
        .await
        .unwrap();
    let big = gc::seal_attachment(&fkey, &Uuid::new_v4().to_string(), &vec![0u8; MIB as usize]).unwrap();
    let r = upload_attachment(&alice, shared.id, item, Uuid::new_v4(), &big).await;
    assert_eq!(r.status(), StatusCode::INSUFFICIENT_STORAGE);
    sqlx::query("UPDATE users SET quota_bytes = NULL WHERE id = $1")
        .bind(alice.profile.id)
        .execute(&db)
        .await
        .unwrap();

    // Supprimé, l'item garde sa pièce jointe le temps de la corbeille ; purgé,
    // elle part avec lui.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{item}", shared.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let listed: Vec<Attachment> = alice.get(&format!("/vaults/{}/attachments", shared.id)).await;
    assert_eq!(listed.len(), 1);
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/trash/{item}", shared.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let listed: Vec<Attachment> = alice.get(&format!("/vaults/{}/attachments", shared.id)).await;
    assert!(listed.is_empty());

    // Un envoi resté incomplet un jour, ou rattaché à un item qui n'existe
    // plus : effacé à la tournée horaire. Une pièce jointe en règle reste.
    let item2 = Uuid::new_v4();
    status!(
        alice
            .put_item(personal.id, &pkey, item2, "note", r#"{"kind":"note"}"#, None)
            .await,
        StatusCode::CREATED
    );
    let small = gc::seal_attachment(&fkey, "x", b"hello").unwrap();
    let (kept, stale) = (Uuid::new_v4(), Uuid::new_v4());
    status!(
        upload_attachment(&alice, personal.id, item2, kept, &small).await,
        StatusCode::OK
    );
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{}/attachments", personal.id))
            .json(&CreateAttachmentRequest {
                id: stale,
                item_id: item2,
                size: small[0].len() as i64,
                chunks: 1
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    sqlx::query("UPDATE attachments SET created_at = now() - interval '2 days'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(guivault_server::routes::attachments::prune(&db, 30).await.unwrap(), 1);
    let listed: Vec<Attachment> = alice.get(&format!("/vaults/{}/attachments", personal.id)).await;
    assert_eq!(listed.iter().map(|a| a.id).collect::<Vec<_>>(), vec![kept]);
    // Supprimée explicitement.
    status!(
        alice
            .req(
                reqwest::Method::DELETE,
                &format!("/vaults/{}/attachments/{kept}", personal.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let listed: Vec<Attachment> = alice.get(&format!("/vaults/{}/attachments", personal.id)).await;
    assert!(listed.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn send_files_download_with_a_token_even_after_the_last_view() {
    const MIB: usize = 1024 * 1024;
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice-sf@t.io", "pw").await;
    let bob = User::register(&server, "bob-sf@t.io", "pw").await;
    let anon = Client::new();

    // Un fichier de 1,5 Mio (deux morceaux), une seule vue.
    let data: Vec<u8> = (0..3 * MIB / 2).map(|i| (i % 241) as u8).collect();
    let (mut req, secret) = new_send(
        &alice,
        r#"{"v":1,"kind":"file","name":"scan.pdf"}"#,
        None,
        Some(1),
        3600,
    );
    let keys = gc::send_keys(&secret, None).unwrap();
    let count = gc::attachment_chunk_count(data.len() as u64);
    let chunks: Vec<Vec<u8>> = (0..count)
        .map(|i| {
            let part = &data[i as usize * MIB..((i as usize + 1) * MIB).min(data.len())];
            gc::seal_send_chunk(&keys, &req.id.to_string(), i, i + 1 == count, part).unwrap()
        })
        .collect();
    let size: usize = chunks.iter().map(Vec::len).sum();
    req.file = Some(SendFile {
        size: size as i64,
        chunks: count as i32,
    });
    let id = req.id;
    // Trop gros, ou incohérent : refusé.
    let mut huge = req.clone();
    huge.file = Some(SendFile {
        size: 200 * MIB as i64,
        chunks: 200,
    });
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&huge)
            .send()
            .await
            .unwrap(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let mut odd = req.clone();
    odd.file = Some(SendFile {
        size: size as i64,
        chunks: 3,
    });
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&odd)
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&req)
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );

    // Tant que le fichier n'est pas complet, le lien ne s'ouvre pas ; seul
    // son auteur y envoie des morceaux.
    status!(
        anon.get(format!("{}/sends/{id}/access", server.base))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    status!(
        bob.req(reqwest::Method::PUT, &format!("/sends/{id}/file/0"))
            .body(chunks[0].clone())
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/sends/{id}/file/0"))
            .body(chunks[0].clone())
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/sends/{id}/complete"))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/sends/{id}/file/1"))
            .body(chunks[1].clone())
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let summary: SendSummary = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, &format!("/sends/{id}/complete"))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert!(summary.available && summary.file_size == Some(size as i64));

    // L'unique vue : le contenu, et un jeton pour le fichier.
    let content: SendContent = serde_json::from_str(&status!(
        anon.post(format!("{}/sends/{id}/access", server.base))
            .json(&SendAccessRequest {
                access_key: keys.access.as_bytes().to_vec()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert_eq!(content.views_left, Some(0));
    let download = content.download.expect("un jeton de téléchargement");
    assert_eq!(download.chunks, 2);
    // Épuisé : le lien ne s'ouvre plus…
    status!(
        anon.get(format!("{}/sends/{id}/access", server.base))
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );
    // … mais le fichier se télécharge encore avec le jeton, et seulement avec lui.
    let fetch = |token: Vec<u8>, i: i32| {
        anon.post(format!("{}/sends/{id}/file/{i}", server.base))
            .json(&SendFileChunkRequest { token })
            .send()
    };
    let mut got = Vec::new();
    for i in 0..2 {
        let r = fetch(download.token.clone(), i).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sealed = r.bytes().await.unwrap();
        got.extend(gc::open_send_chunk(&keys, &id.to_string(), i as u32, i == 1, &sealed).unwrap());
    }
    assert_eq!(got, data);
    status!(fetch(vec![9u8; 32], 0).await.unwrap(), StatusCode::NOT_FOUND);

    // Le jeton expire : le fichier part à la tournée.
    let db = server.db().await;
    guivault_server::routes::sends::prune(&db).await.unwrap();
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM send_chunks WHERE send_id = $1")
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 2, "un téléchargement en cours garde le fichier");
    sqlx::query("UPDATE send_downloads SET expires_at = now() - interval '1 minute'")
        .execute(&db)
        .await
        .unwrap();
    guivault_server::routes::sends::prune(&db).await.unwrap();
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM send_chunks WHERE send_id = $1")
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 0);
    status!(fetch(download.token.clone(), 0).await.unwrap(), StatusCode::NOT_FOUND);

    // Le fichier compte dans le quota de son auteur.
    sqlx::query("UPDATE users SET quota_bytes = $1 WHERE id = $2")
        .bind(MIB as i64)
        .bind(alice.profile.id)
        .execute(&db)
        .await
        .unwrap();
    let (mut again, _) = new_send(&alice, "x", None, None, 3600);
    again.file = req.file;
    status!(
        alice
            .req(reqwest::Method::POST, "/sends")
            .json(&again)
            .send()
            .await
            .unwrap(),
        StatusCode::INSUFFICIENT_STORAGE
    );
    server.stop().await;
}

/// La clé d'auth d'un utilisateur (prelogin + dérivation), pour les routes
/// qui redemandent le mot de passe maître.
async fn auth_key_of(u: &User, password: &str) -> Vec<u8> {
    let pre: PreloginResponse = u
        .http
        .post(format!("{}/auth/prelogin", u.base))
        .json(&PreloginRequest { email: u.email.clone() })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    gc::prepare_login(password, &pre.kdf_salt, pre.kdf)
        .unwrap()
        .auth_key
        .as_bytes()
        .to_vec()
}

#[tokio::test]
async fn passkeys_log_in_without_the_master_password() {
    use guivault_server::webauthn::{RelyingParty, testing::SoftAuthenticator};
    let rp = RelyingParty::from_public_url("https://vault.test").unwrap();
    let rp2 = rp.clone();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| c.passkeys = Some(rp2)).await else {
        return;
    };
    let h: HealthResponse = Client::new()
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(h.passkeys);
    let alice = User::register(&server, "alice-pk@t.io", "pw-alice").await;
    let anon = Client::new();

    // Enregistrer : défi, réponse de l'authentificateur, user key sous la clé
    // tirée de la PRF (simulée ici), mot de passe maître redemandé.
    let mut key = SoftAuthenticator::new(7);
    let prf = [0x42u8; 32];
    let wrapped = gc::seal_passkey_user_key(
        &gc::passkey_key(&prf).unwrap(),
        &key.credential_id,
        &alice.account.user_key,
    )
    .unwrap();
    let start = || async {
        serde_json::from_str::<PasskeyRegistrationOptions>(&status!(
            alice
                .req(reqwest::Method::POST, "/auth/passkeys/register/start")
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        ))
        .unwrap()
    };
    let opts = start().await;
    assert_eq!(
        (opts.rp_id.as_str(), opts.user_name.as_str()),
        ("vault.test", "alice-pk@t.io")
    );
    let register = |opts: PasskeyRegistrationOptions, auth_key: Vec<u8>, key: &SoftAuthenticator| {
        let (client_data_json, attestation_object) = key.register(&rp.id, &rp.origin, &opts.challenge);
        alice
            .req(reqwest::Method::POST, "/auth/passkeys")
            .json(&PasskeyRegistrationRequest {
                challenge_id: opts.challenge_id,
                auth_key,
                name: "Clé USB".into(),
                credential_id: key.credential_id.clone(),
                client_data_json,
                attestation_object,
                protected_user_key: Some(wrapped.clone()),
            })
            .send()
    };
    // Mauvais mot de passe : refusé (et le défi n'est pas consommé).
    let wrong = auth_key_of(&alice, "pas le bon").await;
    status!(
        register(opts.clone(), wrong, &key).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let good = auth_key_of(&alice, "pw-alice").await;
    let info: PasskeyInfo = serde_json::from_str(&status!(
        register(opts.clone(), good.clone(), &key).await.unwrap(),
        StatusCode::CREATED
    ))
    .unwrap();
    // Le défi était à usage unique.
    status!(
        register(opts, good.clone(), &key).await.unwrap(),
        StatusCode::BAD_REQUEST
    );
    let listed: Vec<PasskeyInfo> = alice.get("/auth/passkeys").await;
    assert_eq!(listed, vec![info.clone()]);
    // La même passkey une seconde fois : exclue, puis refusée.
    let opts = start().await;
    assert_eq!(opts.exclude.len(), 1);
    status!(register(opts, good.clone(), &key).await.unwrap(), StatusCode::CONFLICT);

    // Se connecter : sans mot de passe, et la user key revient sous la PRF.
    let login_start = || async {
        serde_json::from_str::<PasskeyLoginOptions>(&status!(
            anon.post(format!("{}/auth/passkeys/login/start", server.base))
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        ))
        .unwrap()
    };
    let login = |opts: &PasskeyLoginOptions, cd: Vec<u8>, ad: Vec<u8>, sig: Vec<u8>, id: Vec<u8>| {
        anon.post(format!("{}/auth/passkeys/login", server.base))
            .json(&PasskeyLoginRequest {
                challenge_id: opts.challenge_id,
                credential_id: id,
                client_data_json: cd,
                authenticator_data: ad,
                signature: sig,
                device_name: Some("test".into()),
            })
            .send()
    };
    let opts = login_start().await;
    assert_eq!(opts.prf_salt, gc::passkey_prf_salt());
    let (cd, ad, sig) = key.assert(&rp.id, &rp.origin, &opts.challenge);
    let res: PasskeyLoginResponse = serde_json::from_str(&status!(
        login(&opts, cd.clone(), ad.clone(), sig.clone(), key.credential_id.clone())
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert_eq!(res.login.user.id, alice.profile.id);
    let user_key = gc::open_passkey_user_key(
        &gc::passkey_key(&prf).unwrap(),
        &key.credential_id,
        &res.passkey_user_key,
    )
    .unwrap();
    assert_eq!(user_key.as_bytes(), alice.account.user_key.as_bytes());
    // La session marche.
    status!(
        anon.get(format!("{}/sync", server.base))
            .bearer_auth(&res.login.tokens.access_token)
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    // Rejouer la même réponse : défi consommé.
    status!(
        login(&opts, cd, ad, sig, key.credential_id.clone()).await.unwrap(),
        StatusCode::BAD_REQUEST
    );
    // Une réponse pour un autre site, un clone (compteur qui recule), une
    // passkey inconnue, sans vérification de l'utilisateur : refusées.
    let opts = login_start().await;
    let (cd, ad, sig) = key.assert("evil.test", &rp.origin, &opts.challenge);
    status!(
        login(&opts, cd, ad, sig, key.credential_id.clone()).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let opts = login_start().await;
    let mut clone = SoftAuthenticator::new(7);
    let (cd, ad, sig) = clone.assert(&rp.id, &rp.origin, &opts.challenge);
    status!(
        login(&opts, cd, ad, sig, key.credential_id.clone()).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let opts = login_start().await;
    let mut stranger = SoftAuthenticator::new(8);
    let (cd, ad, sig) = stranger.assert(&rp.id, &rp.origin, &opts.challenge);
    status!(
        login(&opts, cd, ad, sig, stranger.credential_id.clone()).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    key.user_verified = false;
    let opts = login_start().await;
    let (cd, ad, sig) = key.assert(&rp.id, &rp.origin, &opts.challenge);
    status!(
        login(&opts, cd, ad, sig, key.credential_id.clone()).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    key.user_verified = true;

    // Supprimée : elle n'ouvre plus rien.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/auth/passkeys/{}", info.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let opts = login_start().await;
    let (cd, ad, sig) = key.assert(&rp.id, &rp.origin, &opts.challenge);
    status!(
        login(&opts, cd, ad, sig, key.credential_id.clone()).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    server.stop().await;

    // Sans GUIVAULT_PUBLIC_URL : pas de passkeys.
    let Some(plain) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let h: HealthResponse = Client::new()
        .get(format!("{}/health", plain.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!h.passkeys);
    status!(
        Client::new()
            .post(format!("{}/auth/passkeys/login/start", plain.base))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    plain.stop().await;
}

#[tokio::test]
async fn security_keys_as_second_factor() {
    use base64::Engine;
    use guivault_server::webauthn::{RelyingParty, testing::SoftAuthenticator};
    let rp = RelyingParty::from_public_url("https://vault.test").unwrap();
    let rp2 = rp.clone();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| c.passkeys = Some(rp2)).await else {
        return;
    };
    let alice = User::register(&server, "alice-sk@t.io", "pw-alice").await;
    let key = SoftAuthenticator::new(21);
    let good = auth_key_of(&alice, "pw-alice").await;
    let add_key = || async {
        let opts: PasskeyRegistrationOptions = serde_json::from_str(&status!(
            alice
                .req(reqwest::Method::POST, "/auth/passkeys/register/start")
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        ))
        .unwrap();
        let (client_data_json, attestation_object) = key.register(&rp.id, &rp.origin, &opts.challenge);
        alice
            .req(reqwest::Method::POST, "/auth/passkeys")
            .json(&PasskeyRegistrationRequest {
                challenge_id: opts.challenge_id,
                auth_key: good.clone(),
                name: "YubiKey".into(),
                credential_id: key.credential_id.clone(),
                client_data_json,
                attestation_object,
                // Pas d'enveloppe : second facteur seulement.
                protected_user_key: None,
            })
            .send()
            .await
            .unwrap()
    };
    // Sans TOTP (son recours), pas de clé de sécurité.
    let body = status!(add_key().await, StatusCode::CONFLICT);
    assert!(body.contains("totp_required"), "{body}");

    // Le TOTP d'abord.
    let setup: TotpSetupResponse = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/setup")
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    let totp = totp_rs::TOTP::new(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        totp_rs::Secret::Encoded(setup.secret.clone()).to_bytes().unwrap(),
        Some("GuiVault".into()),
        "alice-sk@t.io".into(),
    )
    .unwrap();
    status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/enable")
            .json(&TotpCodeRequest {
                code: totp.generate_current().unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let info: PasskeyInfo = serde_json::from_str(&status!(add_key().await, StatusCode::CREATED)).unwrap();
    assert!(!info.login, "une clé de sécurité n'est pas une passkey de connexion");
    let listed: Vec<PasskeyInfo> = alice.get("/auth/passkeys").await;
    assert_eq!(listed.iter().map(|p| p.login).collect::<Vec<_>>(), [false]);

    // Le mot de passe, puis la clé à la place du code.
    let http = Client::new();
    let pre: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest {
            email: "alice-sk@t.io".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lm = gc::prepare_login("pw-alice", &pre.kdf_salt, pre.kdf).unwrap();
    let password_step = || async {
        let body = status!(
            http.post(format!("{}/auth/login", server.base))
                .json(&LoginRequest {
                    email: "alice-sk@t.io".into(),
                    auth_key: lm.auth_key.as_bytes().to_vec(),
                    device_name: Some("portable".into()),
                })
                .send()
                .await
                .unwrap(),
            StatusCode::ACCEPTED
        );
        serde_json::from_str::<TotpChallenge>(&body).unwrap()
    };
    let start = |token: String| async {
        serde_json::from_str::<SecondFactorOptions>(&status!(
            http.post(format!("{}/auth/2fa/webauthn/start", server.base))
                .json(&SecondFactorStartRequest { totp_token: token })
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        ))
        .unwrap()
    };
    let finish = |token: String, opts: &SecondFactorOptions, signer: &mut SoftAuthenticator, site: &str| {
        let (client_data_json, authenticator_data, signature) = signer.assert(site, &rp.origin, &opts.challenge);
        http.post(format!("{}/auth/2fa/webauthn", server.base))
            .json(&SecondFactorWebauthnRequest {
                totp_token: token,
                challenge_id: opts.challenge_id,
                credential_id: signer.credential_id.clone(),
                client_data_json,
                authenticator_data,
                signature,
            })
            .send()
    };
    let ch = password_step().await;
    assert!(ch.webauthn, "le défi annonce la clé de sécurité");
    let opts = start(ch.totp_token.clone()).await;
    assert_eq!(
        opts.allow,
        [base64::engine::general_purpose::STANDARD.encode(&key.credential_id)]
    );
    // Une clé inconnue du compte, ou signée pour un autre site : refusées.
    let mut stranger = SoftAuthenticator::new(22);
    status!(
        finish(ch.totp_token.clone(), &opts, &mut stranger, &rp.id)
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let opts = start(ch.totp_token.clone()).await;
    let mut signer = SoftAuthenticator::new(21);
    status!(
        finish(ch.totp_token.clone(), &opts, &mut signer, "evil.test")
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let opts = start(ch.totp_token.clone()).await;
    let res: LoginResponse = serde_json::from_str(&status!(
        finish(ch.totp_token.clone(), &opts, &mut signer, &rp.id).await.unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert_eq!(res.user.id, alice.profile.id);
    status!(
        http.get(format!("{}/sync", server.base))
            .bearer_auth(&res.tokens.access_token)
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    // Le jeton est consommé avec la session.
    status!(
        http.post(format!("{}/auth/2fa/webauthn/start", server.base))
            .json(&SecondFactorStartRequest {
                totp_token: ch.totp_token.clone()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );

    // Seule, elle ne connecte pas : pas d'enveloppe de la user key.
    let opts: PasskeyLoginOptions = serde_json::from_str(&status!(
        http.post(format!("{}/auth/passkeys/login/start", server.base))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    let (client_data_json, authenticator_data, signature) = signer.assert(&rp.id, &rp.origin, &opts.challenge);
    let body = status!(
        http.post(format!("{}/auth/passkeys/login", server.base))
            .json(&PasskeyLoginRequest {
                challenge_id: opts.challenge_id,
                credential_id: signer.credential_id.clone(),
                client_data_json,
                authenticator_data,
                signature,
                device_name: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::UNAUTHORIZED
    );
    assert!(body.contains("security_key_only"), "{body}");

    // Le code TOTP marche toujours ; le désactiver retire la clé.
    status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/disable")
            .json(&TotpCodeRequest {
                code: totp.generate_current().unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let listed: Vec<PasskeyInfo> = alice.get("/auth/passkeys").await;
    assert!(listed.is_empty(), "la clé de sécurité part avec le TOTP");
    server.stop().await;
}

#[tokio::test]
async fn a_required_security_key_refuses_the_totp_code() {
    use guivault_server::webauthn::{RelyingParty, testing::SoftAuthenticator};
    let rp = RelyingParty::from_public_url("https://vault.test").unwrap();
    let rp2 = rp.clone();
    let Some(server) = TestServer::start_with(RegistrationMode::Open, move |c| c.passkeys = Some(rp2)).await else {
        return;
    };
    let email = "alice-req@t.io";
    let alice = User::register(&server, email, "pw-alice").await;
    let good = auth_key_of(&alice, "pw-alice").await;
    let require = |required: bool, auth_key: Vec<u8>| {
        alice
            .req(reqwest::Method::PUT, "/auth/totp/security-key")
            .json(&SecurityKeyRequirement { required, auth_key })
            .send()
    };
    // Sans TOTP, rien à exiger.
    let body = status!(require(true, good.clone()).await.unwrap(), StatusCode::CONFLICT);
    assert!(body.contains("totp_not_enabled"), "{body}");

    let setup: TotpSetupResponse = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/setup")
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    let totp = totp_rs::TOTP::new(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        totp_rs::Secret::Encoded(setup.secret.clone()).to_bytes().unwrap(),
        Some("GuiVault".into()),
        email.into(),
    )
    .unwrap();
    let enabled: TotpEnableResponse = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/auth/totp/enable")
            .json(&TotpCodeRequest {
                code: totp.generate_current().unwrap()
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    // Sans clé, l'exiger fermerait le compte.
    let body = status!(require(true, good.clone()).await.unwrap(), StatusCode::CONFLICT);
    assert!(body.contains("no_security_key"), "{body}");

    let key = SoftAuthenticator::new(31);
    let opts: PasskeyRegistrationOptions = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/auth/passkeys/register/start")
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    let (client_data_json, attestation_object) = key.register(&rp.id, &rp.origin, &opts.challenge);
    let info: PasskeyInfo = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::POST, "/auth/passkeys")
            .json(&PasskeyRegistrationRequest {
                challenge_id: opts.challenge_id,
                auth_key: good.clone(),
                name: "YubiKey".into(),
                credential_id: key.credential_id.clone(),
                client_data_json,
                attestation_object,
                protected_user_key: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    ))
    .unwrap();

    // Le mot de passe maître est redemandé.
    let mut wrong = good.clone();
    wrong[0] ^= 1;
    let body = status!(require(true, wrong).await.unwrap(), StatusCode::UNAUTHORIZED);
    assert!(body.contains("invalid_credentials"), "{body}");
    status!(require(true, good.clone()).await.unwrap(), StatusCode::NO_CONTENT);
    let st: TotpStatus = alice.get("/auth/totp").await;
    assert!(st.enabled && st.security_key_required);

    // À la connexion : le défi le dit, le code est refusé, un code de
    // récupération passe.
    let http = Client::new();
    let pre: PreloginResponse = http
        .post(format!("{}/auth/prelogin", server.base))
        .json(&PreloginRequest { email: email.into() })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lm = gc::prepare_login("pw-alice", &pre.kdf_salt, pre.kdf).unwrap();
    let password_step = || async {
        let body = status!(
            http.post(format!("{}/auth/login", server.base))
                .json(&LoginRequest {
                    email: email.into(),
                    auth_key: lm.auth_key.as_bytes().to_vec(),
                    device_name: None,
                })
                .send()
                .await
                .unwrap(),
            StatusCode::ACCEPTED
        );
        serde_json::from_str::<TotpChallenge>(&body).unwrap()
    };
    let verify = |token: String, code: String| {
        http.post(format!("{}/auth/totp/verify", server.base))
            .json(&TotpVerifyRequest {
                totp_token: token,
                code,
            })
            .send()
    };
    let ch = password_step().await;
    assert!(ch.webauthn && ch.security_key_required);
    let body = status!(
        verify(ch.totp_token.clone(), totp.generate_current().unwrap())
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("security_key_required"), "{body}");
    status!(
        verify(ch.totp_token.clone(), enabled.recovery_codes[0].clone())
            .await
            .unwrap(),
        StatusCode::OK
    );

    // La dernière clé ne se retire pas tant qu'elle est exigée.
    let body = status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/auth/passkeys/{}", info.id))
            .send()
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    assert!(body.contains("last_security_key"), "{body}");
    let listed: Vec<PasskeyInfo> = alice.get("/auth/passkeys").await;
    assert_eq!(listed.len(), 1, "le retrait refusé ne retire rien");

    // Ne plus l'exiger (mot de passe maître), puis la retirer : le code
    // revaut.
    status!(require(false, good.clone()).await.unwrap(), StatusCode::NO_CONTENT);
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/auth/passkeys/{}", info.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let ch = password_step().await;
    assert!(!ch.security_key_required);
    status!(
        verify(ch.totp_token.clone(), totp.generate_current().unwrap())
            .await
            .unwrap(),
        StatusCode::OK
    );

    let db = server.db().await;
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE actor_id = $1 AND action LIKE 'user.security_key_%' ORDER BY id",
    )
    .bind(alice.profile.id)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(actions, ["user.security_key_required", "user.security_key_optional"]);
    let (refused,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM audit_log WHERE actor_id = $1 AND action = 'user.totp_failed'
         AND metadata->>'reason' = 'security_key_required'",
    )
    .bind(alice.profile.id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(refused, 1);
    server.stop().await;
}

#[tokio::test]
async fn the_account_language_is_kept_for_its_emails() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice-lang@t.io", "pw-alice").await;
    let set = |language: &str| {
        alice
            .req(reqwest::Method::PUT, "/users/me/language")
            .json(&LanguageRequest {
                language: language.into(),
            })
            .send()
    };
    let db = server.db().await;
    let stored = || async {
        sqlx::query_scalar::<_, Option<String>>("SELECT language FROM users WHERE email = 'alice-lang@t.io'")
            .fetch_one(&db)
            .await
            .unwrap()
    };
    assert_eq!(stored().await, None, "inconnue tant que l'interface ne l'a pas dite");
    status!(set("en").await.unwrap(), StatusCode::NO_CONTENT);
    assert_eq!(stored().await.as_deref(), Some("en"));
    status!(set("fr").await.unwrap(), StatusCode::NO_CONTENT);
    assert_eq!(stored().await.as_deref(), Some("fr"));
    let refused = status!(set("de").await.unwrap(), StatusCode::BAD_REQUEST);
    assert!(refused.contains("invalid_language"), "{refused}");
    assert_eq!(stored().await.as_deref(), Some("fr"));
    server.stop().await;
}

#[tokio::test]
async fn travel_mode_keeps_only_the_vaults_marked_safe() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice-travel@t.io", "pw-alice").await;
    let personal = alice.sync().await.vaults[0].clone();
    let (work, work_key) = alice.create_vault("Travail").await;
    let item = Uuid::new_v4();
    status!(
        alice.put_item(work.id, &work_key, item, "note", "{}", None).await,
        StatusCode::CREATED
    );
    let travel: TravelStatus = alice.get("/users/me/travel").await;
    assert!(!travel.enabled);

    // Le vault personnel part en voyage, pas celui du travail.
    let marked: Vault = serde_json::from_str(&status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/travel", personal.id))
            .json(&VaultTravelRequest { safe: true })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    ))
    .unwrap();
    assert!(marked.travel_safe);
    let set = |enabled: bool, auth_key: Option<Vec<u8>>| {
        alice
            .req(reqwest::Method::PUT, "/users/me/travel")
            .json(&TravelRequest { enabled, auth_key })
            .send()
    };
    status!(set(true, None).await.unwrap(), StatusCode::OK);

    // En voyage : le vault du travail n'existe plus pour ce compte.
    let sync = alice.sync().await;
    assert!(sync.travel_mode);
    assert_eq!(sync.vaults.iter().map(|v| v.id).collect::<Vec<_>>(), [personal.id]);
    for path in [
        format!("/vaults/{}", work.id),
        format!("/vaults/{}/items", work.id),
        format!("/vaults/{}/items/{item}", work.id),
    ] {
        status!(
            alice.req(reqwest::Method::GET, &path).send().await.unwrap(),
            StatusCode::NOT_FOUND
        );
    }
    // Ni écrire dedans, ni le ré-exposer avant d'être rentré.
    status!(
        alice
            .put_item(work.id, &work_key, Uuid::new_v4(), "note", "{}", None)
            .await,
        StatusCode::NOT_FOUND
    );
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/travel", work.id))
            .json(&VaultTravelRequest { safe: true })
            .send()
            .await
            .unwrap(),
        StatusCode::NOT_FOUND
    );

    // Le couper redemande le mot de passe maître.
    status!(set(false, None).await.unwrap(), StatusCode::BAD_REQUEST);
    let wrong = auth_key_of(&alice, "pas le bon").await;
    status!(set(false, Some(wrong)).await.unwrap(), StatusCode::UNAUTHORIZED);
    assert!(alice.sync().await.travel_mode);
    let good = auth_key_of(&alice, "pw-alice").await;
    status!(set(false, Some(good)).await.unwrap(), StatusCode::OK);
    let sync = alice.sync().await;
    assert!(!sync.travel_mode);
    assert_eq!(sync.vaults.len(), 2, "tout revient");
    status!(
        alice
            .req(reqwest::Method::GET, &format!("/vaults/{}/items/{item}", work.id))
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    server.stop().await;
}

// ─── Groupes d'un vault ─────────────────────────────────────────────────────

fn group_name(key: &gc::SymmetricKey, vault: Uuid, group: Uuid, name: &str) -> Vec<u8> {
    gc::seal_item(
        key,
        &vault.to_string(),
        &group.to_string(),
        gc::GROUP_NAME_TYPE,
        name.as_bytes(),
    )
    .unwrap()
}

#[tokio::test]
async fn vault_groups_are_set_by_admins_and_follow_membership_and_rotation() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let carol = User::register(&server, "carol@t.io", "pw-carol").await;
    let dave = User::register(&server, "dave@t.io", "pw-dave").await;
    let (vault, key) = alice.create_vault("Infra").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    add_member(&alice, &vault, &key, &carol, Role::Writer).await;
    let gid = Uuid::new_v4();
    let path = format!("/vaults/{}/groups/{gid}", vault.id);
    let put = |u: &User, name: Vec<u8>, members: Vec<Uuid>| {
        u.req(reqwest::Method::PUT, &path)
            .json(&PutVaultGroupRequest {
                name_enc: name,
                members,
            })
            .send()
    };

    // Un admin crée le groupe ; tout membre le lit, nom scellé sous la clé.
    let body = status!(
        put(
            &alice,
            group_name(&key, vault.id, gid, "Admins système"),
            vec![bob.profile.id, carol.profile.id]
        )
        .await
        .unwrap(),
        StatusCode::OK
    );
    let group: VaultGroup = serde_json::from_str(&body).unwrap();
    assert_eq!(group.members.len(), 2);
    let seen: Vec<VaultGroup> = bob.get(&format!("/vaults/{}/groups", vault.id)).await;
    assert_eq!(seen.len(), 1);
    let name = gc::open_item(
        &key,
        &vault.id.to_string(),
        &gid.to_string(),
        gc::GROUP_NAME_TYPE,
        seen[0].name_enc.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(name, "Admins système".as_bytes());

    // Un éditeur ne touche pas aux groupes ; un étranger n'entre pas dans un
    // groupe ; le vault personnel n'en a pas.
    status!(
        put(&carol, group_name(&key, vault.id, gid, "x"), vec![]).await.unwrap(),
        StatusCode::FORBIDDEN
    );
    let body = status!(
        put(&alice, group_name(&key, vault.id, gid, "Admins"), vec![dave.profile.id])
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("unknown_member"), "{body}");
    let me: SyncResponse = alice.get("/sync").await;
    let personal = me.vaults.iter().find(|v| v.kind == VaultKind::Personal).unwrap();
    let body = status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/groups/{gid}", personal.id))
            .json(&PutVaultGroupRequest {
                name_enc: group_name(&key, personal.id, gid, "x"),
                members: vec![]
            })
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("personal_vault"), "{body}");
    // Un nom de groupe ne passe pas pour un item.
    let body = status!(
        alice
            .put_item(vault.id, &key, gid, gc::GROUP_NAME_TYPE, "Admins", None)
            .await,
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_item_type"), "{body}");

    // Un membre retiré du vault quitte ses groupes.
    status!(
        alice
            .req(
                reqwest::Method::DELETE,
                &format!("/vaults/{}/members/{}", vault.id, carol.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let seen: Vec<VaultGroup> = alice.get(&format!("/vaults/{}/groups", vault.id)).await;
    assert_eq!(seen[0].members, vec![bob.profile.id]);

    // Rotation (l'aide n'enveloppe que pour la propriétaire : Bob sort
    // d'abord) : les noms suivent la clé — tous, ou effacés par un client
    // qui ne connaît pas les groupes ; le groupe reste.
    status!(
        alice
            .req(
                reqwest::Method::DELETE,
                &format!("/vaults/{}/members/{}", vault.id, bob.profile.id)
            )
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let k2 = gc::SymmetricKey::random();
    let body = status!(
        rotate_as_owner_with_groups(&alice, vault.id, "Infra", k2.clone(), None, Some(vec![])).await,
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("incomplete_rotation"), "{body}");
    let renamed = RotatedGroupName {
        id: gid,
        name_enc: group_name(&k2, vault.id, gid, "Admins système"),
    };
    status!(
        rotate_as_owner_with_groups(&alice, vault.id, "Infra", k2.clone(), None, Some(vec![renamed])).await,
        StatusCode::OK
    );
    let seen: Vec<VaultGroup> = alice.get(&format!("/vaults/{}/groups", vault.id)).await;
    gc::open_item(
        &k2,
        &vault.id.to_string(),
        &gid.to_string(),
        gc::GROUP_NAME_TYPE,
        seen[0].name_enc.as_ref().unwrap(),
    )
    .unwrap();
    status!(
        rotate_as_owner(&alice, vault.id, "Infra", gc::SymmetricKey::random(), None).await,
        StatusCode::OK
    );
    let seen: Vec<VaultGroup> = alice.get(&format!("/vaults/{}/groups", vault.id)).await;
    assert!(seen[0].name_enc.is_none());
    assert!(seen[0].members.is_empty());

    // Supprimé par un admin ; audité.
    status!(
        alice.req(reqwest::Method::DELETE, &path).send().await.unwrap(),
        StatusCode::NO_CONTENT
    );
    let seen: Vec<VaultGroup> = alice.get(&format!("/vaults/{}/groups", vault.id)).await;
    assert!(seen.is_empty());
    let db = server.db().await;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM audit_log WHERE vault_id = $1 AND action LIKE 'group.%'")
        .bind(vault.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

// ─── Icônes de sites (relais) ───────────────────────────────────────────────

/// Un site sur ce poste : une page qui annonce son icône, l'icône, et une
/// page « interne » qui ne doit jamais sortir du relais.
async fn fake_site() -> String {
    use axum::routing::get;
    let png: &'static [u8] = b"\x89PNG\r\n\x1a\nfausse image";
    let app = axum::Router::new()
        .route(
            "/",
            get(|| async {
                axum::response::Html(r#"<html><head><link rel="icon" sizes="64x64" href="/i.png"></head></html>"#)
            }),
        )
        .route(
            "/i.png",
            get(move || async move { ([("content-type", "image/png")], png) }),
        )
        .route("/secret", get(|| async { "données internes" }))
        .route("/redirige", get(|| async { axum::response::Redirect::temporary("/") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn site_icons_are_relayed_as_images_only_and_never_from_private_addresses() {
    let site = fake_site().await;
    let icon = |server: &TestServer, token: String, url: String| {
        let base = server.base.clone();
        async move {
            Client::new()
                .get(format!("{base}/lookups/site-icon"))
                .query(&[("url", url)])
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
        }
    };

    // Par défaut, une adresse privée (ici, la boucle locale) est refusée.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| c.site_icons = true).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let body = status!(
        icon(&server, alice.tokens.access_token.clone(), format!("{site}/")).await,
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("private_address"), "{body}");
    let body = status!(
        icon(&server, alice.tokens.access_token.clone(), "file:///etc/passwd".into()).await,
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_url"), "{body}");
    drop(server);

    // Permis (sites internes) : l'icône, et rien d'autre qu'une image.
    let Some(server) = TestServer::start_with(RegistrationMode::Open, |c| {
        c.site_icons = true;
        c.site_icons_private = true;
    })
    .await
    else {
        return;
    };
    let h: HealthResponse = Client::new()
        .get(format!("{}/health", server.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(h.site_icons);
    let alice = User::register(&server, "alice@t.io", "pw").await;
    let res = icon(&server, alice.tokens.access_token.clone(), format!("{site}/redirige")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert!(res.bytes().await.unwrap().starts_with(b"\x89PNG"));
    // Une page qui n'annonce rien et dont /favicon.ico manque : rien ne sort.
    let body = status!(
        icon(&server, alice.tokens.access_token.clone(), format!("{site}/secret")).await,
        StatusCode::NOT_FOUND
    );
    assert!(body.contains("icon_not_found") && !body.contains("internes"), "{body}");
    // Sans session : non.
    let res = Client::new()
        .get(format!("{}/lookups/site-icon?url={site}/", server.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

// ─── Droits d'écriture par élément ──────────────────────────────────────────

#[tokio::test]
async fn item_rules_grant_and_deny_writes_member_over_group_and_grant_over_deny() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let carol = User::register(&server, "carol@t.io", "pw-carol").await;
    let (vault, key) = alice.create_vault("Infra").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    add_member(&alice, &vault, &key, &carol, Role::Writer).await;
    let item = Uuid::new_v4();
    status!(
        alice.put_item(vault.id, &key, item, "note", "procédure v1", None).await,
        StatusCode::CREATED
    );
    async fn revision_of(u: &User, vault: Uuid, item: Uuid) -> i64 {
        let page: ItemsPage = u.get(&format!("/vaults/{vault}/items")).await;
        page.items.iter().find(|i| i.id == item).unwrap().revision
    }
    let vid = vault.id;
    let rules = |u: &User, rules: Vec<ItemRule>| {
        u.req(
            reqwest::Method::PUT,
            &format!("/vaults/{}/items/{item}/rules", vault.id),
        )
        .json(&PutItemRulesRequest { rules })
        .send()
    };
    let gid = Uuid::new_v4();
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/groups/{gid}", vault.id))
            .json(&PutVaultGroupRequest {
                name_enc: group_name(&key, vault.id, gid, "Rédaction"),
                members: vec![bob.profile.id, carol.profile.id]
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );

    // Sans règle : le rôle (le lecteur, avec l'erreur de toujours).
    let body = status!(
        bob.put_item(
            vault.id,
            &key,
            item,
            "note",
            "v2",
            Some(revision_of(&bob, vid, item).await)
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("\"forbidden\""), "{body}");

    // Le groupe reçoit l'écriture : le lecteur peut modifier cet élément.
    status!(
        rules(
            &alice,
            vec![ItemRule {
                user_id: None,
                group_id: Some(gid),
                can_write: true
            }]
        )
        .await
        .unwrap(),
        StatusCode::OK
    );
    status!(
        bob.put_item(
            vault.id,
            &key,
            item,
            "note",
            "v2 par bob",
            Some(revision_of(&bob, vid, item).await)
        )
        .await,
        StatusCode::OK
    );

    // Une règle qui nomme Carol (retrait) l'emporte sur l'accord de son
    // groupe ; Bob garde l'accord.
    status!(
        rules(
            &alice,
            vec![
                ItemRule {
                    user_id: None,
                    group_id: Some(gid),
                    can_write: true
                },
                ItemRule {
                    user_id: Some(carol.profile.id),
                    group_id: None,
                    can_write: false
                },
            ]
        )
        .await
        .unwrap(),
        StatusCode::OK
    );
    let body = status!(
        carol
            .put_item(
                vault.id,
                &key,
                item,
                "note",
                "v3",
                Some(revision_of(&carol, vid, item).await)
            )
            .await,
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("item_forbidden"), "{body}");
    let del = carol
        .req(reqwest::Method::DELETE, &format!("/vaults/{}/items/{item}", vault.id))
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::FORBIDDEN);
    status!(
        bob.put_item(
            vault.id,
            &key,
            item,
            "note",
            "v3 par bob",
            Some(revision_of(&bob, vid, item).await)
        )
        .await,
        StatusCode::OK
    );

    // Entre groupes, l'accord l'emporte sur le retrait.
    let g2 = Uuid::new_v4();
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{}/groups/{g2}", vault.id))
            .json(&PutVaultGroupRequest {
                name_enc: group_name(&key, vault.id, g2, "Lecture"),
                members: vec![bob.profile.id]
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    status!(
        rules(
            &alice,
            vec![
                ItemRule {
                    user_id: None,
                    group_id: Some(gid),
                    can_write: true
                },
                ItemRule {
                    user_id: None,
                    group_id: Some(g2),
                    can_write: false
                },
            ]
        )
        .await
        .unwrap(),
        StatusCode::OK
    );
    status!(
        bob.put_item(
            vault.id,
            &key,
            item,
            "note",
            "v4 par bob",
            Some(revision_of(&bob, vid, item).await)
        )
        .await,
        StatusCode::OK
    );

    // Tout membre lit les règles ; seuls les admins les posent ; pas de
    // règle pour un admin ni pour un inconnu ; l'admin écrit toujours.
    let seen: Vec<ItemRules> = bob.get(&format!("/vaults/{}/rules", vault.id)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].rules.len(), 2);
    status!(rules(&carol, vec![]).await.unwrap(), StatusCode::FORBIDDEN);
    let body = status!(
        rules(
            &alice,
            vec![ItemRule {
                user_id: Some(alice.profile.id),
                group_id: None,
                can_write: false
            }]
        )
        .await
        .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("invalid_rule"), "{body}");
    let body = status!(
        rules(
            &alice,
            vec![ItemRule {
                user_id: Some(Uuid::new_v4()),
                group_id: None,
                can_write: true
            }]
        )
        .await
        .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("unknown_member"), "{body}");
    status!(
        alice
            .put_item(
                vault.id,
                &key,
                item,
                "note",
                "v5 par alice",
                Some(revision_of(&alice, vid, item).await)
            )
            .await,
        StatusCode::OK
    );

    // Le groupe supprimé emporte ses règles ; sans règle, le rôle revient.
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/groups/{gid}", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        alice
            .req(reqwest::Method::DELETE, &format!("/vaults/{}/groups/{g2}", vault.id))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let seen: Vec<ItemRules> = bob.get(&format!("/vaults/{}/rules", vault.id)).await;
    assert!(seen.is_empty());
    status!(
        carol
            .put_item(
                vault.id,
                &key,
                item,
                "note",
                "v6 par carol",
                Some(revision_of(&carol, vid, item).await)
            )
            .await,
        StatusCode::OK
    );
}

// ─── Lecture restreinte ─────────────────────────────────────────────────────

#[tokio::test]
async fn restricted_items_open_only_for_their_readers_and_follow_groups() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let carol = User::register(&server, "carol@t.io", "pw-carol").await;
    let dave = User::register(&server, "dave@t.io", "pw-dave").await;
    let (vault, key) = alice.create_vault("Infra").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    add_member(&alice, &vault, &key, &carol, Role::Writer).await;
    add_member(&alice, &vault, &key, &dave, Role::Writer).await;
    let (vid, item) = (vault.id, Uuid::new_v4());
    status!(
        alice.put_item(vid, &key, item, "note", "ldap v1", None).await,
        StatusCode::CREATED
    );
    async fn current(u: &User, vault: Uuid, item: Uuid) -> Item {
        let page: ItemsPage = u.get(&format!("/vaults/{vault}/items")).await;
        page.items.into_iter().find(|i| i.id == item).unwrap()
    }
    let rev = current(&alice, vid, item).await.revision;
    status!(
        alice.put_item(vid, &key, item, "note", "ldap v2", Some(rev)).await,
        StatusCode::OK
    );
    let versions: Vec<ItemVersion> = alice.get(&format!("/vaults/{vid}/items/{item}/versions")).await;
    assert_eq!(versions.len(), 1);
    let versions = std::cell::RefCell::new(versions);

    let (s, i) = (vid.to_string(), item.to_string());
    let restrict =
        |readers: Vec<ItemReader>, item_key: Option<&gc::SymmetricKey>, to: Vec<&User>, with_versions: bool| {
            let (s, i) = (s.clone(), i.clone());
            let seal = |plain: &str| match item_key {
                Some(k) => gc::seal_item(k, &s, &i, "note", plain.as_bytes()).unwrap(),
                None => gc::seal_item(&key, &s, &i, "note", plain.as_bytes()).unwrap(),
            };
            let keys = to
                .iter()
                .map(|u| ItemKeyEnvelope {
                    user_id: u.profile.id,
                    wrapped_key: gc::wrap_item_key(
                        &alice.account.keypair,
                        &u.account.keypair.public,
                        &s,
                        &i,
                        item_key.unwrap(),
                    )
                    .unwrap(),
                })
                .collect();
            let versions = if with_versions {
                versions
                    .borrow()
                    .iter()
                    .map(|v| ResealedVersion {
                        revision: v.revision,
                        ciphertext: seal("ldap v1"),
                    })
                    .collect()
            } else {
                vec![]
            };
            PutItemReadersRequest {
                readers,
                ciphertext: seal("ldap v2"),
                keys,
                versions,
                base_revision: 0,
                manifest: None,
            }
        };
    let send = |mut req: PutItemReadersRequest, base: i64| {
        req.base_revision = base;
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item}/readers"))
            .json(&req)
            .send()
    };
    let only = |u: &User| ItemReader {
        user_id: Some(u.profile.id),
        group_id: None,
    };

    // Restreindre à Bob : une enveloppe pour lui et la propriétaire, toutes
    // les versions re-scellées — sinon refusé.
    let k1 = gc::SymmetricKey::random();
    let base = current(&alice, vid, item).await.revision;
    let body = status!(
        send(restrict(vec![only(&bob)], Some(&k1), vec![&alice, &bob], false), base)
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("incomplete_versions"), "{body}");
    let body = status!(
        send(restrict(vec![only(&bob)], Some(&k1), vec![&bob], true), base)
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("incomplete_keys"), "{body}");
    status!(
        send(restrict(vec![only(&bob)], Some(&k1), vec![&alice, &bob], true), base)
            .await
            .unwrap(),
        StatusCode::OK
    );

    // Bob ouvre avec sa clé ; Carol voit un élément restreint sans clé, et
    // ni la clé du vault ni rien d'autre ne l'ouvre ; elle ne peut pas le
    // modifier, l'éditrice qu'elle est.
    let it = current(&bob, vid, item).await;
    assert!(it.restricted);
    let k = gc::unwrap_item_key(&bob.account, &s, &i, it.item_key.as_ref().unwrap())
        .unwrap()
        .key;
    assert_eq!(gc::open_item(&k, &s, &i, "note", &it.ciphertext).unwrap(), b"ldap v2");
    let it = current(&carol, vid, item).await;
    assert!(it.restricted && it.item_key.is_none());
    assert!(gc::open_item(&key, &s, &i, "note", &it.ciphertext).is_err());
    let body = status!(
        carol
            .put_item(vid, &key, item, "note", "écrasé", Some(it.revision))
            .await,
        StatusCode::FORBIDDEN
    );
    assert!(body.contains("item_forbidden"), "{body}");
    let old: Vec<ItemVersion> = carol.get(&format!("/vaults/{vid}/items/{item}/versions")).await;
    assert!(gc::open_item(&key, &s, &i, "note", &old[0].ciphertext).is_err());

    // La réponse à une écriture et un refus pour conflit le disent aussi, avec
    // la clé : qui écrit deux fois de suite, ou fusionne, re-scelle sous elle.
    let base = current(&alice, vid, item).await.revision;
    let says = |body: serde_json::Value| {
        let it: Item = serde_json::from_value(body).unwrap();
        assert!(it.restricted);
        let k = gc::unwrap_item_key(&alice.account, &s, &i, it.item_key.as_ref().unwrap())
            .unwrap()
            .key;
        assert_eq!(gc::open_item(&k, &s, &i, "note", &it.ciphertext).unwrap(), b"ldap v2");
    };
    let body = status!(
        alice.put_item(vid, &k1, item, "note", "ldap v2", Some(base)).await,
        StatusCode::OK
    );
    says(serde_json::from_str(&body).unwrap());
    let body = status!(
        alice.put_item(vid, &k1, item, "note", "perdu", Some(base)).await,
        StatusCode::CONFLICT
    );
    says(serde_json::from_str::<serde_json::Value>(&body).unwrap()["current"].clone());
    let body = status!(
        send(restrict(vec![only(&bob)], Some(&k1), vec![&alice, &bob], true), base)
            .await
            .unwrap(),
        StatusCode::CONFLICT
    );
    says(serde_json::from_str::<serde_json::Value>(&body).unwrap()["current"].clone());
    versions.replace(alice.get(&format!("/vaults/{vid}/items/{item}/versions")).await);

    // Un groupe lecteur : ses membres reçoivent la clé ; un membre ajouté
    // ensuite l'attend, un admin la lui pose ; un membre sorti la perd.
    let gid = Uuid::new_v4();
    let group = |members: Vec<Uuid>| {
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/groups/{gid}"))
            .json(&PutVaultGroupRequest {
                name_enc: group_name(&key, vid, gid, "Annuaire"),
                members,
            })
            .send()
    };
    status!(group(vec![dave.profile.id]).await.unwrap(), StatusCode::OK);
    let k2 = gc::SymmetricKey::random();
    let base = current(&alice, vid, item).await.revision;
    status!(
        send(
            restrict(
                vec![
                    only(&bob),
                    ItemReader {
                        user_id: None,
                        group_id: Some(gid)
                    }
                ],
                Some(&k2),
                vec![&alice, &bob, &dave],
                true
            ),
            base
        )
        .await
        .unwrap(),
        StatusCode::OK
    );
    assert!(current(&dave, vid, item).await.item_key.is_some());
    status!(
        group(vec![dave.profile.id, carol.profile.id]).await.unwrap(),
        StatusCode::OK
    );
    let missing: Vec<MissingItemKey> = alice.get(&format!("/vaults/{vid}/item-keys/missing")).await;
    assert_eq!(missing.len(), 1);
    assert_eq!((missing[0].item_id, missing[0].user_id), (item, carol.profile.id));
    let add = |u: &User| AddItemKeysRequest {
        keys: vec![ItemKeyAddition {
            item_id: item,
            user_id: u.profile.id,
            wrapped_key: gc::wrap_item_key(&alice.account.keypair, &u.account.keypair.public, &s, &i, &k2).unwrap(),
        }],
    };
    let body = status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{vid}/item-keys"))
            .json(&add(&bob))
            .send()
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("unexpected_key"), "{body}");
    status!(
        alice
            .req(reqwest::Method::POST, &format!("/vaults/{vid}/item-keys"))
            .json(&add(&carol))
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    let it = current(&carol, vid, item).await;
    let k = gc::unwrap_item_key(&carol.account, &s, &i, it.item_key.as_ref().unwrap())
        .unwrap()
        .key;
    assert_eq!(gc::open_item(&k, &s, &i, "note", &it.ciphertext).unwrap(), b"ldap v2");
    status!(group(vec![dave.profile.id]).await.unwrap(), StatusCode::OK);
    assert!(current(&carol, vid, item).await.item_key.is_none());

    // Rendu à tous : re-scellé sous la clé du vault, plus d'enveloppes.
    let base = current(&alice, vid, item).await.revision;
    status!(
        send(restrict(vec![], None, vec![], true), base).await.unwrap(),
        StatusCode::OK
    );
    let it = current(&carol, vid, item).await;
    assert!(!it.restricted);
    assert_eq!(gc::open_item(&key, &s, &i, "note", &it.ciphertext).unwrap(), b"ldap v2");
    let readers: Vec<ItemReaders> = bob.get(&format!("/vaults/{vid}/readers")).await;
    assert!(readers.is_empty());
}

/// Alice (propriétaire), Bob (lecteur), Carol (éditrice) et un vault.
async fn restricted_vault(server: &TestServer) -> (User, User, User, Uuid, gc::SymmetricKey) {
    let alice = User::register(server, "alice@t.io", "pw-alice").await;
    let bob = User::register(server, "bob@t.io", "pw-bob").await;
    let carol = User::register(server, "carol@t.io", "pw-carol").await;
    let (vault, key) = alice.create_vault("Infra").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    add_member(&alice, &vault, &key, &carol, Role::Writer).await;
    (alice, bob, carol, vault.id, key)
}

/// Crée un élément et le restreint à `reader`, sous une clé neuve.
async fn restricted_item(
    alice: &User,
    to: &[&User],
    vid: Uuid,
    key: &gc::SymmetricKey,
    item: Uuid,
    reader: ItemReader,
) -> gc::SymmetricKey {
    let (s, i) = (vid.to_string(), item.to_string());
    let body = status!(
        alice.put_item(vid, key, item, "note", "ldap", None).await,
        StatusCode::CREATED
    );
    let base = serde_json::from_str::<Item>(&body).unwrap().revision;
    let own = gc::SymmetricKey::random();
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item}/readers"))
            .json(&PutItemReadersRequest {
                readers: vec![reader],
                ciphertext: gc::seal_item(&own, &s, &i, "note", b"ldap").unwrap(),
                keys: to
                    .iter()
                    .map(|u| ItemKeyEnvelope {
                        user_id: u.profile.id,
                        wrapped_key: gc::wrap_item_key(&alice.account.keypair, &u.account.keypair.public, &s, &i, &own)
                            .unwrap(),
                    })
                    .collect(),
                versions: vec![],
                base_revision: base,
                manifest: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    own
}

async fn live_item(u: &User, vid: Uuid, item: Uuid) -> Item {
    let page: ItemsPage = u.get(&format!("/vaults/{vid}/items")).await;
    page.items.into_iter().find(|i| i.id == item).unwrap()
}

fn opens_with_own_key(u: &User, vid: Uuid, item: Uuid, wrapped: Option<&Vec<u8>>, ciphertext: &[u8]) {
    let (s, i) = (vid.to_string(), item.to_string());
    let k = gc::unwrap_item_key(&u.account, &s, &i, wrapped.expect("l'enveloppe de la clé"))
        .unwrap()
        .key;
    assert_eq!(gc::open_item(&k, &s, &i, "note", ciphertext).unwrap(), b"ldap");
}

#[tokio::test]
async fn restricted_items_keep_their_key_when_their_last_reader_goes() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let (alice, bob, carol, vid, key) = restricted_vault(&server).await;
    let (by_user, by_group) = (Uuid::new_v4(), Uuid::new_v4());
    let bob_reads = ItemReader {
        user_id: Some(bob.profile.id),
        group_id: None,
    };
    restricted_item(&alice, &[&alice, &bob], vid, &key, by_user, bob_reads).await;
    let gid = Uuid::new_v4();
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/groups/{gid}"))
            .json(&PutVaultGroupRequest {
                name_enc: group_name(&key, vid, gid, "Annuaire"),
                members: vec![bob.profile.id],
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let group_reads = ItemReader {
        user_id: None,
        group_id: Some(gid),
    };
    restricted_item(&alice, &[&alice, &bob], vid, &key, by_group, group_reads).await;

    // Le groupe disparaît, puis Bob part : plus aucun lecteur listé.
    for path in [
        format!("/vaults/{vid}/groups/{gid}"),
        format!("/vaults/{vid}/members/{}", bob.profile.id),
    ] {
        status!(
            alice.req(reqwest::Method::DELETE, &path).send().await.unwrap(),
            StatusCode::NO_CONTENT
        );
    }
    // Un changement de rôle fait le ménage des enveloppes.
    status!(
        alice
            .req(
                reqwest::Method::PATCH,
                &format!("/vaults/{vid}/members/{}", carol.profile.id)
            )
            .json(&UpdateMemberRequest { role: Role::Writer })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );

    let readers: Vec<ItemReaders> = alice.get(&format!("/vaults/{vid}/readers")).await;
    for item in [by_user, by_group] {
        // Toujours restreint, ouvert de la propriétaire, fermé aux autres.
        let it = live_item(&alice, vid, item).await;
        assert!(it.restricted);
        opens_with_own_key(&alice, vid, item, it.item_key.as_ref(), &it.ciphertext);
        let it = live_item(&carol, vid, item).await;
        assert!(it.restricted && it.item_key.is_none());
        let body = status!(
            carol
                .put_item(vid, &key, item, "note", "écrasé", Some(it.revision))
                .await,
            StatusCode::FORBIDDEN
        );
        assert!(body.contains("item_forbidden"), "{body}");
        assert!(readers.iter().any(|r| r.item_id == item && r.readers.is_empty()));
    }
}

#[tokio::test]
async fn restricted_items_come_back_from_the_trash_and_forget_once_gone() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let (alice, bob, carol, vid, key) = restricted_vault(&server).await;
    let bob_reads = || ItemReader {
        user_id: Some(bob.profile.id),
        group_id: None,
    };
    let delete = |path: String| alice.req(reqwest::Method::DELETE, &path).send();

    // À la corbeille ; un ménage des enveloppes passe : la clé reste.
    let item = Uuid::new_v4();
    restricted_item(&alice, &[&alice, &bob], vid, &key, item, bob_reads()).await;
    status!(
        delete(format!("/vaults/{vid}/items/{item}")).await.unwrap(),
        StatusCode::NO_CONTENT
    );
    status!(
        alice
            .req(
                reqwest::Method::PATCH,
                &format!("/vaults/{vid}/members/{}", carol.profile.id)
            )
            .json(&UpdateMemberRequest { role: Role::Writer })
            .send()
            .await
            .unwrap(),
        StatusCode::NO_CONTENT
    );
    // La corbeille donne sa clé à ses lecteurs, et à eux seuls.
    for u in [&alice, &bob] {
        let t: Vec<TrashedItem> = u.get(&format!("/vaults/{vid}/trash")).await;
        assert!(t[0].restricted);
        opens_with_own_key(u, vid, item, t[0].item_key.as_ref(), &t[0].ciphertext);
    }
    let t: Vec<TrashedItem> = carol.get(&format!("/vaults/{vid}/trash")).await;
    assert!(t[0].restricted && t[0].item_key.is_none());

    // Restauré tel quel : restreint comme avant.
    status!(
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item}"))
            .json(&PutItemRequest {
                item_type: "note".into(),
                ciphertext: t[0].ciphertext.clone(),
                base_revision: None,
                manifest: None,
            })
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    for u in [&alice, &bob] {
        let it = live_item(u, vid, item).await;
        opens_with_own_key(u, vid, item, it.item_key.as_ref(), &it.ciphertext);
    }

    // Parti pour de bon — effacé de la corbeille, corbeille vidée, ou
    // déplacé —, il revient comme un élément ordinaire.
    for how in ["purge", "empty", "move"] {
        let item = Uuid::new_v4();
        restricted_item(&alice, &[&alice, &bob], vid, &key, item, bob_reads()).await;
        if how == "move" {
            // Avec une version précédente, scellée elle aussi sous sa clé.
            let it = live_item(&alice, vid, item).await;
            status!(
                alice
                    .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item}"))
                    .json(&PutItemRequest {
                        item_type: "note".into(),
                        ciphertext: it.ciphertext,
                        base_revision: Some(it.revision),
                        manifest: None,
                    })
                    .send()
                    .await
                    .unwrap(),
                StatusCode::OK
            );
        }
        let moved = if how == "move" { "?moved=true" } else { "" };
        status!(
            delete(format!("/vaults/{vid}/items/{item}{moved}")).await.unwrap(),
            StatusCode::NO_CONTENT
        );
        match how {
            "purge" => {
                status!(
                    delete(format!("/vaults/{vid}/trash/{item}")).await.unwrap(),
                    StatusCode::NO_CONTENT
                );
            }
            "empty" => {
                status!(
                    delete(format!("/vaults/{vid}/trash")).await.unwrap(),
                    StatusCode::NO_CONTENT
                );
            }
            _ => {}
        }
        let t: Vec<TrashedItem> = alice.get(&format!("/vaults/{vid}/trash")).await;
        assert!(t.iter().all(|t| t.item_id != item), "{how}");
        status!(
            alice.put_item(vid, &key, item, "note", "revenu", None).await,
            StatusCode::CREATED
        );
        for u in [&alice, &bob, &carol] {
            let it = live_item(u, vid, item).await;
            assert!(!it.restricted, "{how}");
            let (s, i) = (vid.to_string(), item.to_string());
            assert_eq!(gc::open_item(&key, &s, &i, "note", &it.ciphertext).unwrap(), b"revenu");
        }
        let readers: Vec<ItemReaders> = alice.get(&format!("/vaults/{vid}/readers")).await;
        assert!(readers.iter().all(|r| r.item_id != item), "{how}");
    }
}

#[tokio::test]
async fn emergency_access_opens_restricted_items_with_their_own_envelope() {
    let Some(server) = TestServer::start(RegistrationMode::Open).await else {
        return;
    };
    let alice = User::register(&server, "alice@t.io", "pw-alice").await;
    let bob = User::register(&server, "bob@t.io", "pw-bob").await;
    let erin = User::register(&server, "erin@t.io", "pw-erin").await;
    let db = server.db().await;
    let (vault, key) = alice.create_vault("Infra").await;
    add_member(&alice, &vault, &key, &bob, Role::Reader).await;
    let (vid, item) = (vault.id, Uuid::new_v4());
    let (s, i) = (vid.to_string(), item.to_string());
    status!(
        alice.put_item(vid, &key, item, "note", "ldap", None).await,
        StatusCode::CREATED
    );

    // Alice restreint l'élément à Bob (une enveloppe pour chacun d'eux).
    let restrict = |k: &gc::SymmetricKey, base: i64| {
        let keys = [&alice, &bob]
            .iter()
            .map(|u| ItemKeyEnvelope {
                user_id: u.profile.id,
                wrapped_key: gc::wrap_item_key(&alice.account.keypair, &u.account.keypair.public, &s, &i, k).unwrap(),
            })
            .collect();
        alice
            .req(reqwest::Method::PUT, &format!("/vaults/{vid}/items/{item}/readers"))
            .json(&PutItemReadersRequest {
                readers: vec![ItemReader {
                    user_id: Some(bob.profile.id),
                    group_id: None,
                }],
                ciphertext: gc::seal_item(k, &s, &i, "note", b"ldap").unwrap(),
                keys,
                versions: vec![],
                base_revision: base,
                manifest: None,
            })
            .send()
    };
    let revision = || async {
        let page: ItemsPage = alice.get(&format!("/vaults/{vid}/items")).await;
        page.items.into_iter().find(|it| it.id == item).unwrap().revision
    };
    let k1 = gc::SymmetricKey::random();
    status!(restrict(&k1, revision().await).await.unwrap(), StatusCode::OK);

    // Alice désigne Erin pour ce vault ; l'accès est accordé.
    let req = CreateEmergencyGrantRequest {
        grantee_id: erin.profile.id,
        wait_days: 7,
        vaults: vec![EmergencyVaultKey {
            vault_id: vid,
            wrapped_vault_key: gc::wrap_emergency_key(&alice.account.keypair, &erin.account.keypair.public, &s, &key)
                .unwrap(),
        }],
    };
    let body = status!(
        alice
            .req(reqwest::Method::POST, "/emergency")
            .json(&req)
            .send()
            .await
            .unwrap(),
        StatusCode::CREATED
    );
    let gid = serde_json::from_str::<EmergencyGrant>(&body).unwrap().id;
    for what in ["accept", "request"] {
        status!(
            erin.req(reqwest::Method::POST, &format!("/emergency/{gid}/{what}"))
                .send()
                .await
                .unwrap(),
            StatusCode::OK
        );
    }
    sqlx::query("UPDATE emergency_grants SET requested_at = now() - interval '8 days' WHERE id = $1")
        .bind(gid)
        .execute(&db)
        .await
        .unwrap();
    let erin_item = || async {
        let page: ItemsPage = erin.get(&format!("/emergency/{gid}/vaults/{vid}/items")).await;
        page.items.into_iter().find(|it| it.id == item).unwrap()
    };

    // Sans enveloppe d'urgence posée : marqué, fermé.
    let it = erin_item().await;
    assert!(it.restricted && it.item_key.is_none());

    // Le client d'Alice voit ce qui manque, avec sa propre enveloppe.
    let missing = || async {
        alice
            .get::<Vec<MissingEmergencyItemKey>>("/emergency/item-keys/missing")
            .await
    };
    assert!(
        bob.get::<Vec<MissingEmergencyItemKey>>("/emergency/item-keys/missing")
            .await
            .is_empty()
    );
    let m = missing().await;
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].grant_id, m[0].vault_id, m[0].item_id), (gid, vid, item));
    let own = gc::unwrap_item_key(&alice.account, &s, &i, &m[0].own_key).unwrap();
    assert_eq!(own.key.as_bytes(), k1.as_bytes());
    let add = |u: &User, item_id: Uuid, k: &gc::SymmetricKey| {
        u.req(reqwest::Method::POST, "/emergency/item-keys")
            .json(&AddEmergencyItemKeysRequest {
                keys: vec![EmergencyItemKey {
                    grant_id: gid,
                    vault_id: vid,
                    item_id,
                    wrapped_key: gc::wrap_emergency_item_key(
                        &alice.account.keypair,
                        &erin.account.keypair.public,
                        &s,
                        &item_id.to_string(),
                        k,
                    )
                    .unwrap(),
                }],
            })
            .send()
    };
    // Seulement ce qui manque, et seulement par le donneur.
    let body = status!(
        add(&alice, Uuid::new_v4(), &own.key).await.unwrap(),
        StatusCode::BAD_REQUEST
    );
    assert!(body.contains("unexpected_key"), "{body}");
    status!(add(&bob, item, &own.key).await.unwrap(), StatusCode::BAD_REQUEST);
    status!(add(&alice, item, &own.key).await.unwrap(), StatusCode::NO_CONTENT);
    assert!(missing().await.is_empty());

    // Erin ouvre l'élément ; son enveloppe ne passe pas pour celle d'un lecteur.
    let it = erin_item().await;
    let wrapped = it.item_key.clone().unwrap();
    let opened = gc::unwrap_emergency_item_key(&erin.account, &s, &i, &wrapped).unwrap();
    assert_eq!(opened.sender.as_ref(), Some(&alice.account.keypair.public));
    assert_eq!(erin.open_item(&opened.key, &it), "ldap");
    assert!(gc::unwrap_item_key(&erin.account, &s, &i, &wrapped).is_err());

    // Renouveler les vaults confiés (même vault) garde l'enveloppe.
    status!(
        alice
            .req(reqwest::Method::PATCH, &format!("/emergency/{gid}"))
            .json(&UpdateEmergencyGrantRequest {
                wait_days: None,
                vaults: Some(req.vaults.clone()),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    assert!(erin_item().await.item_key.is_some());

    // Une clé renouvelée efface l'enveloppe d'urgence : à refaire.
    let k2 = gc::SymmetricKey::random();
    status!(restrict(&k2, revision().await).await.unwrap(), StatusCode::OK);
    assert!(erin_item().await.item_key.is_none());
    let m = missing().await;
    assert_eq!(m.len(), 1);
    let own = gc::unwrap_item_key(&alice.account, &s, &i, &m[0].own_key).unwrap();
    assert_eq!(own.key.as_bytes(), k2.as_bytes());

    // Le vault retiré de la désignation emporte ses enveloppes.
    status!(add(&alice, item, &own.key).await.unwrap(), StatusCode::NO_CONTENT);
    let (other, other_key) = alice.create_vault("Autre").await;
    status!(
        alice
            .req(reqwest::Method::PATCH, &format!("/emergency/{gid}"))
            .json(&UpdateEmergencyGrantRequest {
                wait_days: None,
                vaults: Some(vec![EmergencyVaultKey {
                    vault_id: other.id,
                    wrapped_vault_key: gc::wrap_emergency_key(
                        &alice.account.keypair,
                        &erin.account.keypair.public,
                        &other.id.to_string(),
                        &other_key,
                    )
                    .unwrap(),
                }]),
            })
            .send()
            .await
            .unwrap(),
        StatusCode::OK
    );
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM emergency_item_keys WHERE grant_id = $1")
        .bind(gid)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 0);
    server.stop().await;
}
