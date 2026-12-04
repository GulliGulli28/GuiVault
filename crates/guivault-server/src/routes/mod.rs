//! Assemblage du routeur. Toutes les routes sont sous `/api/v1`.
use crate::auth::ClientIpKey;
use crate::state::AppState;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, StatusCode, header};
use axum::routing::{delete, get, post, put};
use std::sync::Arc;
use std::time::Duration;
use tower_governor::GovernorLayer;
use tower_governor::governor::GovernorConfigBuilder;
use tower_http::cors::{Any, CorsLayer};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

pub mod admin;
pub mod attachments;
pub mod audit;
pub mod auth;
pub mod emergency;
pub mod events;
pub mod groups;
pub mod health;
pub mod history;
pub mod invitations;
pub mod items;
pub mod lookups;
pub mod passkeys;
pub mod pin;
pub mod readers;
pub mod rules;
pub mod sends;
pub mod site_icons;
pub mod sync;
pub mod totp;
pub mod travel;
pub mod users;
pub mod vaults;
pub mod well_known;

pub fn router(state: AppState) -> Router {
    let cfg = &state.config;

    // Rate-limit par IP sur ce qui se devine (mots de passe, e-mails, clés
    // et mots de passe des liens de partage) ; le reste est derrière un
    // jeton et n'a pas besoin de ce frein.
    let governor = GovernorConfigBuilder::default()
        // `per_second(n)` de tower_governor = une requête toutes les n
        // secondes ; on veut n requêtes par seconde, d'où la période en ms.
        .per_millisecond((1000 / cfg.auth_rate_per_second.max(1)).max(1))
        .burst_size(cfg.auth_rate_burst)
        .key_extractor(ClientIpKey {
            trust_proxy: cfg.trust_proxy.clone(),
        })
        .finish()
        .expect("configuration de rate-limit valide");

    let auth_routes = Router::new()
        .route("/auth/prelogin", post(auth::prelogin))
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/refresh", post(auth::refresh))
        .route("/auth/totp/verify", post(totp::verify))
        .route("/auth/passkeys/login/start", post(passkeys::login_start))
        .route("/auth/passkeys/login", post(passkeys::login))
        .route("/auth/2fa/webauthn/start", post(passkeys::second_factor_start))
        .route("/auth/2fa/webauthn", post(passkeys::second_factor))
        // Le PIN de l'extension : 5 essais par part, et ce frein en plus.
        .route("/auth/sessions/current/pin/unlock", post(pin::unlock))
        .route("/sends/{id}/access", get(sends::info).post(sends::access))
        .layer(GovernorLayer::new(Arc::new(governor)));

    let api = Router::new()
        .route("/health", get(health::health))
        .merge(auth_routes)
        .route("/auth/logout", post(auth::logout))
        .route("/auth/password", post(auth::change_password))
        .route("/auth/sessions", get(auth::list_sessions))
        .route("/auth/sessions/{id}", delete(auth::revoke_session))
        .route("/auth/sessions/current/pin", put(pin::put).delete(pin::delete))
        .route("/auth/totp", get(totp::status))
        .route("/auth/passkeys", get(passkeys::list).post(passkeys::register))
        .route("/auth/passkeys/register/start", post(passkeys::register_start))
        .route("/auth/passkeys/{id}", delete(passkeys::delete))
        .route("/auth/totp/setup", post(totp::setup))
        .route("/auth/totp/enable", post(totp::enable))
        .route("/auth/totp/disable", post(totp::disable))
        .route("/auth/totp/security-key", put(totp::set_security_key_required))
        .route("/events", get(events::events))
        .route("/users/me", get(users::me).delete(users::delete_me))
        .route("/users/me/settings", get(users::get_settings).put(users::put_settings))
        .route("/users/me/travel", get(travel::status).put(travel::set))
        .route("/users/me/language", put(users::set_language))
        .route("/vaults/{id}/travel", put(travel::set_vault))
        .route("/users/me/audit", get(audit::for_me))
        .route("/users/lookup", get(users::lookup))
        .route("/sync", get(sync::sync))
        .route("/vaults", get(vaults::list).post(vaults::create))
        .route(
            "/vaults/{id}",
            get(vaults::get).patch(vaults::rename).delete(vaults::delete),
        )
        .route("/vaults/{id}/leave", post(vaults::leave))
        .route("/vaults/{id}/rotate-key", post(vaults::rotate_key))
        .route("/vaults/{id}/audit", get(audit::for_vault))
        .route(
            "/vaults/{id}/members",
            get(vaults::list_members).post(vaults::add_member),
        )
        .route(
            "/vaults/{id}/members/{user_id}",
            axum::routing::patch(vaults::update_member).delete(vaults::remove_member),
        )
        .route(
            "/vaults/{id}/members/{user_id}/transfer",
            post(vaults::transfer_ownership),
        )
        .route(
            "/vaults/{id}/invitations",
            get(invitations::list_for_vault).post(invitations::create),
        )
        .route("/vaults/{id}/groups", get(groups::list))
        .route(
            "/vaults/{id}/groups/{group_id}",
            axum::routing::put(groups::put).delete(groups::delete),
        )
        .route("/vaults/{id}/rules", get(rules::list))
        .route("/vaults/{id}/readers", get(readers::list))
        .route("/vaults/{id}/items/{item_id}/readers", axum::routing::put(readers::put))
        .route("/vaults/{id}/item-keys/missing", get(readers::missing))
        .route("/vaults/{id}/item-keys", post(readers::add))
        .route("/vaults/{id}/items/{item_id}/rules", axum::routing::put(rules::put))
        .route("/vaults/{id}/items", get(items::list))
        .route("/vaults/{id}/import", post(items::import))
        .route(
            "/vaults/{id}/manifest",
            get(items::get_manifest).put(items::put_manifest),
        )
        .route(
            "/vaults/{id}/attachments",
            get(attachments::list).post(attachments::create),
        )
        .route("/vaults/{id}/attachments/{attachment_id}", delete(attachments::delete))
        .route(
            "/vaults/{id}/attachments/{attachment_id}/complete",
            post(attachments::complete),
        )
        .route(
            "/vaults/{id}/attachments/{attachment_id}/move",
            post(attachments::move_to),
        )
        .route(
            "/vaults/{id}/attachments/{attachment_id}/chunks/{index}",
            put(attachments::put_chunk).get(attachments::get_chunk),
        )
        .route("/vaults/{id}/versions", get(history::vault_versions))
        .route("/vaults/{id}/items/{item_id}/versions", get(history::item_versions))
        .route("/vaults/{id}/trash", get(history::trash).delete(history::empty_trash))
        .route("/vaults/{id}/trash/{item_id}", delete(history::purge))
        .route(
            "/vaults/{id}/items/{item_id}",
            put(items::put).get(items::get).delete(items::delete),
        )
        .route("/lookups/pwned-passwords/{prefix}", get(lookups::pwned_range))
        .route("/lookups/2fa-directory", get(lookups::twofa_directory))
        .route("/lookups/site-icon", get(site_icons::site_icon))
        .route("/sends", get(sends::list).post(sends::create))
        .route("/sends/{id}", delete(sends::delete))
        .route("/sends/{id}/complete", post(sends::complete))
        // PUT : l'auteur envoie un morceau ; POST : le destinataire le
        // télécharge avec son jeton (public, hors du frein par IP).
        .route(
            "/sends/{id}/file/{index}",
            put(sends::put_file_chunk).post(sends::file_chunk),
        )
        .route("/emergency", get(emergency::overview).post(emergency::create))
        .route(
            "/emergency/{id}",
            axum::routing::patch(emergency::update).delete(emergency::delete),
        )
        .route("/emergency/item-keys/missing", get(emergency::missing_item_keys))
        .route("/emergency/item-keys", post(emergency::add_item_keys))
        .route("/emergency/{id}/accept", post(emergency::accept))
        .route("/emergency/{id}/request", post(emergency::request))
        .route("/emergency/{id}/approve", post(emergency::approve))
        .route("/emergency/{id}/reject", post(emergency::reject))
        .route("/emergency/{id}/vaults", get(emergency::vaults))
        .route("/emergency/{id}/vaults/{vault_id}/items", get(emergency::items))
        .route(
            "/emergency/{id}/vaults/{vault_id}/attachments/{attachment_id}/chunks/{index}",
            get(emergency::attachment_chunk),
        )
        .route("/invitations", get(invitations::list_mine))
        .route("/invitations/{id}", delete(invitations::revoke))
        .route("/invitations/{id}/accept", post(invitations::accept))
        .route("/invitations/{id}/decline", post(invitations::decline))
        .route("/invitations/{id}/complete", post(invitations::complete))
        .route("/admin/overview", get(admin::overview))
        .route("/admin/users", get(admin::users))
        .route("/admin/users/{id}", delete(admin::delete_user))
        .route("/admin/users/{id}/disable", post(admin::disable))
        .route("/admin/users/{id}/enable", post(admin::enable))
        .route("/admin/users/{id}/quota", put(admin::set_quota))
        .route(
            "/admin/registrations",
            get(admin::registrations).post(admin::create_registration),
        )
        .route("/admin/registrations/{email}", delete(admin::delete_registration))
        .route("/admin/backups", get(admin::backups).post(admin::backup_now))
        .route("/admin/mail-test", post(admin::mail_test));

    // Corps : la rotation de clé renvoie tous les items d'un vault d'un coup,
    // d'où une limite bien au-dessus de celle d'un item seul.
    let body_limit = cfg.max_item_bytes.saturating_mul(64).max(8 * 1024 * 1024);

    // CORS ouvert sur l'API : elle n'a ni cookie ni session ambiante, tout
    // passe par le jeton porteur, donc une page tierce ne peut rien faire
    // sans lui — et c'est ce qui permet à l'extension de navigateur
    // (`web/extension`) de parler à n'importe quel serveur GuiVault sans
    // permission d'hôte. `Any` sur l'origine n'expose pas les identifiants
    // (`credentials` reste faux).
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT])
        .max_age(Duration::from_secs(3600));

    // L'interface web est fusionnée *après* les couches : ses en-têtes de
    // cache et de sécurité sont les siens (`web.rs`), pas ceux de l'API.
    Router::new()
        .nest("/api/v1", api)
        .layer(cors)
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(TraceLayer::new_for_http())
        .route("/.well-known/security.txt", get(well_known::security_txt))
        .merge(crate::web::router())
        .layer(axum::middleware::from_fn_with_state(state.clone(), restrict_ips))
        .with_state(state)
}

/// `GUIVAULT_ALLOWED_IPS` : hors des plages, rien — ni l'API, ni l'interface,
/// ni les liens de partage. Seule la sonde de santé reste joignable (le
/// HEALTHCHECK Docker, un répartiteur de charge).
async fn restrict_ips(
    axum::extract::State(state): axum::extract::State<AppState>,
    crate::auth::ClientIp(ip): crate::auth::ClientIp,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if state.config.allowed_ips.allows(ip) || req.uri().path() == "/api/v1/health" {
        return next.run(req).await;
    }
    tracing::debug!(ip = ?ip, path = %req.uri().path(), "adresse refusée");
    admin::ip_not_allowed().into_response()
}
