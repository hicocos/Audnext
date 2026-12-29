use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use serde::Serialize;

use super::*;
use crate::{
    pg::{
        catalog,
        identity::Principal,
        playback::{BranchMode, BranchProgress, PositionIndex, Session},
    },
    scan::cover::path_hash,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    batch_id: Uuid,
    branch_id: Uuid,
    base_revision: i64,
    events: Vec<Event>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Play,
    Pause,
    Seek,
    Stop,
    Listen,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Event {
    event_id: Uuid,
    session_id: Uuid,
    device_id: Uuid,
    sequence: i64,
    item_id: Uuid,
    media_version_id: Uuid,
    position: Position,
    action: Action,
    client_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        deserialize_with = "super::super::books::present",
        skip_serializing_if = "Option::is_none"
    )]
    listened_ms: Option<i32>,
    #[serde(
        default,
        deserialize_with = "super::super::books::present",
        skip_serializing_if = "Option::is_none"
    )]
    interval_start: Option<Position>,
}

impl Event {
    fn matches(&self, session: &Session) -> bool {
        self.session_id == session.session_id
            && self.item_id == session.item_id
            && self.device_id == session.device_id
            && self.media_version_id == session.version_id
    }

    fn history(
        &self,
        raw: &Value,
        positions: &PositionIndex,
        previous: Position,
        committed: DateTime<Utc>,
    ) -> Result<Option<Value>, Problem> {
        if raw.get("client_at").is_none()
            || raw["client_at"].as_str().is_some_and(|t| !t.ends_with('Z'))
        {
            return Err(Problem::InvalidFields);
        }
        if !positions.includes(self.position) {
            return Err(INVALID_POSITION);
        }
        match (&self.action, self.listened_ms, self.interval_start) {
            (Action::Listen, Some(ms), Some(start)) if (1..=120_000).contains(&ms) => {
                if start != previous || self.position.book_ms <= start.book_ms {
                    return Err(INVALID_POSITION);
                }
                Ok(Some(json!({
                    "event_id": self.event_id, "session_id": self.session_id, "device_id": self.device_id,
                    "interval_start": start, "position": self.position, "listened_ms": ms,
                    "client_at": self.client_at, "committed_at": committed,
                })))
            }
            (Action::Play | Action::Seek | Action::Pause | Action::Stop, None, None) => Ok(None),
            _ => Err(Problem::InvalidFields),
        }
    }
}

type SavedBatch = (Uuid, Vec<u8>, SqlJson<Value>);

async fn saved(
    conn: &mut PgConnection,
    user: Uuid,
    batch: Uuid,
) -> Result<Option<SavedBatch>, Problem> {
    Ok(sqlx::query_as("SELECT session_id,request_sha256,response FROM playback_batches WHERE user_id=$1 AND batch_id=$2")
        .bind(user).bind(batch).fetch_optional(conn).await.map_err(pg::Error::from)?)
}

