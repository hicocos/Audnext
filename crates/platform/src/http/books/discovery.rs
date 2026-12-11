use super::*;
use crate::http::catalog::check_page;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/discovery/entities", get(entities))
        .route("/api/v1/me/continue", get(recent))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Sort {
    Title,
    Relevance,
    Volume,
    Approximate,
}

#[derive(sqlx::FromRow)]
struct Ranked {
    #[sqlx(flatten)]
    item: ItemSummary,
    rank: i32,
    volume: i32,
    order_key: String,
}

impl Ranked {
    fn fingerprint(&self) -> String {
        scan::cover::path_hash(&catalog::digest(&(self.rank, self.volume, &self.order_key)))
    }
}

const DISCOVERY_FILTERS: &str = "
    JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
    LEFT JOIN item_entities series ON series.item_id=i.item_id AND series.entity_id=($7::uuid[])[3]
    WHERE NOT i.hidden AND ($2::uuid IS NULL OR i.library_id=$2)
      AND ($3::text IS NULL OR i.discovery_document LIKE '%'||$3||'%')
      AND (cardinality($4::text[])=0 OR discovery_short_terms(i.discovery_document) @> $4)
      AND NOT EXISTS (SELECT 1 FROM unnest($5::text[]) word WHERE strpos(i.discovery_document,word)=0)
      AND NOT EXISTS (SELECT 1 FROM unnest($7::uuid[],ARRAY['authors','narrators','series']) wanted(id,kind)
          WHERE wanted.id IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM item_entities a JOIN named_entities e USING(entity_id)
             WHERE a.item_id=i.item_id AND e.entity_id=wanted.id AND e.kind=wanted.kind))";

// Projected search fields start with the title. Keep the original ranking for
// rows imported with a different first field.
const RANK_TITLE: &str = "CASE WHEN i.search_fields[1]=i.title_key
    THEN split_part(i.discovery_document,E'\\n',1) ELSE discovery_text(i.title_key) END";
const LOCATION: &str = "LEFT JOIN scan_locations l ON l.item_id=i.item_id";

