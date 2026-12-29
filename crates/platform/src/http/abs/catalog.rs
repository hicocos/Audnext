use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, Method},
    response::Response,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{detail::Detail, media::progress_for_item};
use crate::http::{
    Problem,
    auth::{Api, uuid},
    media,
};
use crate::pg::{self, catalog, identity::Principal};

mod queries;
pub(super) use queries::{book_details, cards};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/libraries", get(libraries))
        .route("/api/libraries/{id}", get(library))
        .route("/api/libraries/{id}/items", get(items))
        .route("/api/libraries/{id}/stats", get(stats))
        .route("/api/items/batch/get", post(batch_get))
        .route("/api/libraries/{id}/filterdata", get(filters))
        .route("/api/libraries/{id}/search", get(search))
        .route("/api/libraries/{id}/personalized", get(personalized))
        .route("/api/libraries/{id}/authors", get(authors))
        .route("/api/authors/{id}", get(author))
        .route("/api/authors/{id}/image", get(author_image))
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
            "displayOrder": order, "folders": [], "provider": "local",
            "lastScan": null, "lastScanVersion": null, "createdAt": 0, "lastUpdate": 0,
            "settings": {
                "audiobooksOnly": true, "coverAspectRatio": 0,
                "disableWatcher": false, "autoScanCronExpression": null,
                "skipMatchingMediaWithAsin": false, "skipMatchingMediaWithIsbn": false,
                "hideSingleBookSeries": false, "onlyShowLaterBooksInContinueSeries": false,
                "epubsAllowScriptedContent": false, "metadataPrecedence": [],
                "markAsFinishedPercentComplete": null, "markAsFinishedTimeRemaining": 0
            }
        })
    }
}

