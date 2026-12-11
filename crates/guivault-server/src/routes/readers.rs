//! La lecture restreinte d'un élément (`docs/DROITS.md`, étape 3). Le
//! serveur garde la liste des lecteurs et une enveloppe de la clé de
//! l'élément par lecteur effectif ; il ne sait ouvrir ni l'une ni l'autre.
//! Ce qu'il garantit : l'élément, ses versions et ses enveloppes changent
//! ensemble, et chaque lecteur effectif a la sienne — ni plus, ni moins.
use crate::audit::Audit;
use crate::auth::{AuthUser, ClientIp};
use crate::db::{self, ItemRow};
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use crate::validate;
use axum::Json;
use axum::extract::{Path, State};
use guivault_protocol::{
    AddItemKeysRequest, Item, ItemReader, ItemReaders, MissingItemKey, PutItemReadersRequest, Role, ServerEvent,
};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// `GET /vaults/{id}/readers` : les lecteurs listés de chaque élément
/// restreint (tout membre : son client dit qui lit quoi).
pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vault_id): Path<Uuid>,
) -> ApiResult<Json<Vec<ItemReaders>>> {
    db::vault_for_user(&state.db, user.id, vault_id).await?;
    let rows: Vec<(Uuid, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(&format!(
        "SELECT x.item_id, r.user_id, r.group_id FROM ({}) x
         LEFT JOIN item_readers r ON r.vault_id = x.vault_id AND r.item_id = x.item_id
         WHERE x.vault_id = $1
         ORDER BY x.item_id, r.group_id NULLS FIRST, r.user_id",
        db::RESTRICTED_ITEMS
    ))
    .bind(vault_id)
    .fetch_all(&state.db)
    .await?;
    let mut by_item: BTreeMap<Uuid, Vec<ItemReader>> = BTreeMap::new();
    for (item_id, user_id, group_id) in rows {
        // Sans lecteur listé (le dernier est parti) : les admins seuls.
        let readers = by_item.entry(item_id).or_default();
        if user_id.is_some() || group_id.is_some() {
            readers.push(ItemReader { user_id, group_id });
        }
    }
    Ok(Json(
        by_item
            .into_iter()
            .map(|(item_id, readers)| ItemReaders { item_id, readers })
            .collect(),
    ))
}

/// `PUT /vaults/{id}/items/{item_id}/readers` : restreindre la lecture,
/// la changer, renouveler la clé, ou la rendre à tous (`readers` vide).
pub async fn put(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Path((vault_id, item_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<PutItemReadersRequest>,
) -> ApiResult<Json<Item>> {
    let v = db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    if v.kind == "personal" {
        return Err(AppError::bad_request(
            "personal_vault",
            "le vault personnel n'a pas de lecture restreinte",
        ));
    }
    for k in &req.keys {
        validate::wrapped_vault_key(&k.wrapped_key)?;
    }
    for r in &req.versions {
        validate::item("x", &r.ciphertext, state.config.max_item_bytes)?;
    }
    let mut seen = HashSet::new();
    for r in &req.readers {
        let subject = match (r.user_id, r.group_id) {
            (Some(u), None) => u,
            (None, Some(g)) => g,
            _ => {
                return Err(AppError::bad_request(
                    "invalid_rule",
                    "un lecteur est un membre ou un groupe",
                ));
            }
        };
        if !seen.insert(subject) {
            return Err(AppError::bad_request("invalid_rule", "deux fois le même lecteur"));
        }
    }

    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT 1 FROM vaults WHERE id = $1 FOR UPDATE")
        .bind(vault_id)
        .execute(&mut *tx)
        .await?;
    let current =
        sqlx::query_as::<_, ItemRow>("SELECT * FROM items WHERE vault_id = $1 AND id = $2 AND deleted_at IS NULL")
            .bind(vault_id)
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::not_found("item"))?;
    validate::item(&current.item_type, &req.ciphertext, state.config.max_item_bytes)?;
    if current.revision != req.base_revision {
        drop(tx);
        let mut current = [Item::from(current)];
        db::attach_item_keys(&state.db, vault_id, user.id, &mut current).await?;
        let [current] = current;
        return Err(AppError::conflict(
            "revision_mismatch",
            "l'item a été modifié depuis votre dernière lecture",
        )
        .with_extra(serde_json::json!({ "current": current })));
    }
    let manifest = db::next_manifest(
        &db::locked_manifest(&mut tx, vault_id).await?,
        req.manifest.as_ref(),
        state.config.max_item_bytes,
    )?;

    // Les lecteurs listés existent dans le vault ; un admin n'y figure pas
    // (il lit toujours).
    let members: Vec<(Uuid, String)> = sqlx::query_as("SELECT user_id, role FROM vault_members WHERE vault_id = $1")
        .bind(vault_id)
        .fetch_all(&mut *tx)
        .await?;
    let roles: BTreeMap<Uuid, Role> = members
        .into_iter()
        .map(|(u, r)| (u, Role::parse(&r).unwrap_or(Role::Reader)))
        .collect();
    let mut effective: HashSet<Uuid> = HashSet::new();
    for r in &req.readers {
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
                        "un admin ou le propriétaire lit toujours",
                    ));
                }
                Some(_) => {
                    effective.insert(u);
                }
            }
        }
        if let Some(g) = r.group_id {
            let users: Vec<(Uuid,)> =
                sqlx::query_as("SELECT user_id FROM vault_group_members WHERE vault_id = $1 AND group_id = $2")
                    .bind(vault_id)
                    .bind(g)
                    .fetch_all(&mut *tx)
                    .await?;
            let (exists,): (bool,) =
                sqlx::query_as("SELECT EXISTS (SELECT 1 FROM vault_groups WHERE vault_id = $1 AND id = $2)")
                    .bind(vault_id)
                    .bind(g)
                    .fetch_one(&mut *tx)
                    .await?;
            if !exists {
                return Err(AppError::bad_request(
                    "unknown_group",
                    format!("{g} n'est pas un groupe du vault"),
                ));
            }
            effective.extend(users.into_iter().map(|(u,)| u));
        }
    }
    if !req.readers.is_empty() {
        effective.extend(roles.iter().filter(|(_, r)| **r >= Role::Admin).map(|(u, _)| *u));
    }
    // Une enveloppe par lecteur effectif, exactement.
    let sent: HashSet<Uuid> = req.keys.iter().map(|k| k.user_id).collect();
    if sent.len() != req.keys.len() || sent != effective {
        return Err(AppError::bad_request(
            "incomplete_keys",
            "il faut une enveloppe de la clé pour chaque lecteur, et pour eux seuls",
        ));
    }
    // Toutes les versions précédentes de l'élément, re-scellées.
    let stored: Vec<(i64,)> = sqlx::query_as("SELECT revision FROM item_versions WHERE vault_id = $1 AND item_id = $2")
        .bind(vault_id)
        .bind(item_id)
        .fetch_all(&mut *tx)
        .await?;
    let stored: HashSet<i64> = stored.into_iter().map(|(r,)| r).collect();
    let resealed: HashSet<i64> = req.versions.iter().map(|v| v.revision).collect();
    if !stored.is_subset(&resealed) {
        return Err(AppError::bad_request(
            "incomplete_versions",
            "il manque une version précédente re-scellée",
        ));
    }
    for v in &req.versions {
        sqlx::query("UPDATE item_versions SET ciphertext = $4 WHERE vault_id = $1 AND item_id = $2 AND revision = $3")
            .bind(vault_id)
            .bind(item_id)
            .bind(v.revision)
            .bind(&v.ciphertext)
            .execute(&mut *tx)
            .await?;
    }

    // L'élément re-scellé, sans version de plus : le contenu ne change pas.
    let rev = db::bump_revision(&mut *tx, vault_id).await?;
    let row = sqlx::query_as::<_, ItemRow>(
        "UPDATE items SET ciphertext = $3, revision = $4, updated_at = now() WHERE vault_id = $1 AND id = $2 RETURNING *",
    )
    .bind(vault_id)
    .bind(item_id)
    .bind(&req.ciphertext)
    .bind(rev)
    .fetch_one(&mut *tx)
    .await?;
    if let Some((blob, revision)) = &manifest {
        db::store_manifest(&mut tx, vault_id, blob, *revision).await?;
    }
    sqlx::query("DELETE FROM item_readers WHERE vault_id = $1 AND item_id = $2")
        .bind(vault_id)
        .bind(item_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM item_keys WHERE vault_id = $1 AND item_id = $2")
        .bind(vault_id)
        .bind(item_id)
        .execute(&mut *tx)
        .await?;
    // La clé a changé : les enveloppes d'urgence de l'ancienne ne servent
    // plus ; le client du propriétaire les refait (`emergency::missing_item_keys`).
    sqlx::query("DELETE FROM emergency_item_keys WHERE vault_id = $1 AND item_id = $2")
        .bind(vault_id)
        .bind(item_id)
        .execute(&mut *tx)
        .await?;
    for r in &req.readers {
        sqlx::query("INSERT INTO item_readers (vault_id, item_id, user_id, group_id) VALUES ($1, $2, $3, $4)")
            .bind(vault_id)
            .bind(item_id)
            .bind(r.user_id)
            .bind(r.group_id)
            .execute(&mut *tx)
            .await?;
    }
    for k in &req.keys {
        sqlx::query("INSERT INTO item_keys (vault_id, item_id, user_id, wrapped_key) VALUES ($1, $2, $3, $4)")
            .bind(vault_id)
            .bind(item_id)
            .bind(k.user_id)
            .bind(&k.wrapped_key)
            .execute(&mut *tx)
            .await?;
    }
    Audit::new("item.readers")
        .actor(user.id)
        .vault(vault_id)
        .target(item_id)
        .ip(ip)
        .meta(serde_json::json!({ "readers": req.readers.len(), "keys": req.keys.len(), "revision": rev }))
        .write(&mut *tx)
        .await?;
    tx.commit().await?;
    state
        .events
        .vault(
            &state.db,
            vault_id,
            ServerEvent::VaultChanged {
                vault_id,
                revision: rev,
            },
        )
        .await?;
    let mut item = [Item::from(row)];
    db::attach_item_keys(&state.db, vault_id, user.id, &mut item).await?;
    let [item] = item;
    Ok(Json(item))
}

