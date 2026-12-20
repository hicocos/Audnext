pub(crate) mod names;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{Error, identity::Principal};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub media_version_id: Uuid,
    pub track_id: Uuid,
    pub track_ms: i64,
    pub book_ms: i64,
}

#[derive(sqlx::FromRow)]
struct Span {
    track_id: Uuid,
    offset_ms: i64,
    duration_ms: i64,
    book_duration_ms: i64,
}

impl Span {
    /// Tracks are half-open, except that the end of the last track is a
    /// valid position. Check bounds before subtracting client-provided times.
    fn at(&self, version: Uuid, ms: i64) -> Option<Position> {
        if !(self.offset_ms..=self.book_duration_ms).contains(&ms) {
            return None;
        }
        let track_ms = ms - self.offset_ms;
        if track_ms > self.duration_ms
            || (track_ms == self.duration_ms && ms != self.book_duration_ms)
        {
            return None;
        }
        Some(Position {
            media_version_id: version,
            track_id: self.track_id,
            track_ms,
            book_ms: ms,
        })
    }
}

/// A bookmark or a sync batch needs at most one span per referenced track.
/// Do not load chapters, file hashes or a whole edition on every sync tick.
pub(crate) struct PositionIndex {
    version: Uuid,
    spans: std::collections::HashMap<Uuid, Span>,
}

impl PositionIndex {
    pub(crate) async fn load(
        conn: &mut PgConnection,
        item: Uuid,
        version: Uuid,
        tracks: &[Uuid],
    ) -> Result<Self, Error> {
        let spans = sqlx::query_as::<_, Span>(
            "SELECT t.track_id,t.offset_ms,t.duration_ms,v.duration_ms AS book_duration_ms
             FROM media_versions v JOIN media_tracks t USING(version_id)
             WHERE v.item_id=$1 AND v.version_id=$2 AND t.track_id=ANY($3)",
        )
        .bind(item)
        .bind(version)
        .bind(tracks)
        .fetch_all(conn)
        .await?;
        Ok(Self {
            version,
            spans: spans
                .into_iter()
                .map(|span| (span.track_id, span))
                .collect(),
        })
    }

    pub(crate) fn includes(&self, position: Position) -> bool {
        self.spans
            .get(&position.track_id)
            .and_then(|span| span.at(self.version, position.book_ms))
            == Some(position)
    }
}

pub(crate) async fn duration(
    conn: &mut PgConnection,
    item: Uuid,
    version: Uuid,
) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT duration_ms FROM media_versions WHERE item_id=$1 AND version_id=$2")
        .bind(item)
        .bind(version)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Missing)
}

