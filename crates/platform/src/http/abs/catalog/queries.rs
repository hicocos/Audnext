use std::collections::BTreeMap;

use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::super::detail::{Detail, FileRow};
use super::{Filter, Problem};
use crate::pg::{
    self,
    catalog::{ITEM_HEALTH, PAGE_HEALTH, RECENT_PAGE},
};

// Shared native status, but publication and read access are independent of whether
// a finished snapshot or even a media version exists. A book can precede its recording.
fn visible_books(health: &str) -> String {
    format!(
        "WITH books AS NOT MATERIALIZED (
            SELECT i.item_id,i.library_id,i.title,i.discovery_title,i.search_fields,i.version_id,i.snapshot_only,i.cover_id,
                   coalesce(i.overrides->'tags',i.metadata->'fields'->'tags','[]') AS tags,
                   coalesce(i.metadata->'bibliography','{{}}') AS bibliography,
                   i.metadata->'sequences' AS sequences,
                   CASE WHEN i.metadata->'bibliography'->>'publishedYear' ~ '^[0-9]{{4}}'
                     THEN left(i.metadata->'bibliography'->>'publishedYear',4)::int END AS year,
                   coalesce(i.overrides->>'description',i.metadata->'fields'->>'description') AS description,
                   (SELECT min(created_at) FROM media_versions WHERE item_id=i.item_id) AS added_at,
                   v.created_at AS updated_at,v.duration_ms,
                   health.reason AS status_reason,
                   COALESCE(g.can_play,true) AND health.reason='available'
                       AND EXISTS (SELECT FROM media_tracks WHERE version_id=i.version_id) AS playable,
                   coalesce(c.completed,false) AS finished,
                   coalesce((p.position->>'book_ms')::bigint,0) AS position_ms,
                   p.last_confirmed_at AS confirmed_at
            FROM catalog_items i
            JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
            LEFT JOIN media_versions v ON v.version_id=i.version_id
            {health}
            LEFT JOIN user_progress p ON p.user_id=$1 AND p.item_id=i.item_id
            LEFT JOIN user_completion c ON c.user_id=$1 AND c.item_id=i.item_id
            WHERE ($2::uuid IS NULL OR i.library_id=$2) AND NOT i.hidden
        )"
    )
}

// Keep physical paths, scan locations, track fingerprints, and storage identifiers
// out of ABS's item and file metadata.
const CARD: &str = "
    jsonb_build_object(
        'id',b.item_id,'libraryId',b.library_id,'mediaType','book',
        'ino',b.item_id,'folderId','','path','','relPath','',
        'mtimeMs',0,'ctimeMs',0,'birthtimeMs',0,
        'addedAt',coalesce(floor(extract(epoch from b.added_at)*1000),0),
        'updatedAt',coalesce(floor(extract(epoch from b.updated_at)*1000),0),
        'isMissing',coalesce(shown.reason IN ('missing','root_offline','playback_unavailable'),false),
        'isInvalid',coalesce(shown.reason='invalid',false),
        'numFiles',t.count,'size',t.size,
        'media',jsonb_build_object(
            'id',b.item_id,'libraryItemId',b.item_id,
            'metadata',jsonb_build_object(
                'title',b.title,'titleIgnorePrefix',b.title,'description',b.description,
                'authors',coalesce(e.authors,'[]'),'authorName',coalesce(e.author_name,''),
                'authorNameLF',coalesce(e.last_first,''),
                'narrators',coalesce(e.narrators,'[]'),'narratorName',coalesce(e.narrator_name,''),
                'series',coalesce(e.series,'[]'),'seriesName',coalesce(e.series_name,''),
                'genres','[]'::jsonb,'explicit',false,'abridged',false
            ) || b.bibliography,
            'coverPath',CASE WHEN b.cover_id IS NOT NULL THEN format('/api/items/%s/cover',b.item_id) END,
            'tags',b.tags,'numTracks',t.count,'numAudioFiles',t.count,'numChapters',ch.count,
            'duration',CASE WHEN t.count>0 THEN b.duration_ms/1000.0 ELSE 0 END,
            'size',t.size,'ebookFormat',null
        )
    )";

