use super::*;
use crate::{
    http::catalog::check_page,
    pg::catalog::{ITEM_HEALTH, PAGE_HEALTH, PAGE_VIEW},
};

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
    Recent,
    Volume,
    Approximate,
}

#[derive(sqlx::FromRow)]
struct Ranked {
    #[sqlx(flatten)]
    item: ItemSummary,
    #[sqlx(flatten)]
    order: OrderKey,
}

#[derive(sqlx::FromRow)]
struct OrderKey {
    rank: i32,
    volume: i32,
    order_key: String,
}

impl OrderKey {
    fn fingerprint(&self) -> String {
        scan::cover::path_hash(&catalog::digest(&(self.rank, self.volume, &self.order_key)))
    }
}

// The (item_id, entity_id) key makes these joins one-to-one. Keeping each
// requested ID out of nullable OR branches lets the planner start at a rare
// entity instead of testing every book in title order.
fn entity_joins(ids: &[Option<Uuid>; 3]) -> String {
    use std::fmt::Write;
    let mut joins = String::new();
    for (index, kind) in ["authors", "narrators", "series"].into_iter().enumerate() {
        if ids[index].is_some() {
            let slot = index + 1;
            write!(
                joins,
                " JOIN item_entities {kind} ON {kind}.item_id=i.item_id
                  AND {kind}.entity_id=(SELECT entity_id FROM named_entities
                      WHERE entity_id=($7::uuid[])[{slot}] AND kind='{kind}')"
            )
            .unwrap();
        }
    }
    joins
}

const FILTERS: &str = "
    JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
    WHERE NOT i.hidden AND ($2::uuid IS NULL OR i.library_id=$2)
      AND (cardinality($4::text[])=0 OR discovery_short_terms(i.discovery_document) @> $4)
      AND (cardinality($5::text[])=0 OR NOT EXISTS (
          SELECT FROM unnest($5) word WHERE strpos(i.discovery_document,word)=0))";

const EXACT: &str = "($3::text IS NULL OR i.discovery_document LIKE '%'||$3||'%')";
const APPROXIMATE: &str = "(i.discovery_document LIKE '%'||$3||'%' OR $3 <<% i.discovery_document)";

// Projected search fields start with the title. Keep the original ranking for
// rows imported with a different first field.
const RANK_TITLE: &str = "CASE WHEN i.search_fields[1]=i.title_key
    THEN split_part(i.discovery_document,E'\\n',1) ELSE discovery_text(i.title_key) END";
const LOCATION: &str = "LEFT JOIN scan_locations l ON l.item_id=i.item_id";

// Read a bounded prefix of the title index before applying selective filters.
// In a normalized document a single short term matches exactly when it occurs
// as a substring, since it cannot contain a separator.
fn title_window(order: &str, membership: &str, availability: &str) -> String {
    format!(
        r#"
    , title_window AS MATERIALIZED (
        SELECT i.item_id,i.library_id,{order} AS order_key,i.discovery_document,i.snapshot_only,i.version_id
        FROM catalog_items i
        WHERE NOT i.hidden AND ($2::uuid IS NULL OR i.library_id=$2)
          AND ($9::uuid IS NULL OR ({order},i.item_id)>($12::text COLLATE "C",$9))
        ORDER BY {order},i.item_id LIMIT ($13*4)
    ), title_page AS MATERIALIZED (
        SELECT i.item_id,0 AS rank,0 AS volume,i.order_key
        FROM title_window i
        JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
        {membership}
        WHERE (i.snapshot_only OR l.item_id IS NOT NULL) AND {availability}
          AND (cardinality($4::text[])=0 OR strpos(i.discovery_document,($4::text[])[1])>0)
        ORDER BY i.order_key,i.item_id LIMIT $13
    ), title_page_full AS MATERIALIZED (
        SELECT count(*)=$13 AS has_page FROM title_page
    )"#
    )
}