pub(crate) async fn position_at(
    conn: &mut PgConnection,
    item: Uuid,
    version: Uuid,
    ms: i64,
) -> Result<Option<Position>, Error> {
    let span = sqlx::query_as::<_, Span>(
        "SELECT t.track_id,t.offset_ms,t.duration_ms,v.duration_ms AS book_duration_ms
         FROM media_versions v JOIN media_tracks t USING(version_id)
         WHERE v.item_id=$1 AND v.version_id=$2 AND t.offset_ms<=$3
         ORDER BY t.offset_ms DESC LIMIT 1",
    )
    .bind(item)
    .bind(version)
    .bind(ms)
    .fetch_optional(conn)
    .await?;
    Ok(span.and_then(|span| span.at(version, ms)))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Format {
    pub container: String,
    pub codec: String,
}

#[derive(sqlx::FromRow, Serialize)]
pub struct Track {
    pub track_id: Uuid,
    pub ordinal: i32,
    pub offset_ms: i64,
    pub duration_ms: i64,
    pub label: Option<String>,
    #[serde(skip)]
    pub stream_index: i32,
    #[serde(skip)]
    pub sha256: Vec<u8>,
    #[serde(skip)]
    pub size_bytes: i64,
    #[serde(skip)]
    pub container: Option<String>,
    #[serde(skip)]
    pub codec: Option<String>,
    #[serde(skip)]
    pub content_type: Option<String>,
    #[serde(skip)]
    #[sqlx(default)]
    pub snapshot_cache_key: Option<Uuid>,
    #[serde(skip)]
    #[sqlx(default)]
    pub source_key: Option<Uuid>,
    #[serde(skip)]
    #[sqlx(default)]
    pub snapshot_unavailable: bool,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub(crate) struct Chapter {
    pub chapter_id: Uuid,
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Serialize)]
pub struct Timeline {
    pub media_version_id: Uuid,
    pub duration_ms: i64,
    pub tracks: Vec<Track>,
    pub(crate) chapters: Vec<Chapter>,
}

impl Timeline {
    pub(crate) fn has_unavailable_snapshot(&self) -> bool {
        self.tracks.iter().any(|track| track.snapshot_unavailable)
    }

    pub fn at(&self, ms: i64) -> Option<Position> {
        let end = self.tracks.partition_point(|track| track.offset_ms <= ms);
        let track = self.tracks.get(end.checked_sub(1)?)?;
        Span {
            track_id: track.track_id,
            offset_ms: track.offset_ms,
            duration_ms: track.duration_ms,
            book_duration_ms: self.duration_ms,
        }
        .at(self.media_version_id, ms)
    }

    pub fn includes(&self, position: Position) -> bool {
        self.at(position.book_ms) == Some(position)
    }

    pub fn complete(&self) -> bool {
        let mut next = 0;
        for (index, track) in self.tracks.iter().enumerate() {
            if track.ordinal as usize != index + 1 || track.offset_ms != next {
                return false;
            }
            next += track.duration_ms;
        }
        next == self.duration_ms && next > 0
    }

    pub(crate) fn track_chapters(
        &self,
        offset: i64,
        duration: i64,
    ) -> Vec<crate::scan::media::Chapter> {
        self.chapters
            .iter()
            .filter(|chapter| chapter.start_ms < offset + duration && chapter.end_ms > offset)
            .map(|chapter| crate::scan::media::Chapter {
                title: chapter.title.clone(),
                start_ms: (chapter.start_ms - offset).max(0),
                end_ms: (chapter.end_ms - offset).min(duration),
            })
            .collect()
    }

    pub fn map(&self, source: &Self, position: Position) -> Option<Position> {
        if !source.includes(position) {
            return None;
        }
        if self.media_version_id == source.media_version_id {
            return Some(position);
        }
        let old = source
            .tracks
            .iter()
            .find(|track| track.track_id == position.track_id)?;
        let matches = |track: &&Track| {
            track.sha256 == old.sha256
                && track.stream_index == old.stream_index
                && track.size_bytes == old.size_bytes
                && track.duration_ms == old.duration_ms
        };
        // Repeated identical spans cannot resolve an occurrence across versions.
        if source.tracks.iter().filter(matches).count() != 1 {
            return None;
        }
        let mut candidates = self.tracks.iter().filter(matches);
        let target = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let book_ms = target.offset_ms + position.track_ms;
        if position.book_ms == source.duration_ms && book_ms != self.duration_ms {
            return None;
        }
        self.at(book_ms)
    }
}

pub async fn book(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    lock: bool,
) -> Result<Option<Uuid>, Error> {
    book_access(conn, user, item, lock, false).await
}

pub async fn playable_book(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    lock: bool,
) -> Result<Option<Uuid>, Error> {
    book_access(conn, user, item, lock, true).await
}

async fn book_access(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    lock: bool,
    play: bool,
) -> Result<Option<Uuid>, Error> {
    let query = "SELECT i.version_id,COALESCE(g.can_play,true) FROM catalog_items i JOIN library_grants g
         ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read WHERE i.item_id=$2 AND NOT i.hidden";
    let locked;
    let query = if lock {
        locked = format!("{query} FOR SHARE OF i");
        &locked
    } else {
        query
    };
    let (version, allowed): (Option<Uuid>, bool) = sqlx::query_as(query)
        .bind(user)
        .bind(item)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Missing)?;
    if play && !allowed {
        return Err(Error::Forbidden);
    }
    Ok(version)
}

pub async fn position_layout(
    conn: &mut PgConnection,
    item: Uuid,
    version: Uuid,
) -> Result<Timeline, Error> {
    layout(conn, item, version, false).await
}

async fn layout(
    conn: &mut PgConnection,
    item: Uuid,
    version: Uuid,
    include_snapshot: bool,
) -> Result<Timeline, Error> {
    let duration_ms = duration(conn, item, version).await?;
    let tracks = sqlx::query_as(if include_snapshot {
        "SELECT t.*,f.container,f.codec,f.content_type
         FROM media_track_access t
         LEFT JOIN media_formats f USING(sha256,size_bytes,stream_index)
         WHERE version_id=$1 ORDER BY ordinal"
    } else {
        "SELECT t.*,f.container,f.codec,f.content_type FROM media_tracks t
         LEFT JOIN media_formats f USING(sha256,size_bytes,stream_index)
         WHERE version_id=$1 ORDER BY ordinal"
    })
    .bind(version)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Timeline {
        media_version_id: version,
        duration_ms,
        tracks,
        chapters: Vec::new(),
    })
}

pub async fn timeline(
    conn: &mut PgConnection,
    item: Uuid,
    version: Uuid,
) -> Result<Timeline, Error> {
    let mut layout = layout(conn, item, version, true).await?;
    layout.chapters = sqlx::query_as(
        "SELECT chapter_id,title,start_ms,end_ms FROM media_chapters WHERE version_id=$1 ORDER BY start_ms,chapter_id",
    ).bind(version).fetch_all(conn).await?;
    Ok(layout)
}

