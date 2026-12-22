//! Audio favorites are independent of the album shelf, progress and bookmarks.
use super::super::catalog::check_page;
use super::*;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/track-favorites", get(list))
        .route("/api/v1/me/track-favorites/albums", get(albums))
        .route("/api/v1/me/track-favorites/{item_id}", get(for_item))
        .route(
            "/api/v1/me/track-favorites/{item_id}/{track_id}",
            put(add).delete(remove),
        )
}

// Appending episodes gives every track a new UUID. Follow identical audio at
// the same ordinal, never a replacement file or a duplicate at another slot.
// Use the target version's own offset and label for playback.
pub(super) const SAME_TRACK: &str = "(t.ordinal,t.sha256,t.size_bytes,t.stream_index) =
                          (saved.ordinal,saved.sha256,saved.size_bytes,saved.stream_index)";

// Count before paging. An album can span many pages of individual favorites,
// and need not be on the album shelf at all.
async fn albums(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<NumberedQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    #[derive(sqlx::FromRow)]
    struct Album {
        #[sqlx(flatten)]
        item: ItemSummary,
        last_added_at: DateTime<Utc>,
        track_count: i64,
    }

    let Query(NumberedQuery {
        limit,
        cursor,
        include_total,
    }) = query.map_err(|_| Problem::Invalid)?;
    check_page(limit, cursor.as_deref())?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let prefix = cursor_scope("tfa1", principal.user_id, ());
    let after = time_cursor(&prefix, cursor.as_deref())?;
    let visible = format!(
        "WITH albums AS (
            SELECT item_id,max(added_at) AS last_added_at,count(*) AS track_count
            FROM user_track_favorites WHERE user_id=$1 GROUP BY item_id
         ), visible AS NOT MATERIALIZED (
            SELECT s.*,a.last_added_at,a.track_count FROM albums a
            JOIN ({} AND NOT i.hidden) s USING(item_id)
            JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=$1 AND g.can_read)",
        catalog::PAGE_VIEW
    );
    let remaining = "$2::uuid IS NULL OR (last_added_at,item_id)<($3::timestamptz,$2)";
    let statement = format!(
        "{visible} SELECT * FROM visible WHERE {remaining} ORDER BY last_added_at DESC,item_id DESC LIMIT $4"
    );
    let count =
        format!("{visible} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) FROM visible");
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(after.map(|(id, _)| id))
            .bind(after.map(|(_, time)| time))
    };
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let albums = bind(&statement)
        .bind((limit + 1) as i64)
        .try_map(|row| Album::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(albums, limit, |a| {
        encode_time_cursor(&prefix, a.item.item_id, a.last_added_at)
    });
    let response = Page {
        items: result.items.into_iter().map(|a| json!({
            "item": a.item.value(), "track_count": a.track_count, "last_added_at": a.last_added_at,
        })).collect(),
        next_cursor: result.next_cursor,
    }.numbered(
        include_total, limit, after.is_none(),
        bind(&count).try_map(|row| <(i64,i64)>::from_row(&row)).fetch_one(&mut *tx),
    ).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackQuery {
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<String>,
    #[serde(default)]
    include_total: bool,
    item_id: Option<Uuid>,
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<TrackQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    #[derive(sqlx::FromRow)]
    struct Entry {
        #[sqlx(flatten)]
        item: ItemSummary,
        added_at: DateTime<Utc>,
        saved_id: Uuid,
        track_version: Uuid,
        playable: bool,
        track: Value,
    }

    let Query(TrackQuery {
        item_id,
        limit,
        cursor,
        include_total,
    }) = query.map_err(|_| Problem::Invalid)?;
    check_page(limit, cursor.as_deref())?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let prefix = cursor_scope("tf1", principal.user_id, item_id);
    let after = time_cursor(&prefix, cursor.as_deref())?;
    // The source track is immutable, including after a favorite is removed.
    // It keeps an album cursor usable even if its boundary entry was deleted.
    let (ordinal, join, remaining, order) = if item_id.is_some() {
        (
            ",src.ordinal",
            "JOIN media_tracks src ON src.track_id=f.track_id",
            "$2::uuid IS NULL OR (ordinal,added_at,saved_id)>((SELECT ordinal FROM media_tracks WHERE track_id=$2),$3::timestamptz,$2)",
            "ordinal,added_at,saved_id",
        )
    } else {
        (
            "",
            "",
            "$2::uuid IS NULL OR (added_at,saved_id)<($3::timestamptz,$2)",
            "added_at DESC,saved_id DESC",
        )
    };
    let visible = format!(
        "WITH visible AS NOT MATERIALIZED (
            SELECT s.*,f.added_at,f.track_id AS saved_id,coalesce(g.can_play,true) AS can_play{ordinal}
            FROM user_track_favorites f {join}
            JOIN ({} AND NOT i.hidden) s USING(item_id)
            JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=f.user_id AND g.can_read
            WHERE f.user_id=$1 AND ($4::uuid IS NULL OR f.item_id=$4))",
        catalog::PAGE_VIEW
    );
    // Page on the immutable saved identity even after a new version is published.
    let statement = format!(
        "{visible}, selected AS (
             SELECT *,row_number() OVER (ORDER BY {order}) AS rank FROM visible WHERE {remaining} ORDER BY {order} LIMIT $5)
         SELECT p.*, a.version_id AS track_version,
            (p.can_play AND p.availability='available' AND t.track_id IS NOT NULL) AS playable,
            json_build_object('track_id',a.track_id,'ordinal',a.ordinal,'label',a.label,
                'offset_ms',a.offset_ms,'duration_ms',a.duration_ms) AS track
         FROM selected p JOIN media_tracks saved ON saved.track_id=p.saved_id
         LEFT JOIN media_tracks t ON t.version_id=p.media_version_id AND {SAME_TRACK}
         JOIN media_tracks a ON a.track_id=coalesce(t.track_id,p.saved_id)
         ORDER BY p.rank"
    );
    let count =
        format!("{visible} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) FROM visible");
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(after.map(|(id, _)| id))
            .bind(after.map(|(_, time)| time))
            .bind(item_id)
    };
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let entries = bind(&statement)
        .bind((limit + 1) as i64)
        .try_map(|row| Entry::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(entries, limit, |e| {
        encode_time_cursor(&prefix, e.saved_id, e.added_at)
    });
    let response = Page {
        items: result
            .items
            .into_iter()
            .map(|e| {
                json!({
                    "item": e.item.value(), "track": e.track,
                    "media_version_id": e.track_version, "added_at": e.added_at, "playable": e.playable,
                })
            })
            .collect(),
        next_cursor: result.next_cursor,
    }
    .numbered(
        include_total,
        limit,
        after.is_none(),
        bind(&count)
            .try_map(|row| <(i64, i64)>::from_row(&row))
            .fetch_one(&mut *tx),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

// Fetch once per album, not on every seek or track boundary.
async fn for_item(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let item = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let version = playback::book(&mut tx, principal.user_id, item, false).await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT t.track_id FROM user_track_favorites f
         JOIN media_tracks saved ON saved.track_id=f.track_id
         JOIN media_tracks t ON t.version_id=$3 AND {SAME_TRACK}
         WHERE f.user_id=$1 AND f.item_id=$2 ORDER BY t.ordinal"
    ))
    .bind(principal.user_id)
    .bind(item)
    .bind(version)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"media_version_id":version, "track_ids":ids})))
}