pub(super) async fn items(
    api: Api,
    headers: HeaderMap,
    mut query: ItemQuery,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    let library = optional_id(query.library_id.as_deref())?;
    let ids = [
        optional_id(query.author_id.as_deref())?,
        optional_id(query.narrator_id.as_deref())?,
        optional_id(query.series_id.as_deref())?,
    ];
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    if let Some(library) = library {
        catalog::authorized_library(&mut tx, principal.user_id, library, false).await?;
    }

    // The original literal API and ranked search share membership, cursor
    // checks and hydration, but retain their distinct text and sort rules.
    let literal = query.sort.is_none();
    if !literal {
        query.q = Some(match query.q.as_deref() {
            None => String::new(),
            Some(text) => sqlx::query_scalar("SELECT discovery_text($1)")
                .bind(text)
                .fetch_one(&mut *tx)
                .await
                .map_err(pg::Error::from)?,
        });
    }
    let phrase = query.q.as_deref().unwrap_or_default();
    let (short, mut long): (Vec<_>, Vec<_>) = if literal {
        (Vec::new(), Vec::new())
    } else {
        phrase
            .split_whitespace()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .partition(|word| word.chars().count() < 3)
    };
    if !literal && (short.len() + long.len() > 12 || phrase.chars().count() > 256) {
        return Err(Problem::InvalidFields);
    }
    let primary = if literal {
        query.q.as_deref()
    } else {
        long.iter()
            .enumerate()
            .max_by_key(|(_, word)| word.chars().count())
            .map(|(index, _)| index)
            .map(|index| long.swap_remove(index))
    };
    let approximate = matches!(query.sort, Some(Sort::Approximate))
        && (6..=32).contains(&phrase.len())
        && phrase.bytes().all(|byte| byte.is_ascii_lowercase());
    let predicate = if literal {
        catalog::literal_predicate(primary)
    } else if approximate {
        sqlx::query("SET LOCAL pg_trgm.strict_word_similarity_threshold = '0.65'")
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        APPROXIMATE
    } else {
        EXACT
    };
    let rank =
        if matches!(query.sort, Some(Sort::Relevance | Sort::Approximate)) && !phrase.is_empty() {
            let last = if approximate {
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
            "0".to_owned()
        };
    let volume = if matches!(query.sort, Some(Sort::Volume)) && ids[2].is_some() {
        "coalesce(series.volume,2147483647)"
    } else if matches!(query.sort, Some(Sort::Volume)) {
        "2147483647"
    } else {
        "0"
    };
    // Use the same first retained edition as the home shelf. A negative epoch
    // keeps the existing ascending keyset, with undated items after all dates.
    let (dates, order, boundary) = if matches!(query.sort, Some(Sort::Recent)) {
        (
            "LEFT JOIN (SELECT item_id,min(created_at) AS added_at FROM media_versions GROUP BY item_id)
             first_version ON first_version.item_id=i.item_id",
            "coalesce(-extract(epoch FROM first_version.added_at),'Infinity'::numeric)",
            "$12::text::numeric",
        )
    } else {
        let title = if literal {
            "i.title_key"
        } else {
            "i.discovery_title"
        };
        ("", title, r#"$12::text COLLATE "C""#)
    };
    // Applying a state filter requires snapshot health before LIMIT. Other
    // requests only need the scan location to establish the same membership.
    let (membership, availability) = if query.availability.is_some() {
        (ITEM_HEALTH, "status.availability=$6")
    } else if matches!(query.listening, Some(Listening::InProgress)) {
        (ITEM_HEALTH, "$6::text IS NULL")
    } else {
        (LOCATION, "$6::text IS NULL")
    };
    let extra = query.card_filters();
    let entities = entity_joins(&ids);
    let select = format!(
        "WITH summary AS NOT MATERIALIZED ({PAGE_VIEW}), ranked AS NOT MATERIALIZED (
            SELECT i.item_id, {rank} AS rank, {volume} AS volume, {order} AS order_key
            FROM catalog_items i {entities} {dates} {membership} {FILTERS} AND {predicate} AND {availability}
                AND (i.snapshot_only OR l.item_id IS NOT NULL){extra})"
    );
    // Include the lookahead row when deciding whether to skip the unrestricted
    // page. Keep its LIMIT so PostgreSQL plans the fallback for the same size.
    let (window, page_prefix, page_suffix) = if (literal || matches!(query.sort, Some(Sort::Title)))
        && extra.is_empty()
        && entities.is_empty()
        && primary.is_none()
        && short.len() <= 1
        && (short.len() == 1 || matches!(query.availability, Some(Availability::Available)))
    {
        (
            title_window(
                order,
                if query.availability.is_some() {
                    PAGE_HEALTH
                } else {
                    LOCATION
                },
                availability,
            ),
            "SELECT * FROM title_page WHERE (SELECT has_page FROM title_page_full)
             UNION ALL SELECT * FROM (",
            ") fallback WHERE NOT (SELECT has_page FROM title_page_full)",
        )
    } else {
        (String::new(), "", "")
    };
    let remaining = format!(
        "$9::uuid IS NULL OR (rank,volume,order_key,item_id)>($10::int,$11::int,{boundary},$9)"
    );
    let page_sql = format!(
        "{select}{window}, page AS MATERIALIZED (
            {page_prefix}
            SELECT * FROM ranked WHERE {remaining}
            ORDER BY rank,volume,order_key,item_id LIMIT $13
            {page_suffix}
         ) SELECT s.*,p.rank,p.volume,p.order_key::text AS order_key FROM page p JOIN summary s USING(item_id)
           ORDER BY p.rank,p.volume,p.order_key,p.item_id"
    );
    let bind = |stmt| {
        sqlx::query(stmt)
            .bind(principal.user_id)
            .bind(library)
            .bind(primary)
            .bind(&short)
            .bind(&long)
            .bind(query.availability.as_ref().map(Availability::as_str))
            .bind(ids)
            .bind(phrase)
    };
    let prefix = cursor_scope(if literal { "i1" } else { "i2" }, principal.user_id, &query);
    let anchor_sql;
    let anchor = if let Some(cursor) = &query.cursor {
        let (id, fingerprint) = if literal {
            book_cursor(&prefix, cursor)?
        } else {
            let (id, fingerprint) = cursor
                .strip_prefix(&prefix)
                .and_then(|value| value.split_once('.'))
                .ok_or(Problem::Invalid)?;
            (uuid(id)?, fingerprint.to_owned())
        };
        anchor_sql = format!(
            "{select} SELECT rank,volume,order_key::text AS order_key FROM ranked WHERE item_id=$9"
        );
        let key = bind(&anchor_sql)
            .bind(id)
            .try_map(|row| OrderKey::from_row(&row))
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Invalid)?;
        if (literal && key.order_key != fingerprint)
            || (!literal && key.fingerprint() != fingerprint)
        {
            return Err(Problem::Invalid);
        }
        Some((id, key))
    } else {
        None
    };
    let bind_page = |sql| {
        bind(sql)
            .bind(anchor.as_ref().map(|(id, _)| *id))
            .bind(anchor.as_ref().map(|(_, key)| key.rank))
            .bind(anchor.as_ref().map(|(_, key)| key.volume))
            .bind(anchor.as_ref().map(|(_, key)| key.order_key.as_str()))
    };
    let rows = bind_page(&page_sql)
        .bind((query.limit + 1) as i64)
        .try_map(|row| Ranked::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |row| {
        if literal {
            format!("{prefix}{}.{}", row.item.item_id, row.item.title)
        } else {
            format!("{prefix}{}.{}", row.item.item_id, row.order.fingerprint())
        }
    });
    let summaries = Page {
        items: result.items.into_iter().map(|row| row.item).collect(),
        next_cursor: result.next_cursor,
    };
    let response = item_page(&mut tx, principal.user_id, query.cards, ids[2], summaries).await?;
    let count =
        format!("{select} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) FROM ranked");
    let response = response
        .numbered(
            query.include_total,
            query.limit,
            anchor.is_none(),
            bind_page(&count)
                .try_map(|row| <(i64, i64)>::from_row(&row))
                .fetch_one(&mut *tx),
        )
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntityQuery {
    kind: EntityKind,
    q: Option<String>,
    library_id: Option<String>,
    availability: Option<Availability>,
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<String>,
    #[serde(default)]
    include_total: bool,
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

// Sort names before looking up links, then stop as soon as the page (including
// the lookahead row) is full. Unfiltered counts need no snapshot state.
const ENTITY_PAGE: &str = r#"
    SELECT e.entity_id,e.name,b.item_count
    FROM (SELECT * FROM candidates ORDER BY name COLLATE "C",entity_id OFFSET 0) e
    CROSS JOIN LATERAL (
        SELECT count(*) AS item_count
        FROM item_entities a JOIN eligible USING(item_id) WHERE a.entity_id=e.entity_id
    ) b
    WHERE b.item_count>0 ORDER BY e.name COLLATE "C",e.entity_id LIMIT $4"#;

async fn entities(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<EntityQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    check_page(query.limit, query.cursor.as_deref())?;
    let term = query.q.as_deref().map(str::trim);
    if term.is_some_and(|q| !catalog::valid_text(q, 128)) {
        return Err(Problem::Invalid);
    }
    let library = optional_id(query.library_id.as_deref())?;
    let availability = query.availability.as_ref().map(Availability::as_str);
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    if let Some(library) = library {
        catalog::authorized_library(&mut tx, principal.user_id, library, false).await?;
    }
    let prefix = if let Some(q) = term {
        cursor_scope(
            "e3",
            principal.user_id,
            (query.kind, library, availability, q),
        )
    } else if library.is_none() && availability.is_none() {
        cursor_scope("e1", principal.user_id, query.kind)
    } else {
        cursor_scope("e2", principal.user_id, (query.kind, library, availability))
    };
    let after = query
        .cursor
        .as_deref()
        .map(|cursor| uuid(cursor.strip_prefix(&prefix).unwrap_or_default()))
        .transpose()?;
    let (membership, state, counts) = if availability.is_some() {
        (
            ITEM_HEALTH,
            "status.availability=$6",
            include_str!("../../../queries/entity_availability.sql"),
        )
    } else {
        (LOCATION, "$6::text IS NULL", ENTITY_PAGE)
    };
    // A cursor whose anchor is no longer visible must still yield an empty
    // page. Reapply the same name, library and state filters to the anchor.
    let select = format!(
        r#"WITH eligible AS NOT MATERIALIZED (
            SELECT i.item_id FROM catalog_items i JOIN library_grants g USING(library_id)
            {membership}
            WHERE g.user_id=$1 AND g.can_read AND NOT i.hidden
              AND (i.snapshot_only OR l.item_id IS NOT NULL)
              AND ($5::uuid IS NULL OR i.library_id=$5) AND {state}
        ), names AS NOT MATERIALIZED (
            SELECT entity_id,name FROM named_entities
            WHERE kind=$2 AND ($7::text IS NULL OR strpos(lower(name),lower($7))>0)
        )"#
    );
    let remaining = r#"$3::uuid IS NULL OR (n.name COLLATE "C",n.entity_id) > (
                SELECT e.name COLLATE "C",e.entity_id FROM names e WHERE e.entity_id=$3
                AND EXISTS (SELECT FROM item_entities a JOIN eligible USING(item_id)
                            WHERE a.entity_id=e.entity_id)
            )"#;
    let statement = format!(
        r#"SELECT p.entity_id,p.name,p.item_count,v.avatar_id,v.image_url FROM (
        {select}, candidates AS NOT MATERIALIZED (
            SELECT * FROM names n WHERE {remaining}
        ) {counts}
        ) p LEFT JOIN entity_avatars v USING(entity_id)
        ORDER BY p.name COLLATE "C",p.entity_id"#
    );
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(query.kind.as_str())
            .bind(after)
            .bind((query.limit + 1) as i64)
            .bind(library)
            .bind(availability)
            .bind(term)
    };
    let page_query = bind(&statement);
    let page_query = if let Some(status) = query.availability {
        let window = match status {
            Availability::Available if library.is_some() => 4 * (query.limit + 1),
            Availability::Available => 2 * (query.limit + 1),
            _ => 0,
        };
        page_query.bind(window as i64)
    } else {
        page_query
    };
    #[derive(FromRow, Serialize)]
    struct Entity {
        entity_id: Uuid,
        name: String,
        item_count: i64,
        #[serde(skip)]
        avatar_id: Option<Uuid>,
        #[serde(skip)]
        image_url: Option<String>,
    }
    let rows = page_query
        .try_map(|row| Entity::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |row| {
        format!("{prefix}{}", row.entity_id)
    });
    let response = Page {
        items: result
            .items
            .into_iter()
            .map(|row| {
                let mut item = json!(row);
                if let Some(id) = row.avatar_id {
                    item["avatar"] = json!({"avatar_id":id, "url":row.image_url});
                }
                item
            })
            .collect(),
        next_cursor: result.next_cursor,
    };
    // Count each matching name once, regardless of its number of books or avatars.
    let count = format!(
        "{select} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining}))
         FROM names n WHERE EXISTS (SELECT FROM item_entities a JOIN eligible USING(item_id)
                                    WHERE a.entity_id=n.entity_id)"
    );
    let response = response
        .numbered(
            query.include_total,
            query.limit,
            after.is_none(),
            bind(&count)
                .try_map(|row| <(i64, i64)>::from_row(&row))
                .fetch_one(&mut *tx),
        )
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