/// `GET /vaults/{id}/item-keys/missing` (admins) : les lecteurs effectifs
/// qui attendent encore leur enveloppe.
pub async fn missing(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vault_id): Path<Uuid>,
) -> ApiResult<Json<Vec<MissingItemKey>>> {
    db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(
        db::missing_item_keys(&mut conn, vault_id)
            .await?
            .into_iter()
            .map(|(item_id, user_id)| MissingItemKey { item_id, user_id })
            .collect(),
    ))
}

/// `POST /vaults/{id}/item-keys` (admins) : poser des enveloppes qui
/// manquent — seulement celles-là.
pub async fn add(
    State(state): State<AppState>,
    user: AuthUser,
    ClientIp(ip): ClientIp,
    Path(vault_id): Path<Uuid>,
    Json(req): Json<AddItemKeysRequest>,
) -> ApiResult<axum::http::StatusCode> {
    db::vault_with_role(&state.db, user.id, vault_id, Role::Admin).await?;
    for k in &req.keys {
        validate::wrapped_vault_key(&k.wrapped_key)?;
    }
    let mut tx = state.db.begin().await?;
    let missing: HashSet<(Uuid, Uuid)> = db::missing_item_keys(&mut tx, vault_id).await?.into_iter().collect();
    for k in &req.keys {
        if !missing.contains(&(k.item_id, k.user_id)) {
            return Err(AppError::bad_request(
                "unexpected_key",
                format!("{} n'attend pas de clé pour {}", k.user_id, k.item_id),
            ));
        }
        sqlx::query("INSERT INTO item_keys (vault_id, item_id, user_id, wrapped_key) VALUES ($1, $2, $3, $4)")
            .bind(vault_id)
            .bind(k.item_id)
            .bind(k.user_id)
            .bind(&k.wrapped_key)
            .execute(&mut *tx)
            .await?;
    }
    Audit::new("item.keys_added")
        .actor(user.id)
        .vault(vault_id)
        .ip(ip)
        .meta(serde_json::json!({ "keys": req.keys.len() }))
        .write(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
