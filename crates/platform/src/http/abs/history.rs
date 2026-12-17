//! Reader history is hydrated from the current, authorized catalog. Client
//! supplied titles, identities and filenames never become shared metadata.
use super::{
    account::Paging,
    catalog::{cards, resource_id},
    media::seconds,
};
use crate::{
    http::{Problem, auth::Api},
    pg::{self, catalog, identity::Principal, playback},
};
use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State, rejection::QueryRejection},
    routing::get,
};
use chrono::{DateTime, Datelike, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/me/listening-sessions", get(sessions))
        .route("/api/me/item/listening-sessions/{item}", get(sessions))
        .route("/api/users/{user}/listening-sessions", get(sessions))
        .route("/api/me/listening-stats", get(stats))
        .route("/api/users/{user}/listening-stats", get(stats))
        .route("/api/me/stats/year/{year}", get(year))
}

#[derive(sqlx::FromRow)]
struct Record {
    id: String,
    item_id: Uuid,
    library_id: Uuid,
    duration_ms: i64,
    start_ms: i64,
    book_ms: i64,
    listened_ms: i64,
    started: DateTime<Utc>,
    updated: DateTime<Utc>,
    method: i32,
}

async fn history(
    conn: &mut PgConnection,
    user: Uuid,
    item: Option<Uuid>,
    year: Option<i32>,
) -> Result<Vec<Record>, Problem> {
    let rows=sqlx::query_as(
        "WITH records AS (
           SELECT s.session_id::text AS id,s.item_id,s.version_id,
                  (s.start_position->>'book_ms')::bigint AS start_ms,
                  coalesce((array_agg((e.position->>'book_ms')::bigint ORDER BY e.sequence DESC))[1],0) AS book_ms,
                  sum(e.listened_ms) AS listened_ms,
                  least(min(e.committed_at),s.sync_deadline_at-interval '30 days') AS started,
                  max(e.committed_at) AS updated,
                  CASE WHEN s.playback_mode='direct' THEN 0 WHEN s.playback_mode='transcode' THEN 2 ELSE 1 END AS method
           FROM playback_sessions s JOIN playback_events e ON e.user_id=s.user_id AND e.session_id=s.session_id
           WHERE s.user_id=$1 AND e.entry IS NOT NULL AND NOT e.hidden_from_history
             AND ($2::uuid IS NULL OR s.item_id=$2)
           GROUP BY s.session_id
           UNION ALL
           SELECT local_id,item_id,version_id,start_ms,book_ms,listened_ms,started_at,updated_at,3
           FROM abs_local_sessions WHERE user_id=$1 AND ($2 IS NULL OR item_id=$2)
        )
        SELECT r.*,i.library_id,v.duration_ms FROM records r JOIN catalog_items i USING(item_id)
        JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
        JOIN media_versions v ON v.version_id=r.version_id
        WHERE NOT i.hidden AND ($3::int IS NULL OR extract(year from r.started AT TIME ZONE 'UTC')=$3)
        ORDER BY r.updated DESC,r.id")
        .bind(user).bind(item).bind(year).fetch_all(conn).await.map_err(pg::Error::from)?;
    Ok(rows)
}

type Params = Path<BTreeMap<String, String>>;
fn check_user(path: &BTreeMap<String, String>, user: Uuid) -> Result<(), Problem> {
    if let Some(id) = path.get("user")
        && resource_id(id)? != user
    {
        return Err(Problem::Missing);
    }
    Ok(())
}

