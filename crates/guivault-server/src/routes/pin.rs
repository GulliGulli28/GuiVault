//! Le code PIN de l'extension, adossé au serveur (`docs/DEVERROUILLAGE.md`).
//!
//! L'extension scelle la user key sous une clé qui mêle le PIN et une part
//! de 32 octets que garde le serveur, pour **cette session** seulement. Le
//! serveur ne rend la part qu'à qui présente le vérificateur dérivé du même
//! PIN (il n'en garde que le SHA-256), et l'efface au 5ᵉ mauvais essai :
//! qui a lu la mémoire du navigateur doit deviner le PIN **en ligne**.
//!
//! Le serveur ne voit ni le PIN ni la user key : un vérificateur (qu'un
//! serveur malveillant pourrait casser, un PIN étant court) et une part qui,
//! sans la user key scellée restée dans le navigateur, n'ouvre rien. Une
//! session révoquée perd sa part (déclencheur de la migration `0022`).
use crate::audit::Audit;
use crate::auth::{AuthUser, ClientIp};
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use crate::validate;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use guivault_protocol::{SessionPinRequest, SessionPinShare, SessionPinUnlockRequest};
use subtle::ConstantTimeEq;

/// Mauvais essais avant que la part soit effacée (le PIN ne sert plus :
/// mot de passe maître).
pub const MAX_ATTEMPTS: i32 = 5;

/// Poser (ou remplacer) le PIN de la session.
pub async fn put(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Json(req): Json<SessionPinRequest>,
) -> ApiResult<StatusCode> {
    validate::send_key("vérificateur", &req.verifier)?;
    validate::send_key("part", &req.share)?;
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO session_pins (session_id, verifier_hash, share) VALUES ($1, $2, $3)
         ON CONFLICT (session_id) DO UPDATE
         SET verifier_hash = EXCLUDED.verifier_hash, share = EXCLUDED.share, failed_attempts = 0, created_at = now()",
    )
    .bind(user.session_id)
    .bind(guivault_crypto::token_hash(&req.verifier).as_slice())
    .bind(&req.share)
    .execute(&mut *tx)
    .await?;
    Audit::new("session.pin_set")
        .actor(user.id)
        .target(user.session_id)
        .ip(ip)
        .write(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// La part contre le bon vérificateur. Un mauvais compte ; le 5ᵉ efface.
pub async fn unlock(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Json(req): Json<SessionPinUnlockRequest>,
) -> ApiResult<Json<SessionPinShare>> {
    validate::send_key("vérificateur", &req.verifier)?;
    let mut tx = state.db.begin().await?;
    // Verrouillée : deux essais simultanés ne comptent pas pour un.
    let row: Option<(Vec<u8>, Vec<u8>, i32)> = sqlx::query_as(
        "SELECT verifier_hash, share, failed_attempts FROM session_pins WHERE session_id = $1 FOR UPDATE",
    )
    .bind(user.session_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((verifier_hash, share, failed)) = row else {
        return Err(no_pin());
    };
    let presented = guivault_crypto::token_hash(&req.verifier);
    if bool::from(presented.as_slice().ct_eq(&verifier_hash)) {
        if failed > 0 {
            sqlx::query("UPDATE session_pins SET failed_attempts = 0 WHERE session_id = $1")
                .bind(user.session_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        return Ok(Json(SessionPinShare { share }));
    }
    let failed = failed + 1;
    let remaining = MAX_ATTEMPTS - failed;
    if remaining <= 0 {
        sqlx::query("DELETE FROM session_pins WHERE session_id = $1")
            .bind(user.session_id)
            .execute(&mut *tx)
            .await?;
        Audit::new("session.pin_locked")
            .actor(user.id)
            .target(user.session_id)
            .ip(ip)
            .write(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::new(
            StatusCode::GONE,
            "pin_locked",
            "trop d'essais : le code PIN ne sert plus, utilisez le mot de passe maître",
        ));
    }
    sqlx::query("UPDATE session_pins SET failed_attempts = $2 WHERE session_id = $1")
        .bind(user.session_id)
        .bind(failed)
        .execute(&mut *tx)
        .await?;
    Audit::new("session.pin_failed")
        .actor(user.id)
        .target(user.session_id)
        .ip(ip)
        .meta(serde_json::json!({ "remaining": remaining }))
        .write(&mut *tx)
        .await?;
    tx.commit().await?;
    Err(AppError::new(
        StatusCode::FORBIDDEN,
        "invalid_pin",
        format!("code PIN incorrect — essais restants : {remaining}"),
    )
    .with_extra(serde_json::json!({ "remaining": remaining })))
}

/// Retirer le PIN de la session (idempotent).
pub async fn delete(State(state): State<AppState>, user: AuthUser, ClientIp(ip): ClientIp) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let removed = sqlx::query("DELETE FROM session_pins WHERE session_id = $1")
        .bind(user.session_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed > 0 {
        Audit::new("session.pin_cleared")
            .actor(user.id)
            .target(user.session_id)
            .ip(ip)
            .write(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn no_pin() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        "no_pin",
        "pas de code PIN pour cette session : utilisez le mot de passe maître",
    )
}
