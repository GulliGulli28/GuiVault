//! Les droits d'écriture par élément (`docs/DROITS.md`) : tout membre les
//! lit (son client sait ce qu'il peut modifier), les admins les posent. Le
//! refus lui-même est dans `db::require_item_write`, par lequel passe toute
//! écriture d'un item.
use crate::audit::Audit;
use crate::auth::{AuthUser, ClientIp};
use crate::db;
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use guivault_protocol::{ItemRule, ItemRules, PutItemRulesRequest, Role, ServerEvent};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Au-delà, `400 too_many_rules` : une règle par membre ou groupe suffit.
const MAX_RULES: usize = 500;

type RuleRow = (Uuid, Option<Uuid>, Option<Uuid>, bool);

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vault_id): Path<Uuid>,
) -> ApiResult<Json<Vec<ItemRules>>> {
    db::vault_for_user(&state.db, user.id, vault_id).await?;
    let rows: Vec<RuleRow> = sqlx::query_as(
        "SELECT item_id, user_id, group_id, can_write FROM item_rules WHERE vault_id = $1
         ORDER BY item_id, group_id NULLS FIRST, user_id",
    )
    .bind(vault_id)
    .fetch_all(&state.db)
    .await?;
    let mut by_item: BTreeMap<Uuid, Vec<ItemRule>> = BTreeMap::new();
    for (item_id, user_id, group_id, can_write) in rows {
        by_item.entry(item_id).or_default().push(ItemRule {
            user_id,
            group_id,
            can_write,
        });
    }
    Ok(Json(
        by_item
            .into_iter()
            .map(|(item_id, rules)| ItemRules { item_id, rules })
            .collect(),
    ))
}

/// Remplace toutes les règles d'un item vivant. Un sujet par règle, qui
/// existe dans le vault ; pas de règle pour un admin ou le propriétaire
/// (sans effet sur eux, elle tromperait).
pub async fn put(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Path((vault_id, item_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<PutItemRulesRequest>,
) -> ApiResult<Json<ItemRules>> {
    let v = db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    if v.kind == "personal" {
        return Err(AppError::bad_request(
            "personal_vault",
            "le vault personnel n'a pas de droits par élément",
        ));
    }
    if req.rules.len() > MAX_RULES {
        return Err(AppError::bad_request(
            "too_many_rules",
            format!("{MAX_RULES} règles au plus par élément"),
        ));
    }
    let mut seen = HashSet::new();
    for r in &req.rules {
        let subject = match (r.user_id, r.group_id) {
            (Some(u), None) => u,
            (None, Some(g)) => g,
            _ => {
                return Err(AppError::bad_request(
                    "invalid_rule",
                    "une règle vise un membre ou un groupe, pas les deux",
                ));
            }
        };
        if !seen.insert(subject) {
            return Err(AppError::bad_request(
                "invalid_rule",
                "deux règles pour le même membre ou groupe",
            ));
        }
    }

    let mut tx = state.db.begin().await?;
    let (live,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM items WHERE vault_id = $1 AND id = $2 AND deleted_at IS NULL)")
            .bind(vault_id)
            .bind(item_id)
            .fetch_one(&mut *tx)
            .await?;
    if !live {
        return Err(AppError::not_found("item"));
    }
    let members: Vec<(Uuid, String)> = sqlx::query_as("SELECT user_id, role FROM vault_members WHERE vault_id = $1")
        .bind(vault_id)
        .fetch_all(&mut *tx)
        .await?;
    let roles: BTreeMap<Uuid, Role> = members
        .into_iter()
        .map(|(u, r)| (u, Role::parse(&r).unwrap_or(Role::Reader)))
        .collect();
    let groups: Vec<(Uuid,)> = sqlx::query_as("SELECT id FROM vault_groups WHERE vault_id = $1")
        .bind(vault_id)
        .fetch_all(&mut *tx)
        .await?;
    let groups: HashSet<Uuid> = groups.into_iter().map(|(g,)| g).collect();
    for r in &req.rules {
        if let Some(u) = r.user_id {
            match roles.get(&u) {
                None => {
                    return Err(AppError::bad_request(
                        "unknown_member",
                        format!("{u} n'est pas membre du vault"),
                    ));
                }
                Some(role) if *role >= Role::Admin => {
                    return Err(AppError::bad_request(
                        "invalid_rule",
                        "un admin ou le propriétaire peut toujours tout modifier",
                    ));
                }
                Some(_) => {}
            }
        }
        if let Some(g) = r.group_id
            && !groups.contains(&g)
        {
            return Err(AppError::bad_request(
                "unknown_group",
                format!("{g} n'est pas un groupe du vault"),
            ));
        }
    }

    sqlx::query("DELETE FROM item_rules WHERE vault_id = $1 AND item_id = $2")
        .bind(vault_id)
        .bind(item_id)
        .execute(&mut *tx)
        .await?;
    for r in &req.rules {
        sqlx::query(
            "INSERT INTO item_rules (vault_id, item_id, user_id, group_id, can_write) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(vault_id)
        .bind(item_id)
        .bind(r.user_id)
        .bind(r.group_id)
        .bind(r.can_write)
        .execute(&mut *tx)
        .await?;
    }
    Audit::new("item.rules")
        .actor(user.id)
        .vault(vault_id)
        .target(item_id)
        .ip(ip)
        .meta(serde_json::json!({
            "grants": req.rules.iter().filter(|r| r.can_write).count(),
            "denials": req.rules.iter().filter(|r| !r.can_write).count(),
        }))
        .write(&mut *tx)
        .await?;
    tx.commit().await?;

    let everyone: Vec<Uuid> = roles.keys().copied().collect();
    state
        .events
        .publish(everyone, ServerEvent::MembershipChanged { vault_id });
    Ok(Json(ItemRules {
        item_id,
        rules: req.rules,
    }))
}
