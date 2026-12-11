use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, Method},
    response::Response,
    routing::get,
};
use base64::{Engine as _, engine::general_purpose};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::media::progress_for_item;
use crate::http::{
    Problem,
    auth::{Api, uuid},
    media,
};
use crate::pg::{self, catalog, identity::Principal};

mod queries;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/libraries", get(libraries))
        .route("/api/libraries/{id}", get(library))
        .route("/api/libraries/{id}/items", get(items))
        .route("/api/libraries/{id}/filterdata", get(filters))
        .route("/api/libraries/{id}/search", get(search))
        .route("/api/libraries/{id}/personalized", get(personalized))
        .route("/api/libraries/{id}/authors", get(authors))
        .route("/api/libraries/{id}/narrators", get(narrators))
        .route("/api/libraries/{id}/series", get(series))
        .route(
            "/api/libraries/{id}/series/{series_id}",
            get(library_series),
        )
        .route("/api/series/{id}", get(series_by_id))
        .route("/api/items/{id}", get(item))
        .route("/api/items/{id}/cover", get(cover))
}

#[derive(sqlx::FromRow)]
pub(super) struct Library {
    pub(super) id: Uuid,
    name: String,
}

impl Library {
    fn value(&self, order: usize) -> Value {
        json!({
            "id": self.id, "name": self.name, "mediaType": "book", "icon": "books-1",
            "displayOrder": order, "folders": [], "provider": null,
            "settings": {"audiobooksOnly": true, "coverAspectRatio": 0}
        })
    }
}

