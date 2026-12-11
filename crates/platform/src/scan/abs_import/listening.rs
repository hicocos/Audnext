use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use crate::pg::{
    self,
    playback::{Position, Timeline},
};

use super::{
    input::{Book, Bundle, Mapping, Seconds, User},
    reading::{Media, SourceLayout},
};

pub(super) async fn lock_accounts(conn: &mut PgConnection, map: &Mapping) -> Result<(), pg::Error> {
    let ids = map.users.values().copied().collect::<BTreeSet<_>>();
    for id in ids {
        // Missing and disabled accounts are diagnosed separately; never create
        // or grant privileges as a side effect of interpreting an ABS row.
        match pg::accounts::lock_user(conn, id).await {
            Ok(()) | Err(pg::Error::Missing) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(super) struct Target<'a> {
    pub library: Uuid,
    pub item: Option<Uuid>,
    pub first: Option<&'a Timeline>,
    pub current: Option<&'a Timeline>,
    pub source_version_proven: bool,
    pub prior_rounding_version: Option<Uuid>,
}

struct Row<'a> {
    kind: &'static str,
    key: String,
    native_id: Option<Uuid>,
    updated: Option<i64>,
    offset: Option<i64>,
    payload: Payload<'a>,
    invalid: Option<&'static str>,
}

enum Payload<'a> {
    Progress(bool),
    Bookmark(&'a str, &'a Seconds),
    History(Option<i64>),
}

fn records<'a>(user: &'a User, book: &Book, media: &Media) -> Vec<Row<'a>> {
    let progress = user
        .media_progress
        .iter()
        .filter(|row| {
            row.library_item_id == Some(book.id)
                || (row.library_item_id.is_none() && row.media_item_id == book.media.id)
        })
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    for row in &progress {
        let issue = if progress.len() > 1 {
            Some("DUPLICATE_SOURCE_PROGRESS")
        } else if row.user_id != user.id
            || row.media_item_id != book.media.id
            || row.media_item_type != "book"
            || row.episode_id.is_some()
        {
            Some("SOURCE_PROGRESS_IDENTITY_MISMATCH")
        } else if row.duration.millis() != Some(media.source.duration) {
            Some("SOURCE_PROGRESS_VERSION_UNKNOWN")
        } else {
            None
        };
        rows.push(Row {
            kind: "progress",
            key: "snapshot".into(),
            native_id: row.id,
            updated: row.last_update,
            offset: row.current_time.millis(),
            payload: Payload::Progress(row.is_finished),
            invalid: issue,
        });
    }
    let mut by_ms = BTreeMap::new();
    for bookmark in user
        .bookmarks
        .iter()
        .filter(|row| row.library_item_id == book.id)
    {
        *by_ms.entry(bookmark.time.millis()).or_insert(0_u32) += 1;
    }
    for bookmark in user
        .bookmarks
        .iter()
        .filter(|row| row.library_item_id == book.id)
    {
        let offset = bookmark.time.millis();
        let invalid = if offset.is_none() {
            Some("SOURCE_BOOKMARK_TIME_INVALID")
        } else if by_ms[&offset] > 1 {
            Some("SOURCE_BOOKMARK_MILLISECOND_COLLISION")
        } else if bookmark.title.chars().count() > 2048 || bookmark.title.contains('\0') {
            Some("SOURCE_BOOKMARK_NOTE_LIMIT")
        } else {
            None
        };
        rows.push(Row {
            kind: "bookmark",
            key: bookmark.time.bookmark_key().unwrap_or_default(),
            native_id: None,
            updated: bookmark.created_at,
            offset,
            payload: Payload::Bookmark(&bookmark.title, &bookmark.time),
            invalid,
        });
    }
    let mut seen = BTreeSet::new();
    for session in user
        .listening_sessions
        .iter()
        .filter(|row| row.library_item_id == book.id)
    {
        let issue = if session.user_id != user.id
            || session.media_type != "book"
            || session.book_id != Some(book.media.id)
            || session.library_id != book.library_id
        {
            Some("SOURCE_HISTORY_IDENTITY_MISMATCH")
        } else if !seen.insert(session.id) {
            Some("DUPLICATE_SOURCE_HISTORY")
        } else {
            None
        };
        rows.push(Row {
            kind: "history",
            key: session.id.to_string(),
            native_id: Some(session.id),
            updated: session.updated_at,
            offset: None,
            payload: Payload::History(session.time_listening.as_ref().and_then(Seconds::millis)),
            invalid: issue,
        });
    }
    rows
}

