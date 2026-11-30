use crate::state::AppState;
use axum::Json;
use axum::extract::State;
use guivault_protocol::{HealthResponse, PROTOCOL_VERSION};

pub async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".into(),
        protocol_version: PROTOCOL_VERSION,
        server_version: env!("CARGO_PKG_VERSION").into(),
        registration: state.config.registration,
        send_max_days: state.config.send_max_days,
        max_attachment_bytes: state.config.max_attachment_bytes,
        passkeys: state.config.passkeys.is_some(),
        health_lookups: state.config.health_lookups,
        site_icons: state.config.site_icons,
        build_commit: option_env!("GUIVAULT_BUILD_COMMIT")
            .filter(|c| !c.is_empty())
            .map(Into::into),
    })
}