pub(crate) async fn has_unavailable_snapshot(
    conn: &mut PgConnection,
    version: Uuid,
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM media_track_access t WHERE t.version_id=$1 AND t.snapshot_unavailable)",
    )
    .bind(version)
    .fetch_one(conn)
    .await?)
}

#[derive(Serialize)]
pub struct Progress {
    pub item_id: Uuid,
    pub revision: i64,
    pub position: Option<Position>,
}

pub async fn progress(conn: &mut PgConnection, user: Uuid, item: Uuid) -> Result<Progress, Error> {
    let row: Option<(i64, Option<Json<Position>>)> = sqlx::query_as(
        "SELECT revision,position FROM user_progress WHERE user_id=$1 AND item_id=$2",
    )
    .bind(user)
    .bind(item)
    .fetch_optional(conn)
    .await?;
    let (revision, position) = row.unwrap_or_default();
    Ok(Progress {
        item_id: item,
        revision,
        position: position.map(|pos| pos.0),
    })
}

#[derive(sqlx::FromRow)]
pub struct Session {
    pub session_id: Uuid,
    pub branch_id: Uuid,
    pub branch_mode: BranchMode,
    pub user_id: Uuid,
    pub device_id: Uuid,
    pub item_id: Uuid,
    pub version_id: Uuid,
    pub initial_base_revision: i64,
    pub start_position: Json<Position>,
    pub active_until: DateTime<Utc>,
    pub sync_deadline_at: DateTime<Utc>,
    pub state: String,
    pub target_id: Option<Uuid>,
    pub playback_mode: String,
    pub playback_hls: bool,
    pub playback_mp4: bool,
    pub(crate) playback_formats: Option<Json<Vec<Format>>>,
    pub target_job_id: Option<Uuid>,
    pub target_position: Option<Json<Position>>,
}

impl Session {
    pub fn value(&self) -> serde_json::Value {
        serde_json::json!({
            "session_id": self.session_id, "branch_id": self.branch_id, "branch_mode": self.branch_mode,
            "track_selection": self.playback_formats.is_some(),
            "device_id": self.device_id, "item_id": self.item_id, "media_version_id": self.version_id,
            "initial_base_revision": self.initial_base_revision, "start_position": self.start_position.0,
            "state": self.state, "sync_deadline_at": self.sync_deadline_at, "active_until": self.active_until,
        })
    }
}

pub(crate) struct SessionOptions<'a> {
    pub session_id: Uuid,
    pub channel: &'static str,
    pub target: Uuid,
    pub mode: &'a str,
    pub hls: bool,
    pub mp4: bool,
    pub formats: Option<&'a [Format]>,
}

pub(crate) async fn create_session(
    conn: &mut PgConnection,
    principal: &Principal,
    item: Uuid,
    revision: i64,
    position: Position,
    options: SessionOptions<'_>,
) -> Result<Session, Error> {
    sqlx::query_as(
        "WITH created AS (
            INSERT INTO playback_sessions(session_id,branch_id,user_id,device_id,item_id,version_id,
                initial_base_revision,start_position,active_until,sync_deadline_at,target_id,target_position,
                playback_mode,playback_hls,playback_mp4,media_channel,playback_formats)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,now()+interval '2 hours',now()+interval '30 days',$9,$8,$10,$11,$12,$13,$15)
            RETURNING *
         ), abs_owner AS (
            INSERT INTO abs_playback_logins(session_id,family_id)
            SELECT session_id,$14 FROM created WHERE media_channel='audiobookshelf'
         ), initialized AS (
            INSERT INTO playback_branch_progress(session_id,base_revision,last_position)
            SELECT session_id,initial_base_revision,start_position FROM created
            RETURNING session_id,branch_mode
         )
         SELECT s.*,initialized.branch_mode,CASE
            WHEN s.closed OR now() >= s.sync_deadline_at THEN 'closed'
            WHEN now() >= s.active_until THEN 'suspended'
            ELSE 'active' END AS state
         FROM created s JOIN initialized USING(session_id) JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=s.user_id AND g.can_read",
    )
    .bind(options.session_id).bind(Uuid::new_v4()).bind(principal.user_id).bind(principal.device_id)
    .bind(item).bind(position.media_version_id).bind(revision).bind(Json(position))
    .bind(options.target).bind(options.mode).bind(options.hls).bind(options.mp4).bind(options.channel)
    .bind(principal.family_id).bind(options.formats.map(Json))
    .fetch_optional(conn).await?.ok_or(Error::Missing)
}