// Read a bounded prefix of the title index before applying selective filters.
// In a normalized document a single short term matches exactly when it occurs
// as a substring, since it cannot contain a separator.
const TITLE_WINDOW: &str = "
    , title_window AS MATERIALIZED (
        SELECT i.item_id,i.library_id,i.discovery_title,i.discovery_document,i.snapshot_only
        FROM catalog_items i
        WHERE NOT i.hidden
          AND ($9::uuid IS NULL OR (i.discovery_title,i.item_id)>($12::text COLLATE \"C\",$9))
        ORDER BY i.discovery_title,i.item_id LIMIT ($13*4)
    ), title_page AS MATERIALIZED (
        SELECT i.item_id,0 AS rank,0 AS volume,i.discovery_title AS order_key
        FROM title_window i
        JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
        LEFT JOIN scan_locations l ON l.item_id=i.item_id
        WHERE ($2::uuid IS NULL OR i.library_id=$2)
          AND (i.snapshot_only OR l.item_id IS NOT NULL)
          AND strpos(i.discovery_document,($4::text[])[1])>0
        ORDER BY i.discovery_title,i.item_id LIMIT $13
    ), title_page_full AS MATERIALIZED (
        SELECT count(*)=$13 AS has_page FROM title_page
    )";

pub(super) async fn items(
    api: Api,
    headers: HeaderMap,
    mut query: ItemQuery,
) -> Result<Json<Page<Value>>, Problem> {
    let library = optional_id(query.library_id.as_deref())?;
    let ids = [
        optional_id(query.author_id.as_deref())?,
        optional_id(query.narrator_id.as_deref())?,
        optional_id(query.series_id.as_deref())?,
    ];
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    // Generic plans cannot see the short-term, trigram, and page-anchor predicates
    // that are absent for this request. Pick the index using the actual filters.
    sqlx::query("SET LOCAL plan_cache_mode = force_custom_plan")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if let Some(library) = library {
        catalog::authorized_library(&mut tx, principal.user_id, library, false).await?;
    }
    let phrase: String = sqlx::query_scalar("SELECT discovery_text($1)")
        .bind(query.q.as_deref().unwrap_or_default())
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let (short, mut long): (Vec<_>, Vec<_>) = phrase
        .split_whitespace()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .partition(|word| word.chars().count() < 3);
    if short.len() + long.len() > 12 || phrase.chars().count() > 256 {
        return Err(Problem::InvalidFields);
    }
    let primary = long
        .iter()
        .enumerate()
        .max_by_key(|(_, word)| word.chars().count())
        .map(|(index, _)| index)
        .map(|index| long.swap_remove(index));
    let approximate = if matches!(query.sort, Some(Sort::Approximate))
        && (6..=32).contains(&phrase.len())
        && phrase.bytes().all(|byte| byte.is_ascii_lowercase())
    {
        sqlx::query("SET LOCAL pg_trgm.strict_word_similarity_threshold = '0.65'")
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        Some(DISCOVERY_FILTERS.replacen(
            "i.discovery_document LIKE '%'||$3||'%'",
            "(i.discovery_document LIKE '%'||$3||'%' OR $3 <<% i.discovery_document)",
            1,
        ))
    } else {
        None
    };
    let rank =
        if matches!(query.sort, Some(Sort::Relevance | Sort::Approximate)) && !phrase.is_empty() {
            let last = if approximate.is_some() {
                "WHEN strpos(i.discovery_document,$8)>0 THEN 3 ELSE 4"
            } else {
                "ELSE 3"
            };
            format!(
                "CASE WHEN ({RANK_TITLE})=$8 THEN 0
                      WHEN $8=ANY(string_to_array(i.discovery_document, E'\n')) THEN 1
                      WHEN starts_with(({RANK_TITLE}),$8) THEN 2
                      {last} END"
            )
        } else {
            "CASE WHEN $8::text IS NOT NULL THEN 0 ELSE 0 END".to_owned()
        };
    let volume = if matches!(query.sort, Some(Sort::Volume)) {
        "coalesce(series.volume,2147483647)"
    } else {
        "0"
    };

    let filters = approximate.as_deref().unwrap_or(DISCOVERY_FILTERS);
    // Applying a state filter requires snapshot health before LIMIT. Other
    // requests only need the scan location to establish the same membership.
    let (membership, availability) = if query.availability.is_some() {
        ("JOIN summary s ON s.item_id=i.item_id", "s.availability=$6")
    } else {
        (
            LOCATION,
            "$6::text IS NULL AND (i.snapshot_only OR l.item_id IS NOT NULL)",
        )
    };
    let select = format!(
        "WITH summary AS NOT MATERIALIZED ({ITEM_VIEW}), ranked AS NOT MATERIALIZED (
            SELECT i.item_id, {rank} AS rank, {volume} AS volume, i.discovery_title AS order_key
            FROM catalog_items i {membership} {filters} AND {availability})"
    );
    let anchor_sql = format!(
        "{select} SELECT s.*, r.rank,r.volume,r.order_key
         FROM ranked r JOIN summary s USING(item_id) WHERE r.item_id=$9"
    );
    // Include the lookahead row when deciding whether to skip the unrestricted
    // page. Keep its LIMIT so PostgreSQL plans the fallback for the same size.
    let (window, page_prefix, page_suffix) = if matches!(query.sort, Some(Sort::Title))
        && query.availability.is_none()
        && ids.iter().all(Option::is_none)
        && primary.is_none()
        && short.len() == 1
    {
        (
            TITLE_WINDOW,
            "SELECT * FROM title_page WHERE (SELECT has_page FROM title_page_full)
             UNION ALL SELECT * FROM (",
            ") fallback WHERE NOT (SELECT has_page FROM title_page_full)",
        )
    } else {
        ("", "", "")
    };
    let page_sql = format!(
        "{select}{window}, page AS MATERIALIZED (
            {page_prefix}
            SELECT * FROM ranked WHERE $9::uuid IS NULL
            OR (rank,volume,order_key,item_id)>($10::int,$11::int,$12::text COLLATE \"C\",$9)
            ORDER BY rank,volume,order_key,item_id LIMIT $13
            {page_suffix}
         ) SELECT s.*,p.rank,p.volume,p.order_key FROM page p JOIN summary s USING(item_id)
           ORDER BY p.rank,p.volume,p.order_key,p.item_id"
    );
    let bind = |stmt| {
        sqlx::query_as::<_, Ranked>(stmt)
            .bind(principal.user_id)
            .bind(library)
            .bind(primary)
            .bind(&short)
            .bind(&long)
            .bind(query.availability.as_ref().map(Availability::as_str))
            .bind(ids)
            .bind(&phrase)
    };
    query.q = Some(phrase.clone());
    let prefix = cursor_scope("i2", principal.user_id, &query);
    let anchor = if let Some(cursor) = &query.cursor {
        let (id, fingerprint) = cursor
            .strip_prefix(&prefix)
            .and_then(|value| value.split_once('.'))
            .ok_or(Problem::Invalid)?;
        let row = bind(&anchor_sql)
            .bind(uuid(id)?)
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Invalid)?;
        if fingerprint != row.fingerprint() {
            return Err(Problem::Invalid);
        }
        Some(row)
    } else {
        None
    };
    let rows = bind(&page_sql)
        .bind(anchor.as_ref().map(|row| row.item.item_id))
        .bind(anchor.as_ref().map(|row| row.rank))
        .bind(anchor.as_ref().map(|row| row.volume))
        .bind(anchor.as_ref().map(|row| row.order_key.as_str()))
        .bind((query.limit + 1) as i64)
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |row| {
        format!("{prefix}{}.{}", row.item.item_id, row.fingerprint())
    });
    Ok(Json(Page {
        items: result
            .items
            .into_iter()
            .map(|row| row.item.value())
            .collect(),
        next_cursor: result.next_cursor,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntityQuery {
    kind: EntityKind,
    library_id: Option<String>,
    availability: Option<Availability>,
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<String>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum EntityKind {
    Authors,
    Narrators,
    Series,
}

impl EntityKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Authors => "authors",
            Self::Narrators => "narrators",
            Self::Series => "series",
        }
    }
}

async fn entities(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<EntityQuery>, QueryRejection>,
) -> Result<Json<Page<Value>>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    check_page(query.limit, query.cursor.as_deref())?;
    let library = optional_id(query.library_id.as_deref())?;
    let availability = query.availability.as_ref().map(Availability::as_str);
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    if let Some(library) = library {
        catalog::authorized_library(&mut conn, principal.user_id, library, false).await?;
    }
    let prefix = if library.is_none() && availability.is_none() {
        cursor_scope("e1", principal.user_id, query.kind)
    } else {
        cursor_scope("e2", principal.user_id, (query.kind, library, availability))
    };
    let after = query
        .cursor
        .as_deref()
        .map(|cursor| uuid(cursor.strip_prefix(&prefix).unwrap_or_default()))
        .transpose()?;
    let statement = format!(
        "WITH summary AS ({ITEM_VIEW}), visible AS (
            SELECT e.entity_id,e.name,count(*) AS item_count
            FROM named_entities e JOIN item_entities a USING(entity_id)
            JOIN catalog_items i USING(item_id) JOIN library_grants g USING(library_id)
            JOIN summary s USING(item_id)
            WHERE e.kind=$2 AND g.user_id=$1 AND g.can_read AND NOT i.hidden
                AND ($5::uuid IS NULL OR i.library_id=$5)
                AND ($6::text IS NULL OR s.availability=$6)
            GROUP BY e.entity_id
         )
         SELECT entity_id,name,item_count FROM visible v
         WHERE $3::uuid IS NULL OR (v.name COLLATE \"C\",v.entity_id) >
            (SELECT name COLLATE \"C\",entity_id FROM visible WHERE entity_id=$3)
         ORDER BY name COLLATE \"C\",entity_id LIMIT $4"
    );
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(&statement)
        .bind(principal.user_id)
        .bind(query.kind.as_str())
        .bind(after)
        .bind((query.limit + 1) as i64)
        .bind(library)
        .bind(availability)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |(id, _, _)| format!("{prefix}{id}"));
    Ok(Json(Page {
        items: result
            .items
            .into_iter()
            .map(|(id, name, count)| json!({"entity_id":id,"name":name,"item_count":count}))
            .collect(),
        next_cursor: result.next_cursor,
    }))
}

const RECENT_LIMIT: usize = 20;

#[derive(Deserialize)]
struct RecentQuery {
    library_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
struct RecentEntry {
    item_id: Uuid,
    title: String,
    position: SqlJson<Value>,
    revision: i64,
    #[serde(skip)]
    last_confirmed_at: Option<DateTime<Utc>>,
}

async fn recent(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<RecentQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let library = optional_id(query.library_id.as_deref())?;
    let limit = query.limit.unwrap_or(RECENT_LIMIT);
    let cursor = query.cursor.as_deref();
    check_page(limit, cursor)?;
    let paginated = library.is_some() || query.limit.is_some() || cursor.is_some();
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    if let Some(library) = library {
        catalog::authorized_library(&mut conn, principal.user_id, library, false).await?;
    }
    let prefix = cursor_scope("r1", principal.user_id, library);
    // Older progress rows can have a position but no confirmation timestamp.
    let after = if let Some(id) = cursor
        .and_then(|value| value.strip_prefix(&prefix))
        .and_then(|value| value.strip_suffix(".null"))
    {
        Some((uuid(id)?, None))
    } else {
        time_cursor(&prefix, cursor)?.map(|(id, time)| (id, Some(time)))
    };
    let statement = format!(
        "WITH summary AS ({ITEM_VIEW})
         SELECT s.item_id,s.title,p.position,p.revision,p.last_confirmed_at FROM user_progress p
         JOIN summary s USING(item_id)
         JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=p.user_id AND g.can_read AND coalesce(g.can_play,g.can_read)
         LEFT JOIN user_completion c ON c.user_id=p.user_id AND c.item_id=p.item_id
         WHERE p.user_id=$1 AND NOT i.hidden AND s.availability='available' AND p.position IS NOT NULL
           AND NOT coalesce(c.completed,false)
           AND ($2::uuid IS NULL OR i.library_id=$2)
           AND ($3::uuid IS NULL
                OR ($4::timestamptz IS NOT NULL AND (p.last_confirmed_at<$4 OR p.last_confirmed_at IS NULL))
                OR (p.last_confirmed_at IS NOT DISTINCT FROM $4 AND p.item_id>$3))
         ORDER BY p.last_confirmed_at DESC NULLS LAST,p.item_id LIMIT $5"
    );
    let rows: Vec<RecentEntry> = sqlx::query_as(&statement)
        .bind(principal.user_id)
        .bind(library)
        .bind(after.map(|(id, _)| id))
        .bind(after.and_then(|(_, time)| time))
        .bind((limit + usize::from(paginated)) as i64)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    if !paginated {
        return Ok(Json(json!({"items": rows})));
    }
    let result = page(rows, limit, |entry| match entry.last_confirmed_at {
        Some(time) => encode_time_cursor(&prefix, entry.item_id, time),
        None => format!("{prefix}{}.null", entry.item_id),
    });
    Ok(Json(json!(result)))
}