pub(super) async fn libraries_for_user(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<Vec<Library>, Problem> {
    Ok(sqlx::query_as(
        "SELECT l.library_id AS id,l.name FROM libraries l
         JOIN library_grants g USING(library_id) WHERE g.user_id=$1 AND g.can_read
         ORDER BY lower(l.name),l.library_id",
    )
    .bind(user)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?)
}

async fn libraries(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    query: Result<Query<Includes>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    let libraries = libraries_for_user(&mut tx, user.user_id).await?;
    let stats = if query.has("stats") {
        Some(queries::library_stats(&mut tx, user.user_id).await?)
    } else {
        None
    };
    tx.commit().await.map_err(pg::Error::from)?;
    let libraries = libraries
        .iter()
        .enumerate()
        .map(|(index, library)| {
            let mut data = library.value(index);
            if let Some(stats) = &stats {
                data["stats"] = stats.get(&library.id).cloned().unwrap_or_else(|| {
                json!({"totalItems": 0, "totalSize": 0, "totalDuration": 0, "numAudioFiles": 0})
            });
            }
            data
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({"libraries": libraries})))
}

#[derive(Default, Deserialize)]
struct Includes {
    #[serde(default)]
    include: String,
}

impl Includes {
    fn has(&self, field: &str) -> bool {
        self.include
            .split(',')
            .any(|value| value.trim().eq_ignore_ascii_case(field))
    }
}

async fn library(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<Includes>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    let libraries = libraries_for_user(&mut tx, user.user_id).await?;
    let (index, library) = libraries
        .iter()
        .enumerate()
        .find(|(_, library)| library.id == id)
        .ok_or(Problem::Missing)?;
    let library = library.value(index);
    let response = if query.has("filterdata") {
        let data = queries::filter_data(&mut tx, user.user_id, id).await?;
        json!({"library": library, "issues": data["numIssues"], "filterdata": data, "numUserPlaylists": 0})
    } else {
        library
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

async fn filters(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let data = queries::filter_data(&mut tx, user.user_id, id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

#[derive(Default, Deserialize)]
struct PageQuery {
    #[serde(default)]
    limit: u32,
    #[serde(default)]
    page: Option<u32>,
    sort: Option<String>,
    desc: Option<String>,
    filter: Option<String>,
    minified: Option<String>,
    #[serde(flatten)]
    includes: Includes,
}

impl PageQuery {
    fn bounds(&self) -> Result<(Option<i64>, i64), Problem> {
        // ABS treats zero (including an omitted limit) as an unpaginated listing.
        let limit = (self.limit != 0).then_some(i64::from(self.limit));
        let offset = i64::from(self.limit)
            .checked_mul(i64::from(self.page.unwrap_or_default()))
            .ok_or(Problem::Invalid)?;
        Ok((limit, offset))
    }

    fn envelope(&self, results: Vec<Value>, total: i64) -> Value {
        json!({
            "results": results, "total": total, "limit": self.limit, "page": self.page.unwrap_or_default(),
            "offset": u64::from(self.limit) * u64::from(self.page.unwrap_or_default()),
            "sortBy": self.sort, "sortDesc": self.desc.as_deref() == Some("1"), "filterBy": self.filter,
            "minified": self.minified.as_deref() == Some("1"), "include": self.includes.include
        })
    }
}

struct Filter {
    group: String,
    value: Option<String>,
    entity: Option<Uuid>,
}

impl Filter {
    fn parse(filter: Option<&str>) -> Result<Self, Problem> {
        let filter = filter.unwrap_or("all");
        let (group, value) = match filter.split_once('.') {
            Some((group, encoded)) if encoded.len() <= 1_500 => {
                let bytes = general_purpose::STANDARD
                    .decode(encoded)
                    .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(encoded))
                    .map_err(|_| Problem::Invalid)?;
                let value = String::from_utf8(bytes).map_err(|_| Problem::Invalid)?;
                if !catalog::valid_text(&value, 512) {
                    return Err(Problem::Invalid);
                }
                (group, Some(value))
            }
            Some(_) => return Err(Problem::Invalid),
            None => (filter, None),
        };
        let entity = match (group, value.as_deref()) {
            ("authors" | "series", Some(value)) if value != "no-series" => Some(uuid(value)?),
            _ => None,
        };
        Ok(Self {
            group: group.to_owned(),
            value,
            entity,
        })
    }
}

async fn items(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let (limit, offset) = query.bounds()?;
    let filter = Filter::parse(query.filter.as_deref())?;
    let order = queries::book_order(query.sort.as_deref(), query.desc.as_deref() == Some("1"))?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let (total, results) = queries::book_page(
        &mut tx,
        user.user_id,
        id,
        queries::BookPage {
            limit,
            offset,
            filter: &filter,
            order: &order,
            search: None,
        },
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut envelope = query.envelope(results, total);
    envelope["mediaType"] = json!("book");
    // All results represent individual books.
    envelope["collapseseries"] = json!(false);
    Ok(Json(envelope))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default = "search_limit")]
    limit: u32,
}

fn search_limit() -> u32 {
    12
}

async fn search(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let term = query.q.trim();
    if !catalog::valid_text(term, 256) || !(1..=100).contains(&query.limit) {
        return Err(Problem::Invalid);
    }
    let term = catalog::normalized(term);
    let limit = i64::from(query.limit);
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let (_, books) = queries::book_page(
        &mut tx,
        user.user_id,
        id,
        queries::BookPage {
            limit: Some(limit),
            offset: 0,
            filter: &Filter::parse(None)?,
            order: "b.discovery_title",
            search: Some(&term),
        },
    )
    .await?;
    let mut response = queries::search_entities(&mut tx, user.user_id, id, &term, limit).await?;
    response["book"] = json!(
        books
            .into_iter()
            .map(|book| json!({"libraryItem": book}))
            .collect::<Vec<_>>()
    );
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

#[derive(Deserialize)]
struct ShelfQuery {
    #[serde(default = "shelf_limit")]
    limit: u32,
}

fn shelf_limit() -> u32 {
    10
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shelf {
    id: &'static str,
    label: &'static str,
    label_string_key: &'static str,
    #[serde(rename = "type")]
    kind: &'static str,
    entities: Vec<Value>,
    total: i64,
}

async fn personalized(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<ShelfQuery>, QueryRejection>,
) -> Result<Json<Vec<Shelf>>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    if !(1..=100).contains(&query.limit) {
        return Err(Problem::Invalid);
    }
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let mut shelves = Vec::new();
    for (shelf_id, label, key, group, order) in [
        (
            "continue-listening",
            "Continue Listening",
            "LabelContinueListening",
            "continue",
            "b.confirmed_at DESC NULLS LAST",
        ),
        (
            "recently-added",
            "Recently Added",
            "LabelRecentlyAdded",
            "all",
            "b.added_at DESC NULLS LAST",
        ),
        (
            "listen-again",
            "Listen Again",
            "LabelListenAgain",
            "finished-playable",
            "b.confirmed_at DESC NULLS LAST",
        ),
    ] {
        let filter = Filter {
            group: group.into(),
            value: None,
            entity: None,
        };
        let (total, entities) = queries::book_page(
            &mut tx,
            user.user_id,
            id,
            queries::BookPage {
                limit: Some(i64::from(query.limit)),
                offset: 0,
                filter: &filter,
                order,
                search: None,
            },
        )
        .await?;
        if total > 0 {
            shelves.push(Shelf {
                id: shelf_id,
                label,
                label_string_key: key,
                kind: "book",
                entities,
                total,
            });
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(shelves))
}

async fn authors(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    entities_page(api, user.user_id, resource_id(&id)?, "authors", query).await
}

async fn series(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    entities_page(api, user.user_id, resource_id(&id)?, "series", query).await
}

async fn entities_page(
    api: Api,
    user: Uuid,
    id: Uuid,
    kind: &str,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let authors_envelope = kind == "authors" && (query.limit == 0 || query.page.is_none());
    let (limit, offset) = if authors_envelope {
        (None, 0)
    } else {
        query.bounds()?
    };
    let order = queries::entity_order(query.sort.as_deref(), query.desc.as_deref() == Some("1"))?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user, id, false).await?;
    let (total, results) =
        queries::entity_page(&mut tx, user, id, kind, &order, limit, offset).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    if authors_envelope {
        return Ok(Json(json!({"authors": results})));
    }
    Ok(Json(query.envelope(results, total)))
}

async fn narrators(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let (_, narrators) =
        queries::entity_page(&mut tx, user.user_id, id, "narrators", "e.name", None, 0).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut narrators = narrators;
    for narrator in &mut narrators {
        let name = narrator["name"]
            .as_str()
            .expect("query returns a narrator name");
        narrator["id"] = json!(general_purpose::STANDARD.encode(name));
    }
    Ok(Json(json!({"narrators": narrators})))
}

async fn library_series(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path((library, series)): Path<(String, String)>,
    query: Result<Query<Includes>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    series_response(
        api,
        user.user_id,
        Some(resource_id(&library)?),
        resource_id(&series)?,
        query,
    )
    .await
}

async fn series_by_id(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<Includes>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    series_response(api, user.user_id, None, resource_id(&id)?, query).await
}

async fn series_response(
    api: Api,
    user: Uuid,
    library: Option<Uuid>,
    series: Uuid,
    query: Result<Query<Includes>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut result =
        queries::series_detail(&mut conn, user, library, series, query.has("progress")).await?;
    if query.has("rssfeed") {
        result["rssFeed"] = Value::Null;
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
struct ItemQuery {
    expanded: Option<String>,
    #[serde(flatten)]
    includes: Includes,
}

async fn item(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<ItemQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let expanded = query.expanded.as_deref() == Some("1");
    let mut tx = read_snapshot(&mut conn).await?;
    let mut book = book_for_user(&mut tx, user.user_id, id, expanded).await?;
    if expanded && query.includes.has("rssfeed") {
        book["rssFeed"] = Value::Null;
    }
    if expanded && query.includes.has("progress") {
        book["userMediaProgress"] = json!(progress_for_item(&mut tx, user.user_id, id).await?);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(book))
}

pub(super) async fn book_for_user(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    expanded: bool,
) -> Result<Value, Problem> {
    queries::book_detail(conn, user, item, expanded).await
}

async fn cover(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let (id, source) = media::CoverSource::lookup_current(&mut conn, user.user_id, id).await?;
    drop(conn);
    match source.respond(&api, &headers, method, id).await {
        Err(Problem::Gone) => Err(Problem::Missing),
        result => result,
    }
}

fn resource_id(raw: &str) -> Result<Uuid, Problem> {
    uuid(raw).map_err(|_| Problem::Missing)
}

async fn read_snapshot(
    conn: &mut PgConnection,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Problem> {
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    Ok(tx)
}