fn matching_favorite() -> String {
    format!(
        "SELECT f.track_id FROM user_track_favorites f
         JOIN media_tracks saved ON saved.track_id=f.track_id
         JOIN media_tracks t ON t.track_id=$3 AND {SAME_TRACK}
         JOIN media_versions v ON v.version_id=t.version_id AND v.item_id=f.item_id
         WHERE f.user_id=$1 AND f.item_id=$2"
    )
}

type TrackPath = Result<Path<(String, String)>, PathRejection>;

async fn add(
    State(api): State<Api>,
    headers: HeaderMap,
    path: TrackPath,
) -> Result<StatusCode, Problem> {
    let Path((item, track)) = path.map_err(|_| Problem::Invalid)?;
    let (item, track) = (uuid(&item)?, uuid(&track)?);
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let current = playback::book(&mut tx, principal.user_id, item, true).await?;
    let version: Uuid = sqlx::query_scalar(
        "SELECT t.version_id FROM media_tracks t JOIN media_versions v USING(version_id)
         WHERE v.item_id=$1 AND t.track_id=$2",
    )
    .bind(item)
    .bind(track)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if current != Some(version) {
        return Err(Problem::Related(
            "MEDIA_VERSION_CHANGED",
            "current_media_version_id",
            current,
        ));
    }
    sqlx::query(&format!(
        "INSERT INTO user_track_favorites(user_id,item_id,track_id)
         SELECT $1,$2,$3 WHERE NOT EXISTS ({}) ON CONFLICT DO NOTHING",
        matching_favorite()
    ))
    .bind(principal.user_id)
    .bind(item)
    .bind(track)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(api): State<Api>,
    headers: HeaderMap,
    path: TrackPath,
) -> Result<StatusCode, Problem> {
    let Path((item, track)) = path.map_err(|_| Problem::Invalid)?;
    let (item, track) = (uuid(&item)?, uuid(&track)?);
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    // As on the album shelf, allow removing one's own stale or revoked entry.
    sqlx::query(&format!(
        "DELETE FROM user_track_favorites WHERE user_id=$1 AND item_id=$2 AND track_id IN ({})",
        matching_favorite()
    ))
    .bind(principal.user_id)
    .bind(item)
    .bind(track)
    .execute(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable PostgreSQL database"]
    async fn resolves_only_the_same_readers_audio_in_the_same_album_and_slot() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        sqlx::raw_sql(
            "CREATE TEMP TABLE media_versions(version_id int, item_id int);
             CREATE TEMP TABLE media_tracks(track_id int, version_id int, ordinal int,
                 sha256 text, size_bytes int, stream_index int);
             CREATE TEMP TABLE user_track_favorites(user_id int, item_id int, track_id int);
             INSERT INTO media_versions VALUES (10,1),(11,1),(12,2),(13,1),(14,1);
             INSERT INTO media_tracks VALUES
                 (101,10,1,'one',100,0), (111,11,1,'one',100,0), (112,11,2,'one',100,0),
                 (121,12,1,'one',100,0), (131,13,1,'new',100,0), (141,14,1,'one',100,1);
             INSERT INTO user_track_favorites VALUES (9,1,101);",
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        let sql = matching_favorite();
        for (reader, album, track, expected) in [
            (9, 1, 101, Some(101)), // original
            (9, 1, 111, Some(101)), // unchanged track in a longer edition
            (9, 1, 112, None),      // duplicate audio at another ordinal
            (9, 1, 121, None),      // same file in another album
            (9, 2, 121, None),
            (9, 1, 131, None), // replaced file
            (9, 1, 141, None), // different stream
            (8, 1, 101, None), // different reader
        ] {
            let actual: Option<i32> = sqlx::query_scalar(&sql)
                .bind(reader)
                .bind(album)
                .bind(track)
                .fetch_optional(&mut *tx)
                .await
                .unwrap();
            assert_eq!(actual, expected);
        }
        tx.rollback().await.unwrap();
    }
}