impl Record {
    fn value(&self, book: &Value, user: Uuid, username: Option<&str>) -> Value {
        let metadata = &book["media"]["metadata"];
        let mut value = json!({
          "id":self.id,"userId":user,"libraryId":self.library_id,"libraryItemId":self.item_id,
          "bookId":self.item_id,"mediaId":self.item_id,"episodeId":null,"mediaType":"book",
          "mediaMetadata":metadata,"chapters":null,"displayTitle":metadata["title"],
          "displayAuthor":metadata["authorName"],"coverPath":book["media"]["coverPath"],
          "duration":seconds(self.duration_ms),"playMethod":self.method,"mediaPlayer":null,
          "deviceInfo":null,"serverVersion":super::VERSION,
          "date":self.updated.format("%Y-%m-%d").to_string(),"dayOfWeek":self.updated.format("%A").to_string(),
          "timeListening":seconds(self.listened_ms),"startTime":seconds(self.start_ms),
          "currentTime":seconds(self.book_ms),"startedAt":self.started.timestamp_millis(),
          "updatedAt":self.updated.timestamp_millis(),"lastUpdate":self.updated.timestamp_millis()
        });
        if let Some(username) = username {
            value["user"] = json!({"id":user,"username":username});
        }
        value
    }
}

async fn sessions(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(path): Params,
    query: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    check_user(&path, p.user_id)?;
    let item = path.get("item").map(|v| resource_id(v)).transpose()?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    if let Some(id) = item {
        playback::book(&mut tx, p.user_id, id, false).await?;
    }
    let username: Option<String> = if path.contains_key("user") {
        sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
            .bind(p.user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg::Error::from)?
    } else {
        None
    };
    let records = history(&mut tx, p.user_id, item, None).await?;
    let total = records.len();
    let page = query.slice(&records);
    let ids = page.iter().map(|r| r.item_id).collect::<BTreeSet<_>>();
    let books = cards(&mut tx, p.user_id, &Vec::from_iter(ids)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let entries = page
        .iter()
        .filter_map(|r| Some(r.value(books.get(&r.item_id)?, p.user_id, username.as_deref())))
        .collect();
    Ok(Json(query.envelope(total, entries)))
}

async fn stats(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(path): Params,
) -> Result<Json<Value>, Problem> {
    check_user(&path, p.user_id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let records = history(&mut tx, p.user_id, None, None).await?;
    let ids = records.iter().map(|r| r.item_id).collect::<BTreeSet<_>>();
    let books = cards(&mut tx, p.user_id, &Vec::from_iter(ids)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut days = BTreeMap::new();
    let mut weekdays = BTreeMap::new();
    let mut items = BTreeMap::new();
    let mut total = 0;
    for record in &records {
        let ms = record.listened_ms;
        total += ms;
        if ms > 0 {
            *days.entry(record.updated.date_naive()).or_insert(0i64) += ms;
        }
        *weekdays
            .entry(record.updated.format("%A").to_string())
            .or_insert(0i64) += ms;
        let entry = items
            .entry(record.item_id)
            .or_insert((0i64, record.updated.timestamp_millis()));
        entry.0 += ms;
    }
    let recent = records
        .iter()
        .take(10)
        .filter_map(|r| Some(r.value(books.get(&r.item_id)?, p.user_id, None)))
        .collect::<Vec<_>>();
    let by_item=items.into_iter().map(|(id,(ms,stamp))|{
        let metadata=&books[&id]["media"]["metadata"];
        (id,json!({"id":id,"mediaMetadata":metadata,"timeListening":seconds(ms),"lastUpdate":stamp,"updatedAt":stamp}))
    }).collect::<BTreeMap<_,_>>();
    Ok(Json(json!({
        "totalTime":seconds(total),"recentSessions":recent,"items":by_item,
        "today":seconds(days.get(&Utc::now().date_naive()).copied().unwrap_or(0)),
        "days":days.into_iter().map(|(d,t)|(d.to_string(),seconds(t))).collect::<BTreeMap<_,_>>(),
        "dayOfWeek":weekdays.into_iter().map(|(d,t)|(d,seconds(t))).collect::<BTreeMap<_,_>>(),
    })))
}

fn top(map: BTreeMap<String, i64>, key: &str, limit: usize) -> Vec<Value> {
    let mut ranked = Vec::from_iter(map);
    ranked.sort_by_key(|(_, ms)| std::cmp::Reverse(*ms));
    ranked
        .into_iter()
        .take(limit)
        .map(|(name, ms)| json!({(key):name,"time":seconds(ms).round() as i64}))
        .collect()
}

async fn year(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(raw): Path<String>,
) -> Result<Json<Value>, Problem> {
    let year = raw
        .parse::<i32>()
        .ok()
        .filter(|n| (2000..=9999).contains(n))
        .ok_or(Problem::Invalid)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let records = history(&mut tx, p.user_id, None, Some(year)).await?;
    let finished=sqlx::query_as::<_,(Uuid,String,i64,DateTime<Utc>,bool)>(
        "SELECT i.item_id,i.title,coalesce(v.duration_ms,0),c.finished_at,i.cover_id IS NOT NULL
         FROM user_completion c JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=c.user_id AND g.can_read
         LEFT JOIN media_versions v ON v.version_id=i.version_id
         WHERE c.completed AND c.user_id=$1 AND NOT i.hidden AND extract(year from c.finished_at AT TIME ZONE 'UTC')=$2
         ORDER BY v.duration_ms DESC NULLS LAST,i.item_id")
        .bind(p.user_id).bind(year).fetch_all(&mut *tx).await.map_err(pg::Error::from)?;
    let ids = records.iter().map(|r| r.item_id).collect::<BTreeSet<_>>();
    let books = cards(&mut tx, p.user_id, &Vec::from_iter(ids)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let finished_covers = finished
        .iter()
        .filter(|r| r.4)
        .take(5)
        .map(|r| r.0)
        .collect::<Vec<_>>();
    let longest=finished.first().map(|(id,title,ms,time,_)|json!({
        "id":id,"title":title,"duration":seconds(*ms).round() as i64,"finishedAt":time.timestamp_millis()
    }));
    let mut covers = Vec::new();
    let mut authors = BTreeMap::new();
    let mut genres = BTreeMap::new();
    let mut narrators = BTreeMap::new();
    let mut months = BTreeMap::new();
    let mut total = 0;
    for record in &records {
        let ms = record.listened_ms;
        total += ms;
        *months.entry(record.started.month0()).or_insert(0i64) += ms;
        let book = &books[&record.item_id];
        if covers.len() < 25
            && !book["media"]["coverPath"].is_null()
            && !finished_covers.contains(&record.item_id)
            && !covers.contains(&record.item_id)
        {
            covers.push(record.item_id);
        }
        let metadata = &book["media"]["metadata"];
        for author in metadata["authors"].as_array().into_iter().flatten() {
            if let Some(name) = author["name"].as_str() {
                *authors.entry(name.to_owned()).or_insert(0) += ms;
            }
        }
        for narrator in metadata["narrators"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            *narrators.entry(narrator.to_owned()).or_insert(0) += ms;
        }
        for genre in metadata["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !genre.to_lowercase().replace(' ', "").contains("audiobook") {
                *genres.entry(genre.to_owned()).or_insert(0) += ms;
            }
        }
    }
    let total = seconds(total).round() as i64;
    let month = months
        .into_iter()
        .max_by_key(|(_, ms)| *ms)
        .map(|(month, ms)| json!({"month":month,"time":seconds(ms).round() as i64}));
    Ok(Json(json!({
        "totalListeningSessions":records.len(),"totalListeningTime":total,
        "totalBookListeningTime":total,"totalPodcastListeningTime":0,"topAuthors":top(authors,"name",3),
        "topGenres":top(genres,"genre",3),"mostListenedNarrator":top(narrators,"name",1).pop(),
        "mostListenedMonth":month,"numBooksFinished":finished.len(),"numBooksListened":books.len(),
        "longestAudiobookFinished":longest,"booksWithCovers":covers,"finishedBooksWithCovers":finished_covers,
    })))
}