pub(super) async fn inspect(
    conn: &mut PgConnection,
    bundle: &Bundle,
    map: &Mapping,
    book: &Book,
    media: &Media,
    target: Target<'_>,
    write: bool,
) -> Result<Vec<Value>, sqlx::Error> {
    let mut results = Vec::new();
    let mut remaining = 512;
    for user in &bundle.users {
        let rows = records(user, book, media);
        let Some(&uid) = map.users.get(&user.id) else {
            if !rows.is_empty() || user.kind != "user" {
                results.push(json!({"source_user":user.id,"records":rows.len(),"outcome":"skipped","reason":"NO_EXPLICIT_USER_BINDING"}));
            }
            continue;
        };
        let invalid =
            account_issue(conn, bundle.source_instance, user, uid, target.library).await?;
        if let Some(reason) = invalid {
            results.push(json!({"source_user":user.id,"target_user":uid,"outcome":"conflict","reason":reason}));
            continue;
        }
        if rows.len() > remaining {
            results.push(json!({"source_user":user.id, "outcome":"failed", "reason":"SOURCE_LISTENING_ROW_LIMIT"}));
            continue;
        }
        remaining -= rows.len();
        if write {
            sqlx::query("INSERT INTO abs_import_users VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(bundle.source_instance)
                .bind(user.id)
                .bind(uid)
                .execute(&mut *conn)
                .await?;
        }
        for row in rows {
            let result = record(
                conn,
                bundle.source_instance,
                user.id,
                uid,
                book,
                media,
                &target,
                &row,
                write,
            )
            .await?;
            results.push(result);
        }
    }
    Ok(results)
}

async fn account_issue(
    conn: &mut PgConnection,
    instance: Uuid,
    user: &User,
    uid: Uuid,
    library: Uuid,
) -> Result<Option<&'static str>, sqlx::Error> {
    if user.kind != "user" || !user.is_active {
        return Ok(Some("SOURCE_ACCOUNT_INELIGIBLE"));
    }
    let binding: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT target_user FROM abs_import_users WHERE source_instance=$1 AND source_user=$2",
    )
    .bind(instance)
    .bind(user.id)
    .fetch_optional(&mut *conn)
    .await?;
    if binding.is_some_and(|existing| existing != Some(uid)) {
        return Ok(Some("SOURCE_USER_BOUND_OR_ERASED"));
    }
    let collision: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM abs_import_users
        WHERE source_instance=$1 AND target_user=$2 AND source_user<>$3)",
    )
    .bind(instance)
    .bind(uid)
    .bind(user.id)
    .fetch_one(&mut *conn)
    .await?;
    if collision {
        return Ok(Some("TARGET_USER_ALREADY_BOUND"));
    }
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM users u JOIN library_grants g USING(user_id)
             WHERE u.user_id=$1 AND u.disabled_at IS NULL AND u.erased_at IS NULL
               AND NOT u.is_operator AND g.library_id=$2 AND g.can_read AND COALESCE(g.can_play,true))")
        .bind(uid).bind(library).fetch_one(&mut *conn).await?;
    Ok((!allowed).then_some("TARGET_ACCOUNT_OR_GRANT_INELIGIBLE"))
}