const LAST_FIRST: &str = r"
    CASE WHEN e.name LIKE '%,%' THEN e.name
         ELSE regexp_replace(e.name, '^(.+) ([^ ]+)$', '\2, \1') END";

enum CardProjection {
    Selected,
    Catalog,
    Detail,
}

fn card_joins(projection: CardProjection) -> String {
    // For paged results, defer status until the matching books are known.
    // Reuse the status already needed for filters and detailed timelines.
    let status = match projection {
        CardProjection::Selected => format!(
            "CROSS JOIN LATERAL (
                SELECT health.reason
                FROM (SELECT b.item_id,b.version_id,b.snapshot_only) i {PAGE_HEALTH}
             ) shown"
        ),
        _ => "CROSS JOIN LATERAL (SELECT b.status_reason AS reason) shown".into(),
    };
    // Session handlers already loaded one edition. Skip its arrays only
    // when it is also the current edition shown inside the library item.
    let (tracks, chapters) = if matches!(projection, CardProjection::Detail) {
        (
            ",coalesce(json_agg(f ORDER BY f.ordinal)
               FILTER (WHERE b.version_id IS DISTINCT FROM $4::uuid),'[]') AS entries",
            ",coalesce(json_agg(c ORDER BY c.start_ms,c.chapter_id)
               FILTER (WHERE b.version_id IS DISTINCT FROM $4::uuid),'[]') AS entries",
        )
    } else {
        ("", "")
    };
    format!(
        "{status} CROSS JOIN LATERAL (
            SELECT count(*) AS count,coalesce(sum(size_bytes),0) AS size {tracks}
            FROM (
                SELECT ordinal,track_id,label,offset_ms,duration_ms,size_bytes
                FROM media_tracks WHERE version_id=b.version_id
            ) f
        ) t
        CROSS JOIN LATERAL (
            SELECT count(*) AS count {chapters}
            FROM (
                SELECT chapter_id,title,start_ms,end_ms FROM media_chapters WHERE version_id=b.version_id
            ) c
        ) ch
        CROSS JOIN LATERAL (
            SELECT jsonb_agg(jsonb_build_object('id',e.entity_id,'name',e.name) ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='authors') AS authors,
                   string_agg(e.name,', ' ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='authors') AS author_name,
                   string_agg({LAST_FIRST},', ' ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='authors') AS last_first,
                   jsonb_agg(e.name ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='narrators') AS narrators,
                   string_agg(e.name,', ' ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='narrators') AS narrator_name,
                   jsonb_agg(jsonb_build_object('id',e.entity_id,'name',e.name,'sequence',seq.value) ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='series') AS series,
                   string_agg(e.name || coalesce(' #'||seq.value,''),', ' ORDER BY e.name,e.entity_id)
                       FILTER (WHERE e.kind='series') AS series_name
            FROM item_entities a JOIN named_entities e USING(entity_id)
            CROSS JOIN LATERAL (SELECT CASE WHEN a.volume_manual THEN a.volume::text
                ELSE coalesce(b.sequences->>e.name,a.volume::text) END value) seq
            WHERE a.item_id=b.item_id
        ) e"
    )
}