#[test]
fn library_includes_ios_reader_settings() {
    let library = Library {
        id: Uuid::new_v4(),
        name: "Books".into(),
    }
    .value(0);
    assert!(library["provider"].is_string());
    for key in [
        "skipMatchingMediaWithAsin",
        "skipMatchingMediaWithIsbn",
        "disableWatcher",
        "audiobooksOnly",
        "hideSingleBookSeries",
    ] {
        assert!(library["settings"][key].is_boolean(), "{key}");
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let libraries = libraries_for_user(&mut tx, user.user_id).await?;
    let (index, library) = libraries
        .iter()
        .enumerate()
        .find(|(_, library)| library.id == id)
        .ok_or(Problem::Missing)?;
    let library = library.value(index);
    let response = if query.has("filterdata") {
        let data = queries::filter_data(&mut tx, user.user_id, id).await?;
        let playlists = super::playlists::count(&mut tx, user.user_id, id).await?;
        json!({"library": library, "issues": data["numIssues"], "filterdata": data, "numUserPlaylists": playlists})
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let data = queries::filter_data(&mut tx, user.user_id, id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

#[derive(Default, Deserialize)]
pub(super) struct PageQuery {
    #[serde(default)]
    pub(super) limit: u32,
    #[serde(default)]
    pub(super) page: Option<u32>,
    sort: Option<String>,
    desc: Option<String>,
    filter: Option<String>,
    minified: Option<String>,
    collapseseries: Option<String>,
    #[serde(flatten)]
    includes: Includes,
}

impl PageQuery {
    pub(super) fn bounds(&self) -> Result<(Option<i64>, i64), Problem> {
        // ABS treats zero (including an omitted limit) as an unpaginated listing.
        let limit = (self.limit != 0).then_some(i64::from(self.limit));
        let offset = i64::from(self.limit)
            .checked_mul(i64::from(self.page.unwrap_or_default()))
            .ok_or(Problem::Invalid)?;
        Ok((limit, offset))
    }

    pub(super) fn includes_feed(&self) -> bool {
        self.includes.has("rssfeed")
    }
    pub(super) fn envelope(&self, results: Vec<Value>, total: i64) -> Value {
        let mut envelope = json!({
            "total": total, "limit": self.limit, "page": self.page.unwrap_or_default(),
            "offset": u64::from(self.limit) * u64::from(self.page.unwrap_or_default()),
            "sortBy": self.sort, "sortDesc": self.desc.as_deref() == Some("1"), "filterBy": self.filter,
            "minified": self.minified.as_deref() == Some("1"), "include": self.includes.include
        });
        envelope["results"] = Value::Array(results);
        envelope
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let collapse = query.collapseseries.as_deref() == Some("1");
    let (total, mut results) = queries::book_page(
        &mut tx,
        user.user_id,
        id,
        queries::BookPage {
            limit,
            offset,
            collapse,
            filter: &filter,
            order: &order,
        },
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    if query.includes.has("rssfeed") {
        for item in &mut results {
            item["rssFeed"] = Value::Null;
        }
    }
    let mut envelope = query.envelope(results, total);
    envelope["mediaType"] = json!("book");
    envelope["collapseseries"] = json!(collapse);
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let response = queries::search(&mut tx, user.user_id, id, &term, limit).await?;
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let mut pages = queries::shelves(&mut tx, user.user_id, id, i64::from(query.limit)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut shelves = Vec::new();
    for (id, label, label_string_key) in [
        (
            "continue-listening",
            "Continue Listening",
            "LabelContinueListening",
        ),
        ("continue-series", "Continue Series", "LabelContinueSeries"),
        ("recently-added", "Recently Added", "LabelRecentlyAdded"),
        ("recent-series", "Recent Series", "LabelRecentSeries"),
        ("discover", "Discover", "LabelDiscover"),
        ("listen-again", "Listen Again", "LabelListenAgain"),
        ("newest-authors", "Newest Authors", "LabelNewestAuthors"),
    ] {
        if let Some((total, entities)) = pages.remove(id) {
            shelves.push(Shelf {
                id,
                label,
                label_string_key,
                kind: match id {
                    "recent-series" => "series",
                    "newest-authors" => "authors",
                    _ => "book",
                },
                entities,
                total,
            });
        }
    }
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthorQuery {
    library_id: Option<Uuid>,
    #[serde(flatten)]
    includes: Includes,
}

async fn author(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<AuthorQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let result = queries::author_detail(
        &mut conn,
        user.user_id,
        id,
        query.library_id,
        query.includes.has("items"),
        query.includes.has("series"),
    )
    .await?;
    Ok(Json(result))
}

async fn author_image(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    // Never redirect an authenticated player to an external avatar URL.
    let jpeg = sqlx::query_scalar(
        "SELECT p.jpeg FROM entity_avatars p JOIN named_entities e USING(entity_id)
         WHERE e.kind='authors' AND p.entity_id=$2 AND p.jpeg IS NOT NULL AND EXISTS (
            SELECT FROM item_entities a JOIN catalog_items i USING(item_id)
            JOIN library_grants g USING(library_id)
            WHERE a.entity_id=p.entity_id AND g.user_id=$1 AND g.can_read AND NOT i.hidden
         )",
    )
    .bind(user.user_id)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    Ok(crate::http::accounts::jpeg_response(jpeg))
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user, id, false).await?;
    let filter = Filter::parse(query.filter.as_deref())?;
    let (total, mut results) = queries::entity_page(
        &mut tx,
        user,
        id,
        queries::EntityPage {
            kind,
            order: &order,
            limit,
            offset,
            filter: Some(&filter),
            recent: false,
        },
    )
    .await?;
    if query.includes_feed() && kind == "series" {
        for row in &mut results {
            row["rssFeed"] = Value::Null;
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    if authors_envelope {
        let mut envelope = json!({});
        envelope["authors"] = Value::Array(results);
        return Ok(Json(envelope));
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
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let (_, narrators) = queries::entity_page(
        &mut tx,
        user.user_id,
        id,
        queries::EntityPage {
            kind: "narrators",
            order: "e.name",
            limit: None,
            offset: 0,
            filter: None,
            recent: false,
        },
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut narrators = narrators;
    for narrator in &mut narrators {
        let name = narrator["name"]
            .as_str()
            .expect("query returns a narrator name");
        narrator["id"] = json!(general_purpose::STANDARD.encode(name));
    }
    let mut envelope = json!({});
    envelope["narrators"] = Value::Array(narrators);
    Ok(Json(envelope))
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
) -> Result<Json<Detail>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let expanded = query.expanded.as_deref() == Some("1");
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let mut book = book_for_user(&mut tx, user.user_id, id, expanded, None).await?;
    if expanded && query.includes.has("rssfeed") {
        book.fields["rssFeed"] = Value::Null;
    }
    if expanded && query.includes.has("progress") {
        book.fields["userMediaProgress"] =
            json!(progress_for_item(&mut tx, user.user_id, id).await?);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(book))
}

pub(super) async fn book_for_user(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    expanded: bool,
    layout: Option<&pg::playback::Timeline>,
) -> Result<Detail, Problem> {
    book_details(conn, user, &[item], expanded, layout)
        .await?
        .remove(&item)
        .ok_or(Problem::Missing)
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

pub(super) fn resource_id(raw: &str) -> Result<Uuid, Problem> {
    uuid(raw).map_err(|_| Problem::Missing)
}

async fn stats(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Problem> {
    let library = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, library, false).await?;
    let result = queries::stats(&mut tx, user.user_id, library).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchGet {
    library_item_ids: Vec<Uuid>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Books {
    library_items: Vec<Detail>,
}

async fn batch_get(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    request: axum::extract::Request,
) -> Result<Response, Problem> {
    let BatchGet {
        mut library_item_ids,
    } = crate::http::input::typed_input(request).await?;
    if library_item_ids.is_empty() {
        return Err(Problem::Invalid);
    }
    let mut seen = std::collections::BTreeSet::new();
    library_item_ids.retain(|id| seen.insert(*id));
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let mut items = book_details(&mut tx, user.user_id, &library_item_ids, true, None).await?;
    if items.len() != library_item_ids.len() {
        return Err(Problem::Missing);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    let library_items = library_item_ids
        .iter()
        .filter_map(|id| items.remove(id))
        .collect();
    Ok(super::playlists::reply(Books { library_items }))
}