pub async fn session(
    conn: &mut PgConnection,
    principal: &Principal,
    id: Uuid,
    branch: bool,
    lock: bool,
) -> Result<Session, Error> {
    let key = if branch { "branch_id" } else { "session_id" };
    // Sync inserts take KEY SHARE through their session foreign keys.
    let locking = if lock { " FOR NO KEY UPDATE OF s" } else { "" };
    sqlx::query_as(&format!(
        "SELECT s.*,p.branch_mode,CASE
            WHEN s.closed OR now() >= s.sync_deadline_at THEN 'closed'
            WHEN now() >= s.active_until THEN 'suspended'
            ELSE 'active' END AS state
         FROM playback_sessions s JOIN playback_branch_progress p USING(session_id) JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=s.user_id AND g.can_read
         WHERE s.user_id=$1 AND s.device_id=$2 AND s.{key}=$3 AND NOT i.hidden AND COALESCE(g.can_play,true)
           AND (s.media_channel IS DISTINCT FROM 'audiobookshelf' OR EXISTS (
               SELECT FROM abs_playback_logins a WHERE a.session_id=s.session_id AND a.family_id=$4
           )){locking}"
    ))
    .bind(principal.user_id)
    .bind(principal.device_id)
    .bind(id)
    .bind(principal.family_id)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Missing)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum BranchMode {
    Progress,
    HistoryOnly,
}

pub async fn set_progress(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    revision: i64,
    position: Option<Position>,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO user_progress(user_id,item_id,revision,position) VALUES($1,$2,$3,$4)
         ON CONFLICT(user_id,item_id) DO UPDATE SET revision=EXCLUDED.revision,position=EXCLUDED.position",
    )
    .bind(user).bind(item).bind(revision).bind(position.map(Json))
    .execute(conn).await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct BranchProgress {
    pub base_revision: i64,
    pub branch_mode: BranchMode,
    pub last_position: Json<Position>,
    pub next_sequence: i64,
    pub conflict_id: Option<Uuid>,
    pub committed_at: DateTime<Utc>,
}

pub async fn lock_branch_progress(
    conn: &mut PgConnection,
    session: Uuid,
) -> Result<BranchProgress, Error> {
    sqlx::query_as(
        "SELECT base_revision,branch_mode,last_position,next_sequence,conflict_id,clock_timestamp() AS committed_at
         FROM playback_branch_progress WHERE session_id=$1 FOR NO KEY UPDATE",
    )
    .bind(session)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u128, ordinal: i32, offset_ms: i64, duration_ms: i64) -> Track {
        Track {
            track_id: Uuid::from_u128(id),
            ordinal,
            offset_ms,
            duration_ms,
            label: None,
            stream_index: 0,
            sha256: vec![id as u8; 32],
            size_bytes: duration_ms,
            container: None,
            codec: None,
            content_type: None,
            snapshot_cache_key: None,
            source_key: None,
            snapshot_unavailable: false,
        }
    }

    #[test]
    fn canonical_boundaries_and_unique_mapping() {
        let version = Uuid::from_u128(11);
        let source = Timeline {
            media_version_id: version,
            duration_ms: 150_000,
            tracks: vec![track(21, 1, 0, 60_000), track(22, 2, 60_000, 90_000)],
            chapters: Vec::new(),
        };
        let expected = [
            (59_999, 21, 59_999),
            (60_000, 22, 0),
            (75_000, 22, 15_000),
            (150_000, 22, 90_000),
        ];
        for (book_ms, id, track_ms) in expected {
            assert_eq!(
                source.at(book_ms),
                Some(Position {
                    media_version_id: version,
                    track_id: Uuid::from_u128(id),
                    track_ms,
                    book_ms,
                })
            );
        }
        assert!(source.at(150_001).is_none());
        assert!(!source.includes(Position {
            media_version_id: version,
            track_id: Uuid::from_u128(21),
            track_ms: 60_000,
            book_ms: 60_000,
        }));

        let mut destination = Timeline {
            media_version_id: Uuid::from_u128(12),
            duration_ms: source.duration_ms,
            tracks: vec![track(22, 1, 0, 90_000), track(21, 2, 90_000, 60_000)],
            chapters: Vec::new(),
        };
        assert_eq!(
            destination
                .map(&source, source.at(75_000).unwrap())
                .unwrap()
                .book_ms,
            15_000
        );
        assert!(
            destination
                .map(&source, source.at(150_000).unwrap())
                .is_none()
        );
        destination.tracks.push(track(22, 3, 150_000, 90_000));
        destination.duration_ms = 240_000;
        assert!(
            destination
                .map(&source, source.at(75_000).unwrap())
                .is_none()
        );
    }
}