const FILTER: &str = "
    CASE $3::text
      WHEN 'all' THEN true
      WHEN 'authors' THEN EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
          WHERE a.item_id=b.item_id AND a.entity_id=$5 AND e.kind='authors')
      WHEN 'series' THEN CASE WHEN $4='no-series' THEN NOT EXISTS (
          SELECT FROM item_entities a JOIN named_entities e USING(entity_id) WHERE a.item_id=b.item_id AND e.kind='series')
          ELSE EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
          WHERE a.item_id=b.item_id AND a.entity_id=$5 AND e.kind='series') END
      WHEN 'narrators' THEN EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
          WHERE a.item_id=b.item_id AND e.name=$4 AND e.kind='narrators')
      WHEN 'tags' THEN b.tags ? $4
      WHEN 'genres' THEN b.bibliography->'genres' ? $4
      WHEN 'languages' THEN b.bibliography->>'language'=$4
      WHEN 'publishers' THEN b.bibliography->>'publisher'=$4
      WHEN 'publishedDecades' THEN (b.year/10*10)::text=$4
      WHEN 'issues' THEN b.status_reason IN ('invalid','missing','root_offline','playback_unavailable')
      WHEN 'tracks' THEN CASE $4
          WHEN 'none' THEN NOT EXISTS (SELECT FROM media_tracks WHERE version_id=b.version_id)
          WHEN 'single' THEN (SELECT count(*) FROM (
              SELECT FROM media_tracks WHERE version_id=b.version_id LIMIT 2
          ) two)=1
          WHEN 'multi' THEN EXISTS (SELECT FROM media_tracks WHERE version_id=b.version_id OFFSET 1)
          ELSE false END
      WHEN 'ebooks' THEN $4='no-ebook'
      WHEN 'missing' THEN CASE $4
          WHEN 'description' THEN coalesce(b.description,'')=''
          WHEN 'cover' THEN b.cover_id IS NULL
          WHEN 'tags' THEN b.tags='[]'
          WHEN 'chapters' THEN NOT EXISTS (SELECT FROM media_chapters WHERE version_id=b.version_id)
          WHEN 'authors' THEN NOT EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
              WHERE a.item_id=b.item_id AND e.kind='authors')
          WHEN 'narrators' THEN NOT EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
              WHERE a.item_id=b.item_id AND e.kind='narrators')
          WHEN 'series' THEN NOT EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
              WHERE a.item_id=b.item_id AND e.kind='series')
          WHEN 'genres' THEN coalesce(b.bibliography->'genres','[]')='[]'
          ELSE $4 IN ('asin','isbn','subtitle','publishedYear','publisher','language')
            AND coalesce(b.bibliography->>$4,'')='' END
      WHEN 'progress' THEN CASE $4
          WHEN 'finished' THEN b.finished
          WHEN 'not-finished' THEN NOT b.finished
          WHEN 'not-started' THEN NOT b.finished AND b.position_ms=0
          WHEN 'in-progress' THEN NOT b.finished AND b.position_ms>0
          WHEN 'audio-in-progress' THEN NOT b.finished AND b.position_ms>0
          ELSE false END
      WHEN 'continue' THEN b.playable AND NOT b.finished AND b.position_ms>0
      WHEN 'finished-playable' THEN b.playable AND b.finished
      ELSE false
    END";

pub(super) fn book_order(sort: Option<&str>, desc: bool) -> Result<String, Problem> {
    let key = match sort.unwrap_or("media.metadata.title") {
        "media.metadata.title" | "title" => "b.discovery_title",
        "addedAt" => "b.added_at",
        "updatedAt" => "b.updated_at",
        "media.duration" | "duration" => "CASE WHEN EXISTS (SELECT FROM media_tracks WHERE version_id=b.version_id) THEN b.duration_ms ELSE 0 END",
        "size" | "media.size" => "(SELECT coalesce(sum(size_bytes),0) FROM media_tracks WHERE version_id=b.version_id)",
        "media.metadata.authorName" => "(SELECT string_agg(lower(e.name),', ' ORDER BY e.name,e.entity_id)
              FROM item_entities a JOIN named_entities e USING(entity_id) WHERE a.item_id=b.item_id AND e.kind='authors')",
        "media.metadata.authorNameLF" => return Ok(format!(
            "(SELECT string_agg(lower({LAST_FIRST}),', ' ORDER BY e.name,e.entity_id)
              FROM item_entities a JOIN named_entities e USING(entity_id) WHERE a.item_id=b.item_id AND e.kind='authors') {} NULLS LAST,b.discovery_title", direction(desc)
        )),
        "sequence" => "(SELECT a.volume FROM item_entities a JOIN named_entities e USING(entity_id)
              WHERE a.item_id=b.item_id AND a.entity_id=$5 AND e.kind='series')",
        "progress" => "CASE WHEN b.finished THEN 1.0 ELSE b.position_ms::numeric/nullif(b.duration_ms,0) END",
        "progress.createdAt" => "b.confirmed_at",
        "progress.finishedAt" => "CASE WHEN b.finished THEN b.confirmed_at END",
        "media.metadata.publishedYear" => "b.year",
        "birthtimeMs" | "mtimeMs" => return Ok("b.discovery_title".into()),
        // Use a stable daily shuffle so paging doesn't skip or repeat random results.
        "random" => "md5(b.item_id::text || $1::text || current_date::text)",
        _ => return Err(Problem::Invalid),
    };
    Ok(format!(
        "{key} {} NULLS LAST,b.discovery_title",
        direction(desc)
    ))
}