const RECENT_LIMIT: usize = 20;

#[derive(Deserialize)]
struct RecentQuery {
    #[serde(default)]
    preview: bool,
    library_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
    #[serde(default)]
    include_total: bool,
}

#[derive(sqlx::FromRow, Serialize)]
struct RecentEntry {
    item_id: Uuid,
    title: String,
    position: SqlJson<Value>,
    revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<SqlJson<Value>>,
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
    let paginated =
        query.include_total || library.is_some() || query.limit.is_some() || cursor.is_some();
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    if let Some(library) = library {
        catalog::authorized_library(&mut tx, principal.user_id, library, false).await?;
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
    let matches = "FROM user_progress p
         JOIN summary s USING(item_id)
         JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=p.user_id AND g.can_read AND coalesce(g.can_play,g.can_read)
         LEFT JOIN user_completion c ON c.user_id=p.user_id AND c.item_id=p.item_id
         WHERE p.user_id=$1 AND p.hidden_revision IS DISTINCT FROM p.revision AND s.availability='available' AND p.position IS NOT NULL
           AND NOT coalesce(c.completed,false)
           AND ($2::uuid IS NULL OR s.library_id=$2)";
    let remaining = "$3::uuid IS NULL
                OR ($4::timestamptz IS NOT NULL AND (p.last_confirmed_at<$4 OR p.last_confirmed_at IS NULL))
                OR (p.last_confirmed_at IS NOT DISTINCT FROM $4 AND p.item_id>$3)";
    let statement = format!(
        "WITH summary AS ({ITEM_VIEW} AND NOT i.hidden)
         SELECT s.item_id,s.title,p.position,p.revision,p.last_confirmed_at,
           CASE WHEN $6 THEN {LIST_PREVIEW} || jsonb_build_object(
             'version_matches',coalesce(p.position->>'media_version_id'=s.media_version_id::text,false)) END AS preview
         {matches} AND ({remaining})
         ORDER BY p.last_confirmed_at DESC NULLS LAST,p.item_id LIMIT $5"
    );
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(library)
            .bind(after.map(|(id, _)| id))
            .bind(after.and_then(|(_, time)| time))
    };
    let rows = bind(&statement)
        .bind((limit + usize::from(paginated)) as i64)
        .bind(query.preview)
        .try_map(|row| RecentEntry::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if !paginated {
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok(Json(json!({"items": rows})));
    }
    let result = page(rows, limit, |entry| match entry.last_confirmed_at {
        Some(time) => encode_time_cursor(&prefix, entry.item_id, time),
        None => format!("{prefix}{}.null", entry.item_id),
    });
    let count = format!(
        "WITH summary AS ({ITEM_VIEW} AND NOT i.hidden)
         SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) {matches}"
    );
    let result = result
        .numbered(
            query.include_total,
            limit,
            after.is_none(),
            bind(&count)
                .try_map(|row| <(i64, i64)>::from_row(&row))
                .fetch_one(&mut *tx),
        )
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!(result)))
}
