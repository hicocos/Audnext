use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use crate::pg::{
    self,
    playback::{Position, Timeline},
};

use super::{
    input::{Book, Bundle, Mapping, Records, Seconds, User},
    reading::{Media, SourceLayout},
};

const ROW_LIMIT: usize = 512;

pub(super) async fn lock_accounts(conn: &mut PgConnection, map: &Mapping) -> Result<(), pg::Error> {
    if !map.users.is_empty() {
        // Match lock_user's mode and global UUID order. Missing and disabled
        // users are reported separately and never created or granted access.
        let ids = map.users.values().copied().collect::<Vec<_>>();
        sqlx::query(
            "SELECT user_id FROM users WHERE user_id=ANY($1) ORDER BY user_id FOR NO KEY UPDATE",
        )
        .bind(ids)
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub(super) struct Target<'a> {
    pub library: Uuid,
    pub item: Option<Uuid>,
    pub new_item: bool,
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

fn records<'a>(user: &User, book: &Book, media: &Media, source: Records<'a>) -> Vec<Row<'a>> {
    let mut rows = Vec::with_capacity(source.len());
    for row in source.progress {
        let issue = if source.progress.len() > 1 {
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
    let offsets: Vec<_> = source
        .bookmarks
        .iter()
        .map(|bookmark| {
            let ms = bookmark.time.millis();
            *by_ms.entry(ms).or_insert(0_u32) += 1;
            ms
        })
        .collect();
    for (bookmark, offset) in source.bookmarks.iter().zip(offsets) {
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
    for session in source.history {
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
    let accounts = eligibility(conn, bundle.source_instance, map, target.library).await?;
    let receipts = if target.new_item {
        Some(BTreeMap::new())
    } else {
        book_receipts(conn, bundle, book.id, &accounts).await?
    };
    let mut batch = Batch {
        source_instance: bundle.source_instance,
        source_item: book.id,
        item: target.item,
        receipts,
        inserts: Vec::new(),
    };
    let mut remaining = ROW_LIMIT;
    for user in &bundle.users {
        let rows = user.for_item(book.id);
        let Some(&uid) = map.users.get(&user.id) else {
            if rows.len() != 0 || user.kind != "user" {
                results.push(json!({"source_user":user.id,"records":rows.len(),"outcome":"skipped","reason":"NO_EXPLICIT_USER_BINDING"}));
            }
            continue;
        };
        let account = &accounts[&user.id];
        if let Some(reason) = account.issue(user) {
            results.push(json!({"source_user":user.id,"target_user":uid,"outcome":"conflict","reason":reason}));
            continue;
        }
        if rows.len() > remaining {
            results.push(json!({"source_user":user.id, "outcome":"failed", "reason":"SOURCE_LISTENING_ROW_LIMIT"}));
            continue;
        }
        remaining -= rows.len();
        if write && !account.bound {
            sqlx::query("INSERT INTO abs_import_users VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(bundle.source_instance)
                .bind(user.id)
                .bind(uid)
                .execute(&mut *conn)
                .await?;
        }
        for row in records(user, book, media, rows) {
            let result = record(
                conn,
                bundle.source_instance,
                user.id,
                uid,
                book,
                media,
                &target,
                &row,
                &mut batch,
                write,
            )
            .await?;
            results.push(result);
        }
    }
    batch.flush(conn).await?;
    Ok(results)
}

#[derive(sqlx::FromRow)]
struct Eligibility {
    source_user: Uuid,
    bound: bool,
    blocked: bool,
    collision: bool,
    allowed: bool,
}

impl Eligibility {
    fn issue(&self, user: &User) -> Option<&'static str> {
        if user.kind != "user" || !user.is_active {
            Some("SOURCE_ACCOUNT_INELIGIBLE")
        } else if self.blocked {
            Some("SOURCE_USER_BOUND_OR_ERASED")
        } else if self.collision {
            Some("TARGET_USER_ALREADY_BOUND")
        } else if !self.allowed {
            Some("TARGET_ACCOUNT_OR_GRANT_INELIGIBLE")
        } else {
            None
        }
    }
}

async fn eligibility(
    conn: &mut PgConnection,
    instance: Uuid,
    map: &Mapping,
    library: Uuid,
) -> Result<BTreeMap<Uuid, Eligibility>, sqlx::Error> {
    if map.users.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (sources, targets): (Vec<_>, Vec<_>) = map.users.iter().map(|(&s, &t)| (s, t)).unzip();
    let rows = sqlx::query_as::<_, Eligibility>(
        "SELECT r.source_user,b.source_user IS NOT NULL AS bound,
                b.source_user IS NOT NULL AND b.target_user IS DISTINCT FROM r.target_user AS blocked,
                other.source_user IS NOT NULL AS collision,
                COALESCE(u.disabled_at IS NULL AND u.erased_at IS NULL AND NOT u.is_operator
                         AND g.can_read AND COALESCE(g.can_play,true),false) AS allowed
         FROM unnest($2::uuid[],$3::uuid[]) r(source_user,target_user)
         LEFT JOIN abs_import_users b ON b.source_instance=$1 AND b.source_user=r.source_user
         LEFT JOIN abs_import_users other ON other.source_instance=$1
           AND other.target_user=r.target_user AND other.source_user<>r.source_user
         LEFT JOIN users u ON u.user_id=r.target_user
         LEFT JOIN library_grants g ON g.user_id=u.user_id AND g.library_id=$4")
        .bind(instance).bind(sources).bind(targets).bind(library).fetch_all(conn).await?;
    Ok(rows.into_iter().map(|row| (row.source_user, row)).collect())
}

#[allow(clippy::too_many_arguments)]
async fn record<'a>(
    conn: &mut PgConnection,
    instance: Uuid,
    source_user: Uuid,
    uid: Uuid,
    book: &Book,
    media: &Media,
    target: &Target<'_>,
    row: &Row<'a>,
    batch: &mut Batch<'a>,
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
    // Valid exact keys occur once per book. Duplicate progress, bookmark
    // collisions and repeated history IDs have already been diagnosed.
    let mut matched = match &mut batch.receipts {
        Some(rows) => rows.remove(&(source_user, row.kind.into(), row.key.clone())),
        None => find_receipt(conn, instance, source_user, book.id, row.kind, &row.key).await?,
    };
    if target.item.is_some()
        && matched.is_none()
        && let Payload::Bookmark(_, time) = row.payload
        && let Some(old_key) = time.legacy_float().map(|value| value.to_string())
        && old_key != row.key
    {
        // A legacy float alias may refer to another row in this same input.
        // Read through to the transaction, including any earlier repairs.
        if write {
            batch.flush(conn).await?;
            batch.receipts = None;
        }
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
    } else if row.offset.is_none_or(|ms| ms > media.source.duration) {
        return Ok(result(evidence, "conflict", "SOURCE_POSITION_OUT_OF_RANGE"));
    }
    evidence["history_from_progress"] = Value::Null;
    let Some(item) = target.item else {
        return Ok(result(evidence, "added", "NEW_TARGET_BOOK"));
    };
    let mut existing = match row.payload {
        Payload::Progress(_) if !target.new_item => {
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
    if !target.new_item
        && let (Payload::Bookmark(..), Some(position)) = (&row.payload, position)
    {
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
    let (completed, note) = match row.payload {
        Payload::Progress(completed) => (Some(completed), None),
        Payload::Bookmark(note, _) => {
            if !existing {
                bookmark = Some(Uuid::new_v4());
            }
            (None, Some(note))
        }
        Payload::History(_) => (None, None),
    };
    batch.inserts.push(Addition {
        source_user,
        user_id: uid,
        kind: row.kind,
        source_key: row.key.clone(),
        source_version: listened.is_none().then_some(layout.media_version_id),
        source_record_id: row.native_id,
        target_bookmark: bookmark,
        source_updated_ms: row.updated,
        source_book_ms: row.offset,
        listened_ms: listened,
        result: if existing { "preserved" } else { "imported" },
        position,
        completed,
        note,
    });
    // Only a freshly inserted book is guaranteed to have no local records.
    // On an existing book the next row may need to see this bookmark receipt.
    if !target.new_item {
        batch.flush(conn).await?;
    }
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

#[derive(Serialize)]
struct Addition<'a> {
    source_user: Uuid,
    user_id: Uuid,
    kind: &'static str,
    source_key: String,
    source_version: Option<Uuid>,
    source_record_id: Option<Uuid>,
    target_bookmark: Option<Uuid>,
    source_updated_ms: Option<i64>,
    source_book_ms: Option<i64>,
    listened_ms: Option<i64>,
    result: &'static str,
    position: Option<Position>,
    completed: Option<bool>,
    note: Option<&'a str>,
}

struct Batch<'a> {
    source_instance: Uuid,
    source_item: Uuid,
    item: Option<Uuid>,
    receipts: Option<Receipts>,
    inserts: Vec<Addition<'a>>,
}

impl Batch<'_> {
    async fn flush(&mut self, conn: &mut PgConnection) -> Result<(), sqlx::Error> {
        if self.inserts.is_empty() {
            return Ok(());
        }
        sqlx::query(include_str!("../../../queries/import_listening.sql"))
            .bind(self.source_instance)
            .bind(self.source_item)
            .bind(self.item)
            .bind(Json(&self.inserts))
            .execute(conn)
            .await?;
        self.inserts.clear();
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct Receipt {
    source_user: Uuid,
    kind: String,
    source_key: String,
    source_version: Option<Uuid>,
    target_bookmark: Option<Uuid>,
    source_updated_ms: Option<i64>,
    source_book_ms: Option<i64>,
    listened_ms: Option<i64>,
    result: String,
    corrected_from_ms: Option<i64>,
}

type Receipts = BTreeMap<(Uuid, String, String), Receipt>;

async fn book_receipts(
    conn: &mut PgConnection,
    bundle: &Bundle,
    item: Uuid,
    accounts: &BTreeMap<Uuid, Eligibility>,
) -> Result<Option<Receipts>, sqlx::Error> {
    let users: Vec<_> = bundle
        .users
        .iter()
        .filter(|user| {
            accounts
                .get(&user.id)
                .is_some_and(|check| check.issue(user).is_none())
        })
        .map(|user| user.id)
        .collect();
    if users.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    // More than one batch can contribute to a book over time. Never use a
    // partial receipt set as proof of absence. Fall back to the full keys.
    let rows = sqlx::query_as::<_, Receipt>(
        "SELECT source_user,kind,source_key,source_version,target_bookmark,source_updated_ms,
                source_book_ms,listened_ms,result,corrected_from_ms
         FROM abs_import_listening
         WHERE source_instance=$1 AND source_user=ANY($2) AND source_item=$3 LIMIT $4",
    )
    .bind(bundle.source_instance)
    .bind(users)
    .bind(item)
    .bind(ROW_LIMIT as i64 + 1)
    .fetch_all(conn)
    .await?;
    if rows.len() > ROW_LIMIT {
        return Ok(None);
    }
    Ok(Some(
        rows.into_iter()
            .map(|row| {
                (
                    (row.source_user, row.kind.clone(), row.source_key.clone()),
                    row,
                )
            })
            .collect(),
    ))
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
        "SELECT source_user,kind,source_key,source_version,target_bookmark,source_updated_ms,source_book_ms,listened_ms,result,corrected_from_ms
         FROM abs_import_listening WHERE (source_instance,source_user,source_item,kind,source_key)=($1,$2,$3,$4,$5)")
        .bind(instance).bind(user).bind(item).bind(kind).bind(key).fetch_optional(conn).await
}

fn projected_position(source: &SourceLayout, timeline: &Timeline, ms: i64) -> Option<Position> {
    (timeline.tracks.len() == source.tracks.len()).then_some(())?;
    timeline.at(source.position(ms, |index| {
        timeline
            .tracks
            .get(index)
            .map(|track| (track.offset_ms, track.duration_ms))
    })?)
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