pub(super) struct BookPage<'a> {
    pub(super) limit: Option<i64>,
    pub(super) offset: i64,
    pub(super) filter: &'a Filter,
    pub(super) order: &'a str,
}

pub(super) async fn book_page(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    page: BookPage<'_>,
) -> Result<(i64, Vec<Value>), Problem> {
    let order = page.order;
    let projection = match (page.limit, page.filter.group.as_str()) {
        (None, _) | (_, "issues" | "continue" | "finished-playable") => CardProjection::Catalog,
        _ => CardProjection::Selected,
    };
    // Ordering by the computed row number would sort the full library a
    // second time before LIMIT. Use the same keys as the window instead.
    let sql = format!(
        "{}, filtered AS NOT MATERIALIZED (
            SELECT b.* FROM books b
            WHERE {FILTER}
        ), picked AS (
            SELECT b.*,row_number() OVER (ORDER BY {order},b.item_id) AS rank
            FROM filtered b ORDER BY {order},b.item_id LIMIT $6 OFFSET $7
        )
        SELECT (SELECT count(*) FROM filtered) AS total,
            coalesce((SELECT jsonb_agg({CARD} ORDER BY b.rank) FROM picked b {}),'[]') AS results",
        visible_books(ITEM_HEALTH),
        card_joins(projection)
    );
    let (total, Json(mut books)): (i64, Json<Vec<Value>>) = sqlx::query_as(&sql)
        .bind(user)
        .bind(library)
        .bind(&page.filter.group)
        .bind(page.filter.value.as_deref())
        .bind(page.filter.entity)
        .bind(page.limit)
        .bind(page.offset)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
    books.iter_mut().for_each(escape_description);
    Ok((total, books))
}

/// Rank narrow rows, then render the union of the three bounded shelves.
/// The counts include every eligible book, including unrecorded titles on
/// Recently Added. Both listening shelves additionally require play access.
pub(super) async fn shelves(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    limit: i64,
) -> Result<BTreeMap<String, (i64, Vec<Value>)>, Problem> {
    let sql = format!(
        "{}, visible AS MATERIALIZED (SELECT item_id FROM books),
        {RECENT_PAGE}, activity AS MATERIALIZED (
            SELECT i.item_id,i.version_id,i.snapshot_only,p.last_confirmed_at AS confirmed_at,
                   coalesce(c.completed,false) AS finished
            FROM (SELECT item_id,position,last_confirmed_at FROM user_progress WHERE user_id=$1) p
            FULL JOIN (SELECT item_id,completed FROM user_completion WHERE user_id=$1 AND completed) c USING(item_id)
            JOIN catalog_items i USING(item_id)
            JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
            WHERE i.library_id=$2 AND NOT i.hidden AND coalesce(g.can_play,true)
              AND (c.completed OR (p.position->>'book_ms')::bigint>0)
        ), listening AS MATERIALIZED (
            SELECT i.item_id,i.confirmed_at,i.finished
            FROM activity i {ITEM_HEALTH}
            WHERE health.reason='available'
              AND EXISTS (SELECT FROM media_tracks WHERE version_id=i.version_id)
        ), picked AS MATERIALIZED (
            (SELECT 'continue-listening' AS shelf,item_id,confirmed_at AS stamp,count(*) OVER () AS total
             FROM listening WHERE NOT finished
             ORDER BY stamp DESC NULLS LAST,item_id LIMIT $3)
            UNION ALL
            (SELECT 'recently-added',item_id,first_media_version_at,(SELECT count(*) FROM visible)
             FROM recent_page)
            UNION ALL
            (SELECT 'listen-again',item_id,confirmed_at AS stamp,count(*) OVER ()
             FROM listening WHERE finished
             ORDER BY stamp DESC NULLS LAST,item_id LIMIT $3)
        ), cards AS MATERIALIZED (
            SELECT b.item_id,{CARD} AS card
            FROM (SELECT DISTINCT item_id FROM picked) p JOIN books b USING(item_id) {}
        )
        SELECT p.shelf,p.total,json_agg(c.card ORDER BY p.stamp DESC NULLS LAST,p.item_id)
        FROM picked p JOIN cards c USING(item_id) GROUP BY p.shelf,p.total",
        visible_books(ITEM_HEALTH),
        card_joins(CardProjection::Selected),
    );
    let rows = sqlx::query_as::<_, (String, i64, Json<Vec<Value>>)>(&sql)
        .bind(user)
        .bind(library)
        .bind(limit)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(rows
        .into_iter()
        .map(|(key, total, Json(mut books))| {
            books.iter_mut().for_each(escape_description);
            (key, (total, books))
        })
        .collect())
}