#[allow(clippy::too_many_arguments)]
async fn record(
    conn: &mut PgConnection,
    instance: Uuid,
    source_user: Uuid,
    uid: Uuid,
    book: &Book,
    media: &Media,
    target: &Target<'_>,
    row: &Row<'_>,
    write: bool,
) -> Result<Value, sqlx::Error> {
    let mut evidence = json!({"source_user":source_user,"target_user":uid,"kind":row.kind,
        "source_key":row.key,"source_id":row.native_id,"source_book_ms":row.offset,"source_updated_ms":row.updated});
    let result = |mut value: Value, outcome: &str, reason: &str| {
        value["outcome"] = json!(outcome);
        value["reason"] = json!(reason);
        value
    };
    if let Some(reason) = row.invalid {
        return Ok(result(evidence, "conflict", reason));
    }
    let mut matched =
        find_receipt(conn, instance, source_user, book.id, row.kind, &row.key).await?;
    if matched.is_none()
        && let Payload::Bookmark(_, time) = row.payload
        && let Some(old_key) = time.legacy_float().map(|value| value.to_string())
        && old_key != row.key
    {
        matched = find_receipt(conn, instance, source_user, book.id, row.kind, &old_key)
            .await?
            .filter(|receipt| row.updated.is_some() && receipt.source_updated_ms == row.updated);
    }
    if let Some(receipt) = matched {
        let Receipt {
            source_version: version,
            target_bookmark: bookmark,
            source_book_ms: old_ms,
            listened_ms: listened,
            result: disposition,
            corrected_from_ms,
            ..
        } = &receipt;
        evidence["imported_version"] = json!(version);
        evidence["target_bookmark"] = json!(bookmark);
        evidence["listened_ms"] = json!(listened);
        evidence["corrected_from_ms"] = json!(corrected_from_ms);
        evidence["original_disposition"] = json!(disposition);
        if let Payload::Bookmark(note, seconds) = row.payload
            && old_ms.is_some()
            && *old_ms != row.offset
        {
            let (outcome, reason) = repair_bookmark(
                conn,
                instance,
                source_user,
                uid,
                book,
                media,
                target,
                row,
                &receipt,
                note,
                seconds,
                write,
            )
            .await?;
            evidence["prior_source_book_ms"] = json!(old_ms);
            return Ok(result(evidence, outcome, reason));
        }
        if matches!(row.payload, Payload::History(value) if value != *listened) {
            return Ok(result(evidence, "conflict", "SOURCE_HISTORY_CHANGED"));
        }
        if !matches!(row.payload, Payload::History(_)) && !target.source_version_proven {
            let candidate = match (target.first, target.current, target.item) {
                (Some(first), Some(current), Some(item)) => {
                    let stored: Option<Json<Position>> = if row.kind == "bookmark" {
                        sqlx::query_scalar("SELECT position FROM user_bookmarks WHERE bookmark_id=$1 AND user_id=$2 AND item_id=$3")
                            .bind(*bookmark).bind(uid).bind(item).fetch_optional(&mut *conn).await?
                    } else {
                        sqlx::query_scalar(
                            "SELECT position FROM user_progress WHERE user_id=$1 AND item_id=$2",
                        )
                        .bind(uid)
                        .bind(item)
                        .fetch_optional(&mut *conn)
                        .await?
                        .flatten()
                    };
                    stored.and_then(|position| current.map(first, position.0))
                }
                _ => None,
            };
            evidence["mapped_position"] = json!(candidate);
            return Ok(result(
                evidence,
                "preserved",
                if candidate.is_some() {
                    "LOCAL_ANCHOR_CAN_MAP"
                } else {
                    "LOCAL_ANCHOR_REQUIRES_REVIEW"
                },
            ));
        }
        return Ok(result(
            evidence,
            "reused",
            if *old_ms == row.offset {
                "DURABLE_RECEIPT"
            } else {
                "LOCAL_PROGRESS_PRESERVED"
            },
        ));
    }
    let listened = match row.payload {
        Payload::History(None) => {
            return Ok(result(evidence, "skipped", "SOURCE_LISTENED_TIME_MISSING"));
        }
        Payload::History(value) => value,
        _ => None,
    };
    if listened.is_some() {
        evidence["listened_ms"] = json!(listened);
    } else if !target.source_version_proven {
        return Ok(result(
            evidence,
            "conflict",
            "SOURCE_RECORD_MEDIA_VERSION_UNPROVEN",
        ));
    } else if !row.offset.is_some_and(|ms| ms <= media.source.duration) {
        return Ok(result(evidence, "conflict", "SOURCE_POSITION_OUT_OF_RANGE"));
    }
    evidence["history_from_progress"] = Value::Null;
    let Some(item) = target.item else {
        return Ok(result(evidence, "added", "NEW_TARGET_BOOK"));
    };
    let mut existing = match row.payload {
        Payload::Progress(_) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM user_progress WHERE user_id=$1 AND item_id=$2)
                 OR EXISTS(SELECT FROM user_completion WHERE user_id=$1 AND item_id=$2)",
            )
            .bind(uid)
            .bind(item)
            .fetch_one(&mut *conn)
            .await?
        }
        _ => false,
    };
    let position = row
        .offset
        .and_then(|ms| projected_position(&media.source, target.current?, ms));
    let mut bookmark = None;
    if let (Payload::Bookmark(..), Some(position)) = (&row.payload, position) {
        bookmark = sqlx::query_scalar(
            "SELECT b.bookmark_id FROM user_bookmarks b WHERE user_id=$1 AND item_id=$2 AND position=$3
             AND NOT EXISTS (SELECT FROM abs_import_listening r WHERE r.target_bookmark=b.bookmark_id)
             ORDER BY b.bookmark_id LIMIT 1",
        )
        .bind(uid)
        .bind(item)
        .bind(Json(position))
        .fetch_optional(&mut *conn)
        .await?;
        existing = bookmark.is_some();
    }
    if !write {
        return Ok(result(
            evidence,
            if existing { "preserved" } else { "added" },
            if existing {
                "LOCAL_STATE_WINS"
            } else {
                "NEW_SOURCE_RECORD"
            },
        ));
    }
    let Some(layout) = target.current else {
        return Err(sqlx::Error::Protocol("missing import timeline".into()));
    };
    if listened.is_none() && position.is_none() {
        return Ok(result(evidence, "conflict", "TARGET_POSITION_UNRESOLVED"));
    }
    if !existing {
        match row.payload {
            Payload::Progress(completed) => {
                sqlx::query("INSERT INTO user_progress(user_id,item_id,revision,position) VALUES($1,$2,1,$3)")
                    .bind(uid).bind(item).bind(position.map(Json)).execute(&mut *conn).await?;
                sqlx::query("INSERT INTO user_completion(user_id,item_id,revision,completed) VALUES($1,$2,1,$3)")
                    .bind(uid).bind(item).bind(completed).execute(&mut *conn).await?;
            }
            Payload::Bookmark(note, _) => {
                let id = Uuid::new_v4();
                sqlx::query("INSERT INTO user_bookmarks(bookmark_id,user_id,item_id,position,note) VALUES($1,$2,$3,$4,$5)")
                    .bind(id).bind(uid).bind(item).bind(position.map(Json)).bind(note).execute(&mut *conn).await?;
                bookmark = Some(id);
            }
            Payload::History(_) => {}
        }
    }
    sqlx::query("INSERT INTO abs_import_listening
        (source_instance,source_user,source_item,kind,source_key,source_version,source_record_id,target_bookmark,source_updated_ms,source_book_ms,listened_ms,result)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)")
        .bind(instance).bind(source_user).bind(book.id).bind(row.kind).bind(&row.key)
        .bind(listened.is_none().then_some(layout.media_version_id)).bind(row.native_id).bind(bookmark).bind(row.updated).bind(row.offset).bind(listened)
        .bind(if existing { "preserved" } else { "imported" })
        .execute(&mut *conn).await?;
    evidence["position"] = json!(position);
    evidence["target_bookmark"] = json!(bookmark);
    if let Payload::Progress(completed) = row.payload {
        evidence["completion"] = json!(completed);
    }
    Ok(result(
        evidence,
        if existing { "preserved" } else { "added" },
        if existing {
            "LOCAL_STATE_WINS"
        } else {
            "SOURCE_RECORD_IMPORTED"
        },
    ))
}

