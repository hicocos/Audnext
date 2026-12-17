use super::*;
use crate::pg::catalog::{ITEM_STATUS, PAGE_VIEW, RECENT_PAGE};

const DEFAULT_SHELF_LIMIT: i64 = 10;
// The web home grid needs twelve entries after excluding its featured book.
const MAX_RECENT_LIMIT: i64 = 13;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HomeQuery {
    library_id: Option<String>,
    recent_limit: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct LibraryHome {
    library_id: Option<Uuid>,
    counts: HomeCounts,
    recently_added: Vec<Value>,
    continue_series: Vec<Value>,
}

#[derive(sqlx::FromRow, Serialize)]
struct HomeCounts {
    readable_items: i64,
    completed_items: i64,
    in_progress_items: i64,
}

#[derive(sqlx::FromRow)]
struct HomeData {
    #[sqlx(flatten)]
    counts: HomeCounts,
    recently_added: SqlJson<Vec<RecentlyAdded>>,
    continue_series: SqlJson<Vec<ContinueSeries>>,
}

#[derive(Deserialize)]
struct Card {
    item: ItemSummary,
    authors: Vec<Author>,
}

#[derive(Deserialize, Serialize)]
struct Author {
    id: Uuid,
    name: String,
}

impl Card {
    fn value(self) -> Value {
        let mut item = self.item.value();
        item["authors"] = json!(self.authors);
        item
    }
}

#[derive(Deserialize)]
struct RecentlyAdded {
    card: Card,
    first_media_version_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct ContinueSeries {
    card: Card,
    series_id: Uuid,
    series_name: String,
    series_volume: i32,
}

pub(super) async fn get_home(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<HomeQuery>, QueryRejection>,
) -> Result<Json<LibraryHome>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let library_id = optional_id(query.library_id.as_deref())?;
    let recent_limit = query.recent_limit.unwrap_or(DEFAULT_SHELF_LIMIT);
    if !(1..=MAX_RECENT_LIMIT).contains(&recent_limit) {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let statement = format!(
        "{HOME_QUERY_PREFIX} {ITEM_STATUS} WHERE i.snapshot_only OR l.item_id IS NOT NULL),
         cards_view AS NOT MATERIALIZED ({PAGE_VIEW}), {RECENT_PAGE} {HOME_QUERY_SUFFIX}"
    );
    let home: HomeData = sqlx::query_as(&statement)
        .bind(principal.user_id)
        .bind(library_id)
        .bind(recent_limit)
        .bind(DEFAULT_SHELF_LIMIT)
        .fetch_optional(&mut *conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)?;

    Ok(Json(LibraryHome {
        library_id,
        counts: home.counts,
        recently_added: home
            .recently_added
            .0
            .into_iter()
            .map(|entry| {
                let mut card = entry.card.value();
                card["first_media_version_at"] = json!(entry.first_media_version_at);
                card
            })
            .collect(),
        continue_series: home
            .continue_series
            .0
            .into_iter()
            .map(|entry| {
                let mut card = entry.card.value();
                card["series_id"] = json!(entry.series_id);
                card["series_name"] = json!(entry.series_name);
                card["series_volume"] = json!(entry.series_volume);
                card
            })
            .collect(),
    }))
}

// Compute both shelves, counts and authorization from one PostgreSQL snapshot.
// Share only exceptional version states between progress and series selection.
// Full card details use the bounded page lookup after both shelf limits.
const HOME_QUERY_PREFIX: &str = "
    WITH scope AS MATERIALIZED (
        SELECT library_id,coalesce(can_play,can_read) AS can_play
        FROM library_grants
        WHERE user_id=$1 AND can_read AND ($2::uuid IS NULL OR library_id=$2)
    ), visible AS MATERIALIZED (
        SELECT i.item_id,i.library_id,g.can_play
        FROM scope g JOIN catalog_items i USING(library_id)
        LEFT JOIN scan_locations l ON l.item_id=i.item_id
        WHERE NOT i.hidden AND (i.snapshot_only OR l.item_id IS NOT NULL)
    ), snapshot_problems AS MATERIALIZED (
        SELECT version_id,state FROM media_version_snapshot_states WHERE state<>'installed'
    ), summary AS NOT MATERIALIZED (
        SELECT i.item_id,i.version_id AS media_version_id,status.availability
        FROM catalog_items i
        LEFT JOIN snapshot_problems problem ON problem.version_id=i.version_id
        CROSS JOIN LATERAL (
            SELECT CASE WHEN i.version_id IS NOT NULL THEN coalesce(problem.state,'installed') END AS state
        ) snapshot ";

const HOME_QUERY_SUFFIX: &str = "
    , completed AS MATERIALIZED (
        SELECT v.item_id,v.library_id,v.can_play
        FROM user_completion c JOIN visible v USING(item_id)
        WHERE c.user_id=$1 AND c.completed
    ), in_progress AS MATERIALIZED (
        SELECT v.library_id,v.item_id
        FROM user_progress p JOIN visible v USING(item_id) JOIN summary s USING(item_id)
        LEFT JOIN completed c ON c.item_id=p.item_id
        WHERE p.user_id=$1 AND p.hidden_revision IS DISTINCT FROM p.revision AND p.position IS NOT NULL AND c.item_id IS NULL
          AND v.can_play AND s.availability='available'
    ), recently_added AS (
        SELECT * FROM recent_page WHERE first_media_version_at IS NOT NULL
    ), series_in_progress AS (
        SELECT DISTINCT p.library_id,a.entity_id
        FROM in_progress p JOIN item_entities a USING(item_id)
    ), finished_series AS (
        SELECT c.library_id,a.entity_id,max(a.volume) AS last_volume,
               max(p.last_confirmed_at) AS last_confirmed_at
        FROM completed c JOIN item_entities a USING(item_id)
        JOIN named_entities e USING(entity_id)
        LEFT JOIN user_progress p ON p.user_id=$1 AND p.item_id=c.item_id
        LEFT JOIN series_in_progress active
          ON active.library_id=c.library_id AND active.entity_id=a.entity_id
        WHERE c.can_play AND e.kind='series' AND a.volume IS NOT NULL AND active.entity_id IS NULL
        GROUP BY c.library_id,a.entity_id
    ), next_volumes AS (
        SELECT DISTINCT ON (f.library_id,f.entity_id)
               v.item_id,f.library_id,f.entity_id AS series_id,a.volume AS series_volume,f.last_confirmed_at
        FROM finished_series f JOIN item_entities a ON a.entity_id=f.entity_id AND a.volume>f.last_volume
        JOIN visible v ON v.item_id=a.item_id AND v.library_id=f.library_id
        JOIN summary s ON s.item_id=v.item_id
        WHERE s.availability='available'
          AND EXISTS (SELECT FROM media_tracks t WHERE t.version_id=s.media_version_id)
        ORDER BY f.library_id,f.entity_id,a.volume,v.item_id
    ), continue_series AS MATERIALIZED (
        SELECT n.*,e.name AS series_name FROM next_volumes n JOIN named_entities e ON e.entity_id=n.series_id
        ORDER BY n.last_confirmed_at DESC NULLS LAST,n.library_id,n.series_id LIMIT $4
    ), chosen AS (
        SELECT item_id FROM recently_added UNION SELECT item_id FROM continue_series
    ), authors AS (
        SELECT chosen.item_id,jsonb_agg(jsonb_build_object('id',e.entity_id,'name',e.name)
                                      ORDER BY e.name,e.entity_id) AS names
        FROM chosen JOIN item_entities a USING(item_id) JOIN named_entities e USING(entity_id)
        WHERE e.kind='authors' GROUP BY chosen.item_id
    ), cards AS MATERIALIZED (
        SELECT s.item_id,jsonb_build_object('item',to_jsonb(s),'authors',coalesce(a.names,'[]')) AS card
        FROM chosen JOIN cards_view s USING(item_id) LEFT JOIN authors a USING(item_id)
    )
    SELECT (SELECT count(*) FROM visible) AS readable_items,
           (SELECT count(*) FROM completed) AS completed_items,
           (SELECT count(*) FROM in_progress) AS in_progress_items,
           (SELECT coalesce(jsonb_agg(jsonb_build_object(
                       'card',c.card,'first_media_version_at',r.first_media_version_at)
                       ORDER BY r.first_media_version_at DESC,r.item_id),'[]')
              FROM recently_added r JOIN cards c USING(item_id)) AS recently_added,
           (SELECT coalesce(jsonb_agg(jsonb_build_object(
                       'card',c.card,'series_id',n.series_id,'series_name',n.series_name,'series_volume',n.series_volume)
                       ORDER BY n.last_confirmed_at DESC NULLS LAST,n.library_id,n.series_id),'[]')
              FROM continue_series n JOIN cards c USING(item_id)) AS continue_series
    WHERE $2 IS NULL OR EXISTS (SELECT FROM scope)";