pub(in crate::http::abs) async fn book_details(
    conn: &mut PgConnection,
    user: Uuid,
    items: &[Uuid],
    expanded: bool,
    layout: Option<&pg::playback::Timeline>,
) -> Result<BTreeMap<Uuid, Detail>, Problem> {
    // Transfer each timeline only once. Limit each statement to a few books
    // because an individual timeline can already have thousands of entries.
    let playable = if expanded {
        "coalesce(b.playable,false)"
    } else {
        "false"
    };
    let sql = format!(
        "{} SELECT b.item_id,b.version_id,{CARD},ch.entries,t.entries,{playable}
         FROM books b {} WHERE b.item_id=ANY($3)",
        visible_books(PAGE_HEALTH),
        card_joins(CardProjection::Detail),
    );
    type Row = (
        Uuid,
        Option<Uuid>,
        Value,
        Json<Vec<pg::playback::Chapter>>,
        Json<Vec<FileRow>>,
        bool,
    );
    let loaded = layout.map(|t| t.media_version_id);
    let mut books = BTreeMap::new();
    for batch in items.chunks(8) {
        let rows = sqlx::query_as::<_, Row>(&sql)
            .bind(user)
            .bind(None::<Uuid>)
            .bind(batch)
            .bind(loaded)
            .fetch_all(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        for (id, version, mut book, Json(chapters), Json(tracks), playable) in rows {
            escape_description(&mut book);
            let current = layout.filter(|_| loaded == version);
            books.insert(
                id,
                Detail::new(book, expanded, playable, current, tracks, chapters)?,
            );
        }
    }
    Ok(books)
}

fn escape_description(book: &mut Value) {
    // Native descriptions are plain text. ABS clients render this field as HTML.
    let description = &mut book["media"]["metadata"]["description"];
    if let Some(text) = description.as_str() {
        *description = json!(
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        );
    }
}

fn direction(descending: bool) -> &'static str {
    if descending { "DESC" } else { "ASC" }
}

pub(super) async fn library_stats(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<BTreeMap<Uuid, Value>, Problem> {
    let sql = format!(
        "{} SELECT b.library_id,jsonb_build_object(
             'totalItems',count(*),'totalSize',sum(t.size),'numAudioFiles',sum(t.count),
             'totalDuration',coalesce(sum(b.duration_ms) FILTER (WHERE t.count>0),0)/1000.0
         )
         FROM books b CROSS JOIN LATERAL (
            SELECT count(*) AS count,coalesce(sum(size_bytes),0) AS size
            FROM media_tracks WHERE version_id=b.version_id
         ) t
         GROUP BY b.library_id",
        visible_books(ITEM_HEALTH)
    );
    let stats: Vec<(Uuid, Value)> = sqlx::query_as(&sql)
        .bind(user)
        .bind(None::<Uuid>)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(stats.into_iter().collect())
}

