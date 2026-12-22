//! A confirmation is valid only for the same actor, operation, records and
//! usage counters. A concurrent redemption invalidates the whole selection.
use super::*;
use crate::http::cleanup::{LIMIT, Preview};
use pg::accounts::audit;

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Disable,
    Enable,
    Revoke,
    Delete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    kind: Kind,
    ids: Option<Vec<Uuid>>,
    batch_id: Option<Uuid>,
    action: Action,
    snapshot: Option<String>,
}

pub(super) async fn change(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Preview>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Change>(request).await?;
    if !valid_selection(input.ids.as_deref(), input.batch_id) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let kind = input.kind.name();
    let (table, id) = match input.kind {
        Kind::Invite => ("invitations", "invite_id"),
        Kind::Renewal => ("renewal_codes", "voucher_id"),
    };
    let (action, condition, update) = match input.action {
        Action::Disable => (
            "disable",
            "status='active'",
            "disabled_at=clock_timestamp()",
        ),
        Action::Enable => ("enable", "status='disabled'", "disabled_at=NULL"),
        Action::Revoke => (
            "revoke",
            "status IN ('active','disabled')",
            "revoked_at=clock_timestamp()",
        ),
        Action::Delete => (
            "delete",
            "c.uses=0",
            "removed_at=clock_timestamp(),revoked_at=coalesce(revoked_at,clock_timestamp())",
        ),
    };
    // Use the batch-before-code ordering of the generator, group editor and
    // legacy removal API. Do not allow more codes to appear in a stopped batch.
    let batches: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT batch_id,generated<quantity AND cancelled_at IS NULL FROM invite_batches
         WHERE kind=$1 AND (batch_id=$2 OR batch_id IN (
            SELECT batch_id FROM membership_codes WHERE kind=$1 AND code_id=ANY($3)))
         ORDER BY batch_id FOR NO KEY UPDATE",
    )
    .bind(kind)
    .bind(input.batch_id)
    .bind(input.ids.as_deref())
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if batches.is_empty() {
        return Err(Problem::Missing);
    }
    let pending = batches.iter().any(|(_, p)| *p);
    if pending && (input.action != Action::Revoke || input.batch_id.is_none()) {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "CODE_BATCH_PENDING",
            "请先完成生成或撤销未完成的批次",
        ));
    }
    // Only lock a bounded number of rows. Re-read the view after waiting
    // for a concurrent writer because a joined snapshot may be older.
    let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT c.code_id FROM {table} t JOIN membership_codes c ON c.code_id=t.{id}
         WHERE c.kind=$1 AND (c.batch_id=$2 OR c.code_id=ANY($3)) AND {condition}
         ORDER BY c.code_id LIMIT $4 FOR NO KEY UPDATE OF t"
    ))
    .bind(kind)
    .bind(input.batch_id)
    .bind(input.ids.as_deref())
    .bind((LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let mut rows:Vec<(Uuid,i64,i32)>=sqlx::query_as(&format!(
        "SELECT code_id,revision,uses FROM membership_codes c WHERE kind=$1 AND code_id=ANY($2) AND {condition} ORDER BY code_id"
    )).bind(kind).bind(&ids).fetch_all(&mut *tx).await.map_err(pg::Error::from)?;
    if rows.len() != ids.len()
        || input
            .ids
            .as_ref()
            .is_some_and(|items| items.len() != rows.len())
    {
        return Err(Problem::Conflict);
    }
    if rows.is_empty() && !(pending && input.action == Action::Revoke) {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "NO_ELIGIBLE_CODES",
            "没有符合条件的码，请刷新后重试",
        ));
    }
    let scope = format!("codes:{kind}:{action}:{:?}:{pending}", input.batch_id);
    let preview = if rows.is_empty() {
        // There may be no usable codes left while a paused batch still
        // has ungenerated entries. Only its outstanding job is cancelled.
        let mut job = Preview::check(
            &scope,
            actor.user_id,
            &mut vec![input.batch_id.ok_or(Problem::Conflict)?],
            input.snapshot.as_deref(),
        )?;
        job.count = 0;
        job
    } else {
        Preview::check(&scope, actor.user_id, &mut rows, input.snapshot.as_deref())?
    };
    if input.snapshot.is_some() {
        if pending && let Some(batch) = input.batch_id {
            sqlx::query(
                "UPDATE invite_batches SET cancelled_at=clock_timestamp() WHERE batch_id=$1",
            )
            .bind(batch)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        }
        let targets: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
        let count = sqlx::query(&format!(
            "UPDATE {table} SET {update},revision=revision+1 WHERE {id}=ANY($1)"
        ))
        .bind(&targets)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?
        .rows_affected();
        if count != preview.count as u64 {
            return Err(Problem::Conflict);
        }
        audit(&mut tx,None,Some(actor.user_id),"membership_codes_changed",json!({
            "kind":kind,"action":action,"batch_id":input.batch_id,"count":count,"code_ids":input.ids,
        })).await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}
