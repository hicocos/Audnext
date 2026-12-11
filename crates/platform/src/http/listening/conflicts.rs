use axum::http::StatusCode;

use super::*;
use crate::{
    http::{
        books::{cursor_scope, encode_time_cursor, time_cursor},
        catalog::check_page,
        playback::RESUME_REQUIRED,
    },
    pg::playback::{BranchMode, Progress},
};

const VISIBLE: &str = "
    FROM playback_conflicts c JOIN playback_batches b USING(user_id,batch_id)
    JOIN playback_sessions s USING(session_id) JOIN catalog_items i USING(item_id)
    JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=c.user_id AND g.can_read AND NOT i.hidden
    LEFT JOIN user_progress p ON p.user_id=c.user_id AND p.item_id=s.item_id
    WHERE c.user_id=$1";

const PROJECTION: &str = "
    c.candidate || jsonb_build_object(
        'current_media_version_id', i.version_id,
        'current', jsonb_build_object('item_id', s.item_id, 'revision', COALESCE(p.revision,0), 'position', p.position)
    )";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filters {
    #[serde(default = "super::super::catalog::default_limit")]
    limit: usize,
    cursor: Option<String>,
    item_id: Option<String>,
    state: Option<ConflictState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ConflictState {
    Pending,
    Resolved,
}

impl ConflictState {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Resolved => "resolved",
        }
    }
}

pub(super) async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<Page<Value>>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    check_page(query.limit, query.cursor.as_deref())?;
    let item = query.item_id.as_deref().map(uuid).transpose()?;
    let state = query.state.as_ref().map(ConflictState::as_str);
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    if let Some(item) = item {
        store::book(&mut conn, principal.user_id, item, false).await?;
    }
    let scope = cursor_scope("conflicts", principal.user_id, (item, state));
    let after = time_cursor(&scope, query.cursor.as_deref())?;
    let rows: Vec<(Uuid, DateTime<Utc>, SqlJson<Value>)> = sqlx::query_as(&format!(
        "SELECT c.conflict_id,c.committed_at,{PROJECTION} {VISIBLE}
         AND ($2::uuid IS NULL OR s.item_id=$2) AND ($3::text IS NULL OR c.candidate->>'state'=$3)
         AND ($4::uuid IS NULL OR (c.committed_at,c.conflict_id)<($5,$4))
         ORDER BY c.committed_at DESC,c.conflict_id DESC LIMIT $6"
    ))
    .bind(principal.user_id)
    .bind(item)
    .bind(state)
    .bind(after.map(|p| p.0))
    .bind(after.map(|p| p.1))
    .bind((query.limit + 1) as i64)
    .fetch_all(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |(id, time, _)| {
        encode_time_cursor(&scope, *id, *time)
    });
    Ok(Json(Page {
        items: result.items.into_iter().map(|(_, _, v)| v.0).collect(),
        next_cursor: result.next_cursor,
    }))
}

pub(super) async fn read(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let value: SqlJson<Value> = sqlx::query_scalar(&format!(
        "SELECT {PROJECTION} {VISIBLE} AND c.conflict_id=$2"
    ))
    .bind(principal.user_id)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    Ok(Json(value.0))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Branch,
    Current,
    Position,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolve {
    expected_revision: i64,
    expected_media_version_id: Uuid,
    choice: Choice,
    #[serde(default, deserialize_with = "super::super::books::present")]
    position: Option<Position>,
}

pub(super) async fn resolve(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Resolve>(request).await?;
    valid_revision(cmd.expected_revision)?;
    if matches!(cmd.choice, Choice::Position) != cmd.position.is_some() {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "resolveConflict",
        id.to_string(),
        digest,
    )?;
    let user = principal.user_id;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    // The same user lock orders both batch commits and resolutions. The
    // playback control row stays independent of these writes.
    batches::user_lock(&mut tx, user).await?;
    let (session, item, mut candidate): (Uuid, Uuid, SqlJson<Value>) = sqlx::query_as(&format!(
        "SELECT s.session_id,s.item_id,c.candidate {VISIBLE} AND c.conflict_id=$2"
    ))
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    let cursor = store::lock_branch_progress(&mut tx, session).await?;
    let current_version = store::book(&mut tx, user, item, true).await?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }
    if cursor.conflict_id != Some(id) || candidate["state"] != "pending" {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "CONFLICT_RESOLVED",
            "候选已解决",
        ));
    }
    let current = store::progress(&mut tx, user, item).await?;
    if current.revision != cmd.expected_revision {
        return Err(Problem::Revision(current.revision));
    }
    if current_version != Some(cmd.expected_media_version_id) {
        return Err(Problem::Related(
            "MEDIA_VERSION_CHANGED",
            "current_media_version_id",
            current_version,
        ));
    }
    let layout = store::position_layout(&mut tx, item, cmd.expected_media_version_id).await?;
    if !layout.complete() {
        return Err(RESUME_REQUIRED);
    }
    let (choice, mode, old) = match cmd.choice {
        Choice::Branch => ("branch", BranchMode::Progress, Some(cursor.last_position.0)),
        Choice::Current => ("current", BranchMode::HistoryOnly, current.position),
        Choice::Position => ("position", BranchMode::HistoryOnly, None),
    };
    let position = if let Some(position) = cmd.position {
        if !layout.includes(position) {
            return Err(INVALID_POSITION);
        }
        Some(position)
    } else if let Some(old) = old {
        if layout.includes(old) {
            Some(old)
        } else {
            let from = store::position_layout(&mut tx, item, old.media_version_id).await?;
            Some(layout.map(&from, old).ok_or(RESUME_REQUIRED)?)
        }
    } else {
        None
    };
    let revision = current.revision + 1;
    let progress = Progress {
        item_id: item,
        revision,
        position,
    };
    let value = json!({
        "conflict_id": id, "state": "resolved", "choice": choice, "progress": progress,
        "next_base_revision": revision, "branch_mode": mode,
    });
    candidate["state"] = json!("resolved");
    candidate["resolution"] = value.clone();
    store::set_progress(&mut tx, user, item, revision, position).await?;
    sqlx::query("UPDATE playback_conflicts SET candidate=$2 WHERE conflict_id=$1")
        .bind(id)
        .bind(candidate)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("UPDATE playback_branch_progress SET branch_mode=$2,base_revision=$3,conflict_id=NULL WHERE session_id=$1")
        .bind(session).bind(mode).bind(revision).execute(&mut *tx).await.map_err(pg::Error::from)?;
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}