pub(super) async fn filter_data(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
) -> Result<Value, Problem> {
    let sql = format!(
        "{}, visible AS MATERIALIZED (SELECT item_id,status_reason,tags,bibliography,year FROM books),
        entities AS (
            SELECT DISTINCT e.kind,e.entity_id,e.name FROM visible b
            JOIN item_entities a USING(item_id) JOIN named_entities e USING(entity_id)
        ),
        tags AS (SELECT DISTINCT tag FROM visible b CROSS JOIN LATERAL jsonb_array_elements_text(b.tags) tag)
        SELECT jsonb_build_object(
          'authors',coalesce((SELECT jsonb_agg(jsonb_build_object('id',entity_id,'name',name) ORDER BY name,entity_id) FROM entities WHERE kind='authors'),'[]'),
          'series',coalesce((SELECT jsonb_agg(jsonb_build_object('id',entity_id,'name',name) ORDER BY name,entity_id) FROM entities WHERE kind='series'),'[]'),
          'narrators',coalesce((SELECT jsonb_agg(name ORDER BY name) FROM entities WHERE kind='narrators'),'[]'),
          'tags',coalesce((SELECT jsonb_agg(tag ORDER BY tag) FROM tags),'[]'),
          'genres',ARRAY(SELECT DISTINCT genre FROM visible v CROSS JOIN LATERAL jsonb_array_elements_text(v.bibliography->'genres') genre ORDER BY genre),
          'languages',ARRAY(SELECT DISTINCT bibliography->>'language' FROM visible WHERE bibliography ? 'language' ORDER BY 1),
          'publishers',ARRAY(SELECT DISTINCT bibliography->>'publisher' FROM visible WHERE bibliography ? 'publisher' ORDER BY 1),
          'publishedDecades',ARRAY(SELECT DISTINCT (year/10*10)::text FROM visible WHERE year>0 AND year<3000 ORDER BY 1),
          'bookCount',(SELECT count(*) FROM visible),
          'authorCount',(SELECT count(*) FROM entities WHERE kind='authors'),
          'seriesCount',(SELECT count(*) FROM entities WHERE kind='series'),
          'podcastCount',0,
          'numIssues',(SELECT count(*) FROM visible WHERE status_reason IN ('invalid','missing','root_offline','playback_unavailable'))
        )",
        visible_books(ITEM_HEALTH),
    );
    sqlx::query_scalar(&sql)
        .bind(user)
        .bind(library)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)
        .map_err(Problem::from)
}

