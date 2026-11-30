//! Les groupes d'un vault partagé (`docs/DROITS.md`) : des membres du vault,
//! nommés (nom scellé sous la clé du vault, que le serveur ne lit pas), que
//! les règles d'un élément citeront. Tout membre les lit ; les admins les
//! écrivent.
use crate::audit::Audit;
use crate::auth::{AuthUser, ClientIp};
use crate::db;
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use crate::validate;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use guivault_protocol::{PutVaultGroupRequest, Role, ServerEvent, VaultGroup};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Au-delà, `400 too_many_groups` : de quoi organiser un vault, pas plus.
const MAX_GROUPS: i64 = 200;

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vault_id): Path<Uuid>,
) -> ApiResult<Json<Vec<VaultGroup>>> {
    db::vault_for_user(&state.db, user.id, vault_id).await?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(groups_of(&mut conn, vault_id).await?))
}

/// Les groupes d'un vault et leurs membres, par date de création.
pub async fn groups_of(db: &mut sqlx::PgConnection, vault_id: Uuid) -> ApiResult<Vec<VaultGroup>> {
    let groups: Vec<(Uuid, Option<Vec<u8>>, DateTime<Utc>)> =
        sqlx::query_as("SELECT id, name_enc, updated_at FROM vault_groups WHERE vault_id = $1 ORDER BY created_at, id")
            .bind(vault_id)
            .fetch_all(&mut *db)
            .await?;
    let members: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT group_id, user_id FROM vault_group_members WHERE vault_id = $1 ORDER BY user_id")
            .bind(vault_id)
            .fetch_all(&mut *db)
            .await?;
    let mut by_group: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for (g, u) in members {
        by_group.entry(g).or_default().push(u);
    }
    Ok(groups
        .into_iter()
        .map(|(id, name_enc, updated_at)| VaultGroup {
            id,
            name_enc,
            members: by_group.remove(&id).unwrap_or_default(),
            updated_at,
        })
        .collect())
}

/// Créer ou réécrire un groupe : son nom et tous ses membres, qui doivent
/// être membres du vault.
pub async fn put(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Path((vault_id, group_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<PutVaultGroupRequest>,
) -> ApiResult<Json<VaultGroup>> {
    validate::name_enc(&req.name_enc)?;
    let v = db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    if v.kind == "personal" {
        return Err(AppError::bad_request(
            "personal_vault",
            "le vault personnel n'a pas de groupes",
        ));
    }
    let wanted: HashSet<Uuid> = req.members.iter().copied().collect();

    let mut tx = state.db.begin().await?;
    let members: Vec<(Uuid,)> = sqlx::query_as("SELECT user_id FROM vault_members WHERE vault_id = $1")
        .bind(vault_id)
        .fetch_all(&mut *tx)
        .await?;
    let known: HashSet<Uuid> = members.into_iter().map(|(u,)| u).collect();
    if let Some(stranger) = wanted.iter().find(|u| !known.contains(u)) {
        return Err(AppError::bad_request(
            "unknown_member",
            format!("{stranger} n'est pas membre du vault"),
        ));
    }
    let (exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM vault_groups WHERE vault_id = $1 AND id = $2)")
            .bind(vault_id)
            .bind(group_id)
            .fetch_one(&mut *tx)
            .await?;
    if !exists {
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM vault_groups WHERE vault_id = $1")
            .bind(vault_id)
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_GROUPS {
            return Err(AppError::bad_request(
                "too_many_groups",
                format!("{MAX_GROUPS} groupes au plus par vault"),
            ));
        }
    }
    sqlx::query(
        "INSERT INTO vault_groups (vault_id, id, name_enc) VALUES ($1, $2, $3)
         ON CONFLICT (vault_id, id) DO UPDATE SET name_enc = EXCLUDED.name_enc, updated_at = now()",
    )
    .bind(vault_id)
    .bind(group_id)
    .bind(&req.name_enc)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM vault_group_members WHERE vault_id = $1 AND group_id = $2")
        .bind(vault_id)
        .bind(group_id)
        .execute(&mut *tx)
        .await?;
    for member in &wanted {
        sqlx::query("INSERT INTO vault_group_members (vault_id, group_id, user_id) VALUES ($1, $2, $3)")
            .bind(vault_id)
            .bind(group_id)
            .bind(member)
            .execute(&mut *tx)
            .await?;
    }
    // Sorti du groupe : plus lecteur des éléments qu'il ouvrait.
    db::prune_item_keys(&mut tx, vault_id).await?;
    Audit::new(if exists { "group.update" } else { "group.create" })
        .actor(user.id)
        .vault(vault_id)
        .target(group_id)
        .ip(ip)
        .meta(serde_json::json!({ "members": wanted.len() }))
        .write(&mut *tx)
        .await?;
    let group = groups_of(&mut tx, vault_id)
        .await?
        .into_iter()
        .find(|g| g.id == group_id)
        .ok_or_else(|| AppError::not_found("groupe"))?;
    tx.commit().await?;
    notify(&state, vault_id).await?;
    Ok(Json(group))
}

pub async fn delete(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Path((vault_id, group_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    let mut tx = state.db.begin().await?;
    let res = sqlx::query("DELETE FROM vault_groups WHERE vault_id = $1 AND id = $2")
        .bind(vault_id)
        .bind(group_id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("groupe"));
    }
    db::prune_item_keys(&mut tx, vault_id).await?;
    Audit::new("group.delete")
        .actor(user.id)
        .vault(vault_id)
        .target(group_id)
        .ip(ip)
        .write(&mut *tx)
        .await?;
    tx.commit().await?;
    notify(&state, vault_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Les membres du vault relisent leurs droits (`MembershipChanged`, que
/// tous les clients connaissent déjà).
async fn notify(state: &AppState, vault_id: Uuid) -> ApiResult<()> {
    let members: Vec<(Uuid,)> = sqlx::query_as("SELECT user_id FROM vault_members WHERE vault_id = $1")
        .bind(vault_id)
        .fetch_all(&state.db)
        .await?;
    state.events.publish(
        members.into_iter().map(|(u,)| u).collect(),
        ServerEvent::MembershipChanged { vault_id },
    );
    Ok(())
}