// A marker is only visible to the original device while the book remains
// playable. It carries no response body and can never authorize a replay.
async fn archived(
    conn: &mut PgConnection,
    principal: &Principal,
    batch: Uuid,
) -> Result<Option<Problem>, Problem> {
    let visible: Option<bool> = sqlx::query_scalar(
        "SELECT a.device_id=$2 AND NOT i.hidden
            AND COALESCE(g.can_read AND COALESCE(g.can_play,true),false)
         FROM archived_playback_receipts a JOIN catalog_items i USING(item_id)
         LEFT JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=a.user_id
         WHERE a.user_id=$1 AND a.batch_id=$3",
    )
    .bind(principal.user_id)
    .bind(principal.device_id)
    .bind(batch)
    .fetch_optional(conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(visible.map(|allowed| {
        if allowed {
            Problem::Domain(StatusCode::GONE, "SYNC_RECEIPT_EXPIRED", "批次收据已归档")
        } else {
            Problem::Missing
        }
    }))
}

pub(super) async fn user_lock(conn: &mut PgConnection, user: Uuid) -> Result<(), Problem> {
    // All online batches for a user share the same deduplication namespace,
    // including across different books and devices.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,2))")
        .bind(user.to_string())
        .execute(conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(())
}

pub(super) async fn receipt(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    if let Some((session, _, value)) = saved(&mut conn, principal.user_id, id).await? {
        match store::session(&mut conn, &principal, session, false, false).await {
            Ok(_) => return Ok(Json(value.0)),
            Err(pg::Error::Missing) => {} // Retention may have run between the reads.
            Err(error) => return Err(error.into()),
        }
    }
    Err(archived(&mut conn, &principal, id)
        .await?
        .unwrap_or(Problem::Missing))
}

fn conflict_code(code: &'static str, message: &'static str) -> Problem {
    Problem::Domain(StatusCode::CONFLICT, code, message)
}

async fn reject_recorded(
    conn: &mut PgConnection,
    principal: &Principal,
    ids: &[Uuid],
    digests: &[Vec<u8>],
) -> Result<(), Problem> {
    let stored: Vec<(Uuid, Vec<u8>, Uuid)> = sqlx::query_as(
        "SELECT event_id,request_sha256,batch_id FROM playback_events WHERE user_id=$1 AND event_id=ANY($2)",
    ).bind(principal.user_id).bind(ids).fetch_all(conn).await.map_err(pg::Error::from)?;
    let stored = stored
        .into_iter()
        .map(|(id, digest, batch)| (id, (digest, batch)))
        .collect::<BTreeMap<_, _>>();
    for (id, digest) in ids.iter().zip(digests) {
        if let Some((old, batch)) = stored.get(id) {
            return Err(if old == digest {
                Problem::Related("EVENT_ALREADY_RECORDED", "original_batch_id", Some(*batch))
            } else {
                conflict_code("EVENT_KEY_REUSED", "同一事件 ID 已用于不同内容")
            });
        }
    }
    Ok(())
}

pub(super) async fn commit(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let mut trace = super::super::RequestTimings::new(&request, "progress_commit_timings");
    let headers = request.headers().clone();
    let (batch, raw) = super::super::input::with_body::<Batch>(request).await?;
    valid_revision(batch.base_revision)?;
    if !(1..=100).contains(&batch.events.len()) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let value = apply(&mut tx, &principal, &batch, &raw, BatchSource::Native).await?;
    trace
        .phase("commit", tx.commit())
        .await
        .map_err(pg::Error::from)?;
    Ok(Json(value))
}

pub(in crate::http) async fn record_report(
    conn: &mut PgConnection,
    principal: &Principal,
    session: &Session,
    cursor: &BranchProgress,
    position: Position,
    listened_ms: Option<i32>,
) -> Result<Value, Problem> {
    let batch = Batch {
        batch_id: Uuid::new_v4(),
        branch_id: session.branch_id,
        base_revision: cursor.base_revision,
        events: vec![Event {
            event_id: Uuid::new_v4(),
            session_id: session.session_id,
            device_id: session.device_id,
            sequence: cursor.next_sequence,
            item_id: session.item_id,
            media_version_id: session.version_id,
            position,
            action: if listened_ms.is_some() {
                Action::Listen
            } else {
                Action::Seek
            },
            client_at: None,
            listened_ms,
            interval_start: listened_ms.map(|_| cursor.last_position.0),
        }],
    };
    let raw = serde_json::to_value(&batch).map_err(|_| Problem::Unavailable("playback_event"))?;
    apply(conn, principal, &batch, &raw, BatchSource::AbsReport).await
}

enum BatchSource {
    Native,
    AbsReport,
}

async fn apply(
    conn: &mut PgConnection,
    principal: &Principal,
    batch: &Batch,
    raw: &Value,
    origin: BatchSource,
) -> Result<Value, Problem> {
    let session = match store::session(conn, principal, batch.branch_id, true, false).await {
        Ok(session) => session,
        Err(pg::Error::Missing) => {
            return Err(archived(conn, principal, batch.batch_id)
                .await?
                .unwrap_or(Problem::Missing));
        }
        Err(error) => return Err(error.into()),
    };
    user_lock(conn, principal.user_id).await?;
    let digest = catalog::digest(raw);
    if let Some((id, old, value)) = saved(conn, principal.user_id, batch.batch_id).await? {
        store::session(conn, principal, id, false, false).await?;
        if digest != old {
            return Err(conflict_code(
                "BATCH_KEY_REUSED",
                "同一批次 ID 已用于不同内容",
            ));
        }
        return Ok(value.0);
    }
    if let Some(error) = archived(conn, principal, batch.batch_id).await? {
        return Err(error);
    }
    let limit: i32 = sqlx::query_scalar("SELECT sync_batch FROM account_limits($1)")
        .bind(principal.user_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    if batch.events.len() > limit as usize {
        return Err(pg::Error::Quota("sync_batch", limit.into(), 1).into());
    }
    let session = store::session(conn, principal, session.session_id, false, false).await?;
    if !batch.events.iter().all(|event| event.matches(&session)) {
        return Err(Problem::InvalidFields);
    }
    let cursor = store::lock_branch_progress(conn, session.session_id).await?;
    let committed = cursor.committed_at;
    if committed >= session.sync_deadline_at {
        return Err(Problem::Domain(
            StatusCode::GONE,
            "SYNC_WINDOW_EXPIRED",
            "会话同步窗口已到期",
        ));
    }
    let raw_events = raw["events"].as_array().unwrap();
    let ids = batch
        .events
        .iter()
        .map(|event| event.event_id)
        .collect::<Vec<_>>();
    if ids.iter().copied().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(conflict_code("EVENT_KEY_REUSED", "批次内事件 ID 重复"));
    }
    let digests = raw_events.iter().map(catalog::digest).collect::<Vec<_>>();
    reject_recorded(conn, principal, &ids, &digests).await?;
    if let Some(id) = cursor.conflict_id {
        return Err(Problem::Related(
            "CONFLICT_PENDING",
            "conflict_id",
            Some(id),
        ));
    }
    if batch.base_revision != cursor.base_revision {
        return Err(Problem::Number(
            "BRANCH_BASE_MISMATCH",
            "expected_base_revision",
            cursor.base_revision,
        ));
    }
    for (event, expected) in batch.events.iter().zip(cursor.next_sequence..) {
        if event.sequence != expected || !(1..=MAX_SAFE).contains(&event.sequence) {
            return Err(Problem::Number(
                "SEQUENCE_MISMATCH",
                "expected_sequence",
                cursor.next_sequence,
            ));
        }
    }

    let current_version = store::book(conn, principal.user_id, session.item_id, true).await?;
    let track_ids: Vec<_> = batch
        .events
        .iter()
        .map(|event| event.position.track_id)
        .collect();
    let positions =
        PositionIndex::load(conn, session.item_id, session.version_id, &track_ids).await?;
    let mut previous = cursor.last_position.0;
    let mut history = Vec::with_capacity(ids.len());
    for (event, raw) in batch.events.iter().zip(raw_events) {
        history.push(event.history(raw, &positions, previous, committed)?);
        previous = event.position;
    }

    let server = store::progress(conn, principal.user_id, session.item_id).await?;
    // Some ABS players PATCH progress (or upload a local session) before
    // syncing that exact position. Preserve the listening event and catch
    // the branch up without a second progress write or a spurious conflict.
    // Native batches have an explicit base revision and keep strict checks.
    let already_confirmed = matches!(origin, BatchSource::AbsReport)
        && current_version == Some(session.version_id)
        && server.position == Some(previous);
    let mut reasons = Vec::new();
    let mapped = if cursor.branch_mode == BranchMode::Progress {
        let mapped = match current_version {
            Some(id) if id == session.version_id => Some(previous),
            Some(id) => {
                // Mapping must see repeated audio in both complete editions.
                let source =
                    store::position_layout(conn, session.item_id, session.version_id).await?;
                store::position_layout(conn, session.item_id, id)
                    .await?
                    .map(&source, previous)
            }
            None => None,
        };
        if server.revision != batch.base_revision && !already_confirmed {
            reasons.push("stale_revision");
        }
        if mapped.is_none() {
            reasons.push("unmapped_media_version");
        }
        mapped
    } else {
        None
    };
    let last = cursor.next_sequence + ids.len() as i64 - 1;
    let mut value = json!({
        "batch_id": batch.batch_id, "branch_id": batch.branch_id, "base_revision": batch.base_revision,
        "request_sha256": path_hash(&digest), "durable": true, "event_ids": ids,
        "accepted_through_sequence": last, "committed_at": committed,
    });
    let revision;
    let conflict;
    if cursor.branch_mode == BranchMode::HistoryOnly {
        revision = server.revision;
        conflict = None;
        value["outcome"] = json!("history_only");
        value["next_base_revision"] = json!(revision);
        value["position"] = json!(server.position);
    } else if let Some(position) = mapped.filter(|_| reasons.is_empty()) {
        conflict = None;
        if already_confirmed {
            revision = server.revision;
        } else {
            revision = server.revision + 1;
            store::set_progress(
                conn,
                principal.user_id,
                session.item_id,
                revision,
                Some(position),
            )
            .await?;
        }
        value["outcome"] = json!("applied");
        value["next_base_revision"] = json!(revision);
        value["position"] = json!(position);
    } else {
        revision = server.revision;
        conflict = Some(Uuid::new_v4());
        value["outcome"] = json!("conflict_pending");
        value["next_base_revision"] = Value::Null;
        value["position"] = json!(server.position);
        value["conflict_id"] = json!(conflict);
    }
    value["result_revision"] = json!(revision);
    let entries = batch
        .events
        .iter()
        .zip(digests)
        .zip(history)
        .map(|((event, sha), entry)| {
            json!({
                "event_id": event.event_id, "sequence": event.sequence, "digest": path_hash(&sha),
                "listened_ms": event.listened_ms, "entry": entry, "position": event.position,
            })
        })
        .collect::<Vec<_>>();
    sqlx::query(
        "WITH saved AS (
            INSERT INTO playback_batches(user_id,batch_id,session_id,request_sha256,response) VALUES($1,$2,$3,$7,$8) RETURNING user_id,batch_id,session_id
         )
         INSERT INTO playback_events(user_id,event_id,batch_id,session_id,item_id,sequence,request_sha256,listened_ms,entry,committed_at,position)
         SELECT b.user_id,e.event_id,b.batch_id,b.session_id,$4,e.sequence,decode(e.digest,'hex'),e.listened_ms,e.entry,$5,e.position
         FROM saved b CROSS JOIN jsonb_to_recordset($6) AS e(event_id uuid,sequence bigint,digest text,listened_ms int,entry jsonb,position jsonb)",
    ).bind(principal.user_id).bind(batch.batch_id).bind(session.session_id).bind(session.item_id)
        .bind(committed).bind(SqlJson(entries)).bind(digest).bind(SqlJson(&value))
        .execute(&mut *conn).await.map_err(pg::Error::from)?;
    if let Some(id) = conflict {
        let candidate = json!({
            "conflict_id": id, "batch_id": batch.batch_id, "branch_id": batch.branch_id,
            "item_id": session.item_id, "state": "pending", "reasons": reasons,
            "server_at_commit": server, "branch_position": previous, "resolution": null,
        });
        sqlx::query("INSERT INTO playback_conflicts(conflict_id,user_id,batch_id,candidate,committed_at) VALUES($1,$2,$3,$4,$5)")
            .bind(id)
            .bind(principal.user_id)
            .bind(batch.batch_id)
            .bind(SqlJson(candidate))
            .bind(committed)
            .execute(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
    }
    sqlx::query(
        "UPDATE playback_branch_progress SET next_sequence=$2,last_position=$3,base_revision=$4,conflict_id=$5 WHERE session_id=$1",
    ).bind(session.session_id).bind(last + 1).bind(SqlJson(previous))
        .bind(if conflict.is_some() { cursor.base_revision } else { revision }).bind(conflict)
        .execute(conn).await.map_err(pg::Error::from)?;
    Ok(value)
}