pub(super) async fn search(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    term: &str,
    limit: i64,
) -> Result<Value, Problem> {
    let literal = pg::catalog::literal_predicate(Some(term));
    // Share IDs, tags and genres across the library. Count visible matches
    // before applying a separate limit for each kind. Only the displayed
    // authors and series need their first and last edition dates.
    let sql = format!(
        "{}, matched AS (
            SELECT i.* FROM books i WHERE {literal}
            ORDER BY i.discovery_title,i.item_id LIMIT $4
        ), visible AS MATERIALIZED (
            SELECT item_id,tags,bibliography->'genres' AS genres FROM books
        ),
        ranked_names AS MATERIALIZED (
            SELECT e.kind,e.entity_id,e.name,count(*) AS count,
                   row_number() OVER (PARTITION BY e.kind ORDER BY e.name,e.entity_id) AS rank
            FROM visible b JOIN item_entities a USING(item_id) JOIN named_entities e USING(entity_id)
            WHERE strpos(lower(e.name),$3)>0
            GROUP BY e.kind,e.entity_id
        ), names AS (
            SELECT n.*,dates.* FROM ranked_names n
            CROSS JOIN LATERAL (
                SELECT coalesce(floor(extract(epoch from min(b.added_at))*1000),0) AS added_at,
                       coalesce(floor(extract(epoch from max(b.updated_at))*1000),0) AS updated_at
                FROM books b JOIN item_entities a USING(item_id)
                WHERE a.entity_id=n.entity_id AND n.kind<>'narrators'
            ) dates WHERE n.rank<=$4
        ),
        tags AS (
          SELECT tag,count(*) AS count FROM visible b CROSS JOIN LATERAL jsonb_array_elements_text(b.tags) tag
          WHERE strpos(lower(tag),$3)>0 GROUP BY tag ORDER BY count DESC,tag LIMIT $4
        ),
        genres AS (
          SELECT genre,count(*) AS count FROM visible b CROSS JOIN LATERAL jsonb_array_elements_text(b.genres) genre
          WHERE strpos(lower(genre),$3)>0 GROUP BY genre ORDER BY count DESC,genre LIMIT $4
        )
        SELECT jsonb_build_object(
          'book',coalesce((SELECT jsonb_agg(jsonb_build_object('libraryItem',{CARD})
                                ORDER BY b.discovery_title,b.item_id) FROM matched b {}),'[]'),
          'authors',coalesce((SELECT jsonb_agg(value ORDER BY name,entity_id) FROM (
              SELECT name,entity_id,jsonb_build_object(
                  'id',entity_id,'name',name,'libraryId',$2,'numBooks',count,'addedAt',added_at,'updatedAt',updated_at
              ) value
              FROM names WHERE kind='authors') n),'[]'),
          'narrators',coalesce((SELECT jsonb_agg(value ORDER BY name) FROM (
              SELECT name,jsonb_build_object('name',name,'numBooks',count) value
              FROM names WHERE kind='narrators') n),'[]'),
          'series',coalesce((SELECT jsonb_agg(value ORDER BY name,entity_id) FROM (
              SELECT grouped.name,grouped.entity_id,jsonb_build_object(
                  'series',jsonb_build_object(
                    'id',grouped.entity_id,'name',grouped.name,'libraryId',$2,
                    'addedAt',grouped.added_at,'updatedAt',grouped.updated_at
                  ),
                  'books',{}
              ) value
              FROM names grouped WHERE grouped.kind='series') s),'[]'),
          'tags',coalesce((SELECT jsonb_agg(jsonb_build_object('name',tag,'numItems',count) ORDER BY count DESC,tag) FROM tags),'[]'),
          'genres',coalesce((SELECT jsonb_agg(jsonb_build_object('name',genre,'numItems',count) ORDER BY count DESC,genre) FROM genres),'[]')
        )",
        visible_books(ITEM_HEALTH),
        card_joins(CardProjection::Selected),
        series_books("LIMIT 6", CardProjection::Selected)
    );
    let mut result: Value = sqlx::query_scalar(&sql)
        .bind(user)
        .bind(library)
        .bind(term)
        .bind(limit)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
    if let Some(books) = result["book"].as_array_mut() {
        for entry in books {
            escape_description(&mut entry["libraryItem"]);
        }
    }
    if let Some(series) = result["series"].as_array_mut() {
        escape_series_books(series);
    }
    Ok(result)
}

fn series_books(limit: &'static str, projection: CardProjection) -> String {
    format!(
        "(SELECT jsonb_agg({CARD} ORDER BY b.volume NULLS LAST,b.discovery_title,b.item_id)
          FROM (SELECT b.*,a.volume FROM books b JOIN item_entities a USING(item_id)
                WHERE a.entity_id=grouped.entity_id ORDER BY a.volume NULLS LAST,b.discovery_title,b.item_id {limit}) b
          {})",
        card_joins(projection),
    )
}

fn escape_series_books(series: &mut [Value]) {
    for entry in series {
        if let Some(books) = entry["books"].as_array_mut() {
            books.iter_mut().for_each(escape_description);
        }
    }
}

pub(super) fn entity_order(sort: Option<&str>, descending: bool) -> Result<String, Problem> {
    let key = match sort.unwrap_or("name") {
        "name" => "lower(e.name)",
        "lastFirst" => "e.last_first",
        "numBooks" | "totalBooks" => "e.book_count",
        "addedAt" => "e.added_at",
        "updatedAt" | "lastBookUpdated" => "e.updated_at",
        "lastBookAdded" => "e.last_book_added",
        "totalDuration" => "e.duration",
        "random" => "md5(e.entity_id::text || $1::text || current_date::text)",
        _ => return Err(Problem::Invalid),
    };
    Ok(format!(
        "{key} {} NULLS LAST,e.entity_id",
        direction(descending)
    ))
}