#[derive(sqlx::FromRow)]
struct Receipt {
    source_key: String,
    source_version: Option<Uuid>,
    target_bookmark: Option<Uuid>,
    source_updated_ms: Option<i64>,
    source_book_ms: Option<i64>,
    listened_ms: Option<i64>,
    result: String,
    corrected_from_ms: Option<i64>,
}

async fn find_receipt(
    conn: &mut PgConnection,
    instance: Uuid,
    user: Uuid,
    item: Uuid,
    kind: &str,
    key: &str,
) -> Result<Option<Receipt>, sqlx::Error> {
    sqlx::query_as(
        "SELECT source_key,source_version,target_bookmark,source_updated_ms,source_book_ms,listened_ms,result,corrected_from_ms
         FROM abs_import_listening WHERE (source_instance,source_user,source_item,kind,source_key)=($1,$2,$3,$4,$5)")
        .bind(instance).bind(user).bind(item).bind(kind).bind(key).fetch_optional(conn).await
}

fn projected_position(source: &SourceLayout, timeline: &Timeline, ms: i64) -> Option<Position> {
    let tracks: Vec<_> = timeline
        .tracks
        .iter()
        .map(|track| (track.offset_ms, track.duration_ms))
        .collect();
    (tracks.len() == source.tracks.len()).then_some(())?;
    timeline.at(source.position(&tracks, ms)?)
}

#[allow(clippy::too_many_arguments)]
async fn repair_bookmark(
    conn: &mut PgConnection,
    instance: Uuid,
    source_user: Uuid,
    uid: Uuid,
    book: &Book,
    media: &Media,
    target: &Target<'_>,
    row: &Row<'_>,
    receipt: &Receipt,
    note: &str,
    seconds: &Seconds,
    write: bool,
) -> Result<(&'static str, &'static str), sqlx::Error> {
    let retained = ("preserved", "LEGACY_BOOKMARK_LOCAL_STATE_PRESERVED");
    if receipt.result != "imported" || receipt.corrected_from_ms.is_some() {
        return Ok(retained);
    }
    let review = ("conflict", "LEGACY_BOOKMARK_POSITION_REVIEW_REQUIRED");
    let (Some(bookmark), Some(item), Some(timeline), Some(old_ms), Some(new_ms)) = (
        receipt.target_bookmark,
        target.item,
        target.current,
        receipt.source_book_ms,
        row.offset,
    ) else {
        return Ok(review);
    };
    // Both published layouts are still playable. A receipt anchored to the
    // other verified layout keeps that anchor and its original millisecond.
    if target.source_version_proven
        && receipt.source_version.is_some()
        && target.prior_rounding_version == receipt.source_version
        && seconds.legacy_millis() == Some(old_ms)
    {
        return Ok(("preserved", "LEGACY_BOOKMARK_ORIGINAL_VERSION_PRESERVED"));
    }
    if !target.source_version_proven
        || receipt.source_version != Some(timeline.media_version_id)
        || seconds.legacy_millis() != Some(old_ms)
    {
        return Ok(review);
    }
    let (Some(old), Some(new)) = (
        media
            .legacy
            .as_ref()
            .and_then(|layout| projected_position(layout, timeline, old_ms)),
        projected_position(&media.source, timeline, new_ms),
    ) else {
        return Ok(review);
    };
    let pristine: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM user_bookmarks
        WHERE bookmark_id=$1 AND user_id=$2 AND item_id=$3 AND revision=1 AND position=$4 AND note=$5)")
        .bind(bookmark).bind(uid).bind(item).bind(Json(old)).bind(note).fetch_one(&mut *conn).await?;
    if !pristine {
        return Ok(retained);
    }
    let shared: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM abs_import_listening WHERE target_bookmark=$1 OFFSET 1)",
    )
    .bind(bookmark)
    .fetch_one(&mut *conn)
    .await?;
    if shared {
        return Ok(("conflict", "LEGACY_BOOKMARK_SHARED_RECEIPT"));
    }
    let occupied: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM user_bookmarks
        WHERE user_id=$1 AND item_id=$2 AND bookmark_id<>$3 AND position=$4)",
    )
    .bind(uid)
    .bind(item)
    .bind(bookmark)
    .bind(Json(new))
    .fetch_one(&mut *conn)
    .await?;
    if occupied {
        return Ok(("conflict", "LEGACY_BOOKMARK_DESTINATION_OCCUPIED"));
    }
    if !write {
        return Ok(("updated", "LEGACY_BOOKMARK_ROUNDING_REPAIR_PLANNED"));
    }
    let changed = sqlx::query("UPDATE user_bookmarks SET position=$5,revision=revision+1,updated_at=now()
        WHERE bookmark_id=$1 AND user_id=$2 AND item_id=$3 AND revision=1 AND position=$4 AND note=$6")
        .bind(bookmark).bind(uid).bind(item).bind(Json(old)).bind(Json(new)).bind(note)
        .execute(&mut *conn).await?.rows_affected();
    if changed != 1 {
        return Ok(retained);
    }
    sqlx::query(
        "UPDATE abs_import_listening SET corrected_from_ms=source_book_ms,source_book_ms=$5
        WHERE (source_instance,source_user,source_item,kind,source_key)=($1,$2,$3,'bookmark',$4)",
    )
    .bind(instance)
    .bind(source_user)
    .bind(book.id)
    .bind(&receipt.source_key)
    .bind(new_ms)
    .execute(conn)
    .await?;
    Ok(("updated", "LEGACY_BOOKMARK_ROUNDING_REPAIRED"))
}