pub(super) async fn entity_page(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    kind: &str,
    order: &str,
    limit: Option<i64>,
    offset: i64,
) -> Result<(i64, Vec<Value>), Problem> {
    let books = if kind == "series" {
        let projection = if limit.is_some() {
            CardProjection::Selected
        } else {
            CardProjection::Catalog
        };
        format!(",'books',{}", series_books("", projection))
    } else {
        String::new()
    };
    // Both first and last book dates use the first edition of each item.
    // Aggregate editions once per visible book before expanding name links.
    let sql = format!(
        "{}, editions AS (
            SELECT b.item_id,b.version_id,min(v.created_at) AS added_at,
                   max(v.created_at) FILTER (WHERE v.version_id=b.version_id) AS updated_at,
                   max(v.duration_ms) FILTER (WHERE v.version_id=b.version_id) AS duration_ms
            FROM books b LEFT JOIN media_versions v ON v.item_id=b.item_id
            GROUP BY b.item_id,b.version_id
        ), entities AS MATERIALIZED (
            SELECT e.entity_id,e.name,{LAST_FIRST} AS last_first,count(*) AS book_count,
                   min(b.added_at) AS added_at,max(b.updated_at) AS updated_at,
                   max(b.added_at) AS last_book_added,
                   coalesce(sum(b.duration_ms) FILTER (WHERE EXISTS (
                       SELECT FROM media_tracks WHERE version_id=b.version_id)),0)/1000.0 AS duration
            FROM editions b JOIN item_entities a USING(item_id) JOIN named_entities e USING(entity_id)
            WHERE e.kind=$3 GROUP BY e.entity_id
        ), picked AS (
            SELECT e.*,row_number() OVER (ORDER BY {order}) AS rank
            FROM entities e ORDER BY {order} LIMIT $4 OFFSET $5
        )
        SELECT (SELECT count(*) FROM entities),coalesce(jsonb_agg(jsonb_build_object(
            'id',grouped.entity_id,'name',grouped.name,'nameIgnorePrefix',grouped.name,'lastFirst',grouped.last_first,
            'libraryId',$2,'numBooks',grouped.book_count,'totalBooks',grouped.book_count,'totalDuration',grouped.duration,
            'addedAt',coalesce(floor(extract(epoch from grouped.added_at)*1000),0),
            'updatedAt',coalesce(floor(extract(epoch from grouped.updated_at)*1000),0) {books}
        ) ORDER BY grouped.rank),'[]') FROM picked grouped",
        visible_books(ITEM_HEALTH),
    );
    let (total, Json(mut entities)): (i64, Json<Vec<Value>>) = sqlx::query_as(&sql)
        .bind(user)
        .bind(library)
        .bind(kind)
        .bind(limit)
        .bind(offset)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
    if kind == "series" {
        escape_series_books(&mut entities);
    }
    Ok((total, entities))
}

pub(super) async fn series_detail(
    conn: &mut PgConnection,
    user: Uuid,
    library: Option<Uuid>,
    series: Uuid,
    include_progress: bool,
) -> Result<Value, Problem> {
    let progress = if include_progress {
        ", 'progress',jsonb_build_object(
             'libraryItemIds',jsonb_agg(b.item_id ORDER BY a.volume NULLS LAST,b.discovery_title,b.item_id),
             'libraryItemIdsFinished',coalesce(jsonb_agg(b.item_id ORDER BY a.volume NULLS LAST,b.discovery_title,b.item_id)
                 FILTER (WHERE b.finished),'[]'),
             'isFinished',bool_and(b.finished)
         )"
    } else {
        ""
    };
    let sql = format!(
        "{} SELECT jsonb_build_object(
            'id',e.entity_id,'name',e.name,'nameIgnorePrefix',e.name,'libraryId',b.library_id,
            'addedAt',coalesce(floor(extract(epoch from min(b.added_at))*1000),0),
            'updatedAt',coalesce(floor(extract(epoch from max(b.updated_at))*1000),0) {progress}
        )
        FROM books b JOIN item_entities a USING(item_id) JOIN named_entities e USING(entity_id)
        WHERE e.kind='series' AND e.entity_id=$3
        GROUP BY e.entity_id,b.library_id ORDER BY b.library_id LIMIT 1",
        visible_books(ITEM_HEALTH),
    );
    sqlx::query_scalar(&sql)
        .bind(user)
        .bind(library)
        .bind(series)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)
}
