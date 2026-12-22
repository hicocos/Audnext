//! A playlist belongs to one reader and one library. Native favorites and
//! mixed-library collections have no equivalent in the ABS book protocol.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufWriter, Write},
    sync::Arc,
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Extension, Path, Query, Request, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{
    catalog::{PageQuery, book_details, resource_id},
    detail::Detail,
};
use crate::{
    http::{Problem, auth::Api, books::present, input::typed_input},
    pg::{self, catalog, identity::Principal},
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/libraries/{library}/collections", get(collections))
        .route("/api/collections", get(collections))
        .route("/api/collections/{id}", get(collections))
        .route("/api/playlists/collection/{id}", post(from_collection))
        .route("/api/libraries/{id}/playlists", get(library))
        .route("/api/playlists", get(all).post(create))
        .route("/api/playlists/{id}", get(one).patch(update).delete(remove))
        .route("/api/playlists/{id}/item", post(add_item))
        .route("/api/playlists/{id}/item/{item}", delete(remove_item))
        .route("/api/playlists/{id}/batch/add", post(add_batch))
        .route("/api/playlists/{id}/batch/remove", post(remove_batch))
}

#[derive(sqlx::FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
struct Playlist {
    id: Uuid,
    user_id: Uuid,
    library_id: Uuid,
    name: String,
    description: Option<String>,
    created_at: i64,
    last_update: i64,
    #[serde(skip)]
    item_ids: Vec<Uuid>,
    #[sqlx(skip)]
    items: Vec<Entry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    library_item_id: Uuid,
    library_item: Arc<Detail>,
}

// Infer the library of existing named collections from the entire ordered
// membership, never from just the subset that happens to be visible today.
const SCOPE: &str = "
    FROM user_collections c
    LEFT JOIN catalog_items first_book ON first_book.item_id=c.item_ids[1]
    JOIN library_grants g ON g.user_id=c.user_id AND g.can_read
        AND g.library_id=coalesce(first_book.library_id,c.playlist_library_id)
    WHERE c.user_id=$1 AND c.name IS NOT NULL AND c.track_ids IS NULL
      AND ($2::uuid IS NULL OR g.library_id=$2)
      AND NOT EXISTS (
        SELECT FROM unnest(c.item_ids) AS member(id) LEFT JOIN catalog_items i ON i.item_id=member.id
        WHERE i.library_id IS DISTINCT FROM g.library_id
      )";

pub(super) async fn count(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
) -> Result<i64, Problem> {
    Ok(sqlx::query_scalar(&format!("SELECT count(*) {SCOPE}"))
        .bind(user)
        .bind(library)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?)
}

async fn select(
    conn: &mut PgConnection,
    user: Uuid,
    library: Option<Uuid>,
    id: Option<Uuid>,
    bounds: (Option<i64>, i64),
) -> Result<Vec<Playlist>, Problem> {
    let sql = format!(
        "SELECT c.collection_id AS id,c.user_id,g.library_id,c.name,c.description,c.item_ids,
               floor(extract(epoch from c.created_at)*1000)::bigint AS created_at,
               floor(extract(epoch from c.updated_at)*1000)::bigint AS last_update
         {SCOPE} AND ($3::uuid IS NULL OR c.collection_id=$3)
         ORDER BY lower(c.name),c.collection_id LIMIT $4 OFFSET $5"
    );
    Ok(sqlx::query_as(&sql)
        .bind(user)
        .bind(library)
        .bind(id)
        .bind(bounds.0)
        .bind(bounds.1)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?)
}

async fn find(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<Playlist, Problem> {
    select(conn, user, None, Some(id), (None, 0))
        .await?
        .pop()
        .ok_or(Problem::Missing)
}

async fn expand(
    conn: &mut PgConnection,
    user: Uuid,
    lists: &mut [Playlist],
) -> Result<(), Problem> {
    // Resolve each visible book once even if it occurs on multiple lists.
    let ids = lists
        .iter()
        .flat_map(|l| l.item_ids.iter().copied())
        .collect::<BTreeSet<_>>();
    let ids = Vec::from_iter(ids);
    let books = book_details(conn, user, &ids, true, None)
        .await?
        .into_iter()
        .map(|(id, book)| (id, Arc::new(book)))
        .collect::<BTreeMap<_, _>>();
    for list in lists {
        list.items = list
            .item_ids
            .iter()
            .filter_map(|id| {
                let book = books.get(id)?;
                Some(Entry {
                    library_item_id: *id,
                    library_item: book.clone(),
                })
            })
            .collect();
    }
    Ok(())
}

// ABS playlist entries contain full timelines. A single list can expand to
// hundreds of MB, especially when the same book appears on several lists.
// Keep only a small queue of serialized bytes; dropping the HTTP body closes
// the receiver and stops serialization. No SQL connection is held here.
pub(super) fn reply(payload: impl Serialize + Send + 'static) -> Response {
    use tokio::sync::mpsc;
    struct Output(mpsc::Sender<io::Result<Bytes>>);
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .blocking_send(Ok(Bytes::copy_from_slice(bytes)))
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (tx, rx) = mpsc::channel(2);
    tokio::task::spawn_blocking(move || {
        let mut out = BufWriter::with_capacity(64 * 1024, Output(tx));
        let result = serde_json::to_writer(&mut out, &payload)
            .map_err(io::Error::other)
            .and_then(|_| out.flush());
        if let Err(error) = result {
            let _ = out.get_ref().0.blocking_send(Err(error));
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    });
    (
        [(header::CONTENT_TYPE, "application/json")],
        Body::from_stream(stream),
    )
        .into_response()
}

#[derive(Serialize)]
struct UserLists {
    playlists: Vec<Playlist>,
}

async fn all(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
) -> Result<Response, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let mut playlists = select(&mut tx, user.user_id, None, None, (None, 0)).await?;
    expand(&mut tx, user.user_id, &mut playlists).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(UserLists { playlists }))
}

#[derive(Serialize)]
struct LibraryLists {
    results: Vec<Playlist>,
    total: i64,
    limit: u32,
    page: u32,
}

async fn library(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Response, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let bounds = query.bounds()?;
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    catalog::authorized_library(&mut tx, user.user_id, id, false).await?;
    let total = count(&mut tx, user.user_id, id).await?;
    let mut results = select(&mut tx, user.user_id, Some(id), None, bounds).await?;
    expand(&mut tx, user.user_id, &mut results).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(LibraryLists {
        results,
        total,
        limit: query.limit,
        page: query.page.unwrap_or_default(),
    }))
}

async fn one(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let mut list = find(&mut tx, user.user_id, resource_id(&id)?).await?;
    expand(&mut tx, user.user_id, std::slice::from_mut(&mut list)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(list))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    library_item_id: Uuid,
    episode_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Edit {
    library_id: Option<Uuid>,
    user_id: Option<Uuid>,
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    description: Option<Option<String>>,
    items: Option<Vec<Member>>,
}

impl Edit {
    fn validate(&mut self) -> Result<(), Problem> {
        if let Some(name) = self.name.as_mut() {
            *name = name.trim().to_owned();
            if !catalog::valid_text(name, 100) || name.contains(['<', '>']) {
                return Err(Problem::Invalid);
            }
        }
        if let Some(description) = self.description.as_mut() {
            if description.as_deref() == Some("") {
                *description = None;
            }
            if description
                .as_deref()
                .is_some_and(|s| !catalog::valid_text(s, 2048))
            {
                return Err(Problem::Invalid);
            }
        }
        Ok(())
    }
}

fn members(entries: Vec<Member>) -> Result<Vec<Uuid>, Problem> {
    let mut seen = BTreeSet::new();
    entries
        .into_iter()
        .map(|entry| {
            if entry.episode_id.as_deref().is_some_and(|v| !v.is_empty())
                || !seen.insert(entry.library_item_id)
            {
                return Err(Problem::Invalid);
            }
            Ok(entry.library_item_id)
        })
        .collect()
}

async fn visible(
    conn: &mut PgConnection,
    library: Uuid,
    ids: &[Uuid],
) -> Result<BTreeSet<Uuid>, Problem> {
    Ok(sqlx::query_scalar(
        "SELECT item_id FROM catalog_items WHERE library_id=$1 AND item_id=ANY($2) AND NOT hidden
         ORDER BY item_id FOR SHARE",
    )
    .bind(library)
    .bind(ids)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?
    .into_iter()
    .collect())
}

async fn create(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let mut edit: Edit = typed_input(request).await?;
    edit.validate()?;
    let name = edit.name.ok_or(Problem::Invalid)?;
    let library = edit.library_id.ok_or(Problem::Invalid)?;
    let items = members(edit.items.unwrap_or_default())?;
    if edit.user_id.is_some_and(|id| id != user.user_id) {
        return Err(Problem::Invalid);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &user).await?;
    catalog::authorized_library(&mut tx, user.user_id, library, false).await?;
    if visible(&mut tx, library, &items).await?.len() != items.len() {
        return Err(Problem::Invalid);
    }
    let list = insert(
        &mut tx,
        user.user_id,
        library,
        name,
        edit.description.flatten(),
        items,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(list))
}

async fn insert(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    name: String,
    description: Option<String>,
    items: Vec<Uuid>,
) -> Result<Playlist, Problem> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_collections(user_id,collection_id,name,item_ids,revision,playlist_library_id,description)
         VALUES($1,$2,$3,$4,1,$5,$6)",
    ).bind(user).bind(id).bind(name).bind(&items).bind(library).bind(description)
        .execute(&mut *conn).await.map_err(pg::Error::from)?;
    let mut list = find(conn, user, id).await?;
    expand(conn, user, std::slice::from_mut(&mut list)).await?;
    Ok(list)
}

enum Change {
    Edit(Edit),
    Add { items: Vec<Uuid>, batch: bool },
    Remove { items: Vec<Uuid>, batch: bool },
}

async fn update(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let mut edit: Edit = typed_input(request).await?;
    if edit.user_id.is_some() || edit.library_id.is_some() {
        return Err(Problem::Invalid);
    }
    edit.validate()?;
    change(api, user, resource_id(&id)?, headers, Change::Edit(edit)).await
}

async fn add_item(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let items = members(vec![typed_input(request).await?])?;
    change(
        api,
        user,
        resource_id(&id)?,
        headers,
        Change::Add {
            items,
            batch: false,
        },
    )
    .await
}

async fn remove_item(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path((id, item)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, Problem> {
    change(
        api,
        user,
        resource_id(&id)?,
        headers,
        Change::Remove {
            items: vec![resource_id(&item)?],
            batch: false,
        },
    )
    .await
}

#[derive(Deserialize)]
struct Batch {
    items: Vec<Member>,
}

async fn add_batch(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let batch: Batch = typed_input(request).await?;
    change(
        api,
        user,
        resource_id(&id)?,
        headers,
        Change::Add {
            items: members(batch.items)?,
            batch: true,
        },
    )
    .await
}

async fn remove_batch(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let batch: Batch = typed_input(request).await?;
    change(
        api,
        user,
        resource_id(&id)?,
        headers,
        Change::Remove {
            items: members(batch.items)?,
            batch: true,
        },
    )
    .await
}

async fn change(
    api: Api,
    user: Principal,
    id: Uuid,
    headers: HeaderMap,
    change: Change,
) -> Result<Response, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    // Native collection edits take the same user lock and check revision.
    api.lock_write(&mut tx, &headers, &user).await?;
    let mut list = find(&mut tx, user.user_id, id).await?;
    let mut remove_empty = false;
    match change {
        Change::Edit(edit) => {
            if let Some(name) = edit.name {
                list.name = name;
            }
            if let Some(description) = edit.description {
                list.description = description;
            }
            if let Some(items) = edit.items.filter(|items| !items.is_empty()) {
                let order = members(items)?;
                let current = visible(&mut tx, list.library_id, &list.item_ids).await?;
                if order.len() != current.len() || order.iter().any(|id| !current.contains(id)) {
                    return Err(Problem::Invalid);
                }
                // A reorder applies only to visible slots. Keep hidden books
                // where they were if a reader later regains access.
                for (slot, new) in list
                    .item_ids
                    .iter_mut()
                    .filter(|id| current.contains(id))
                    .zip(order)
                {
                    *slot = new;
                }
            }
        }
        Change::Add { items, batch } => {
            if items.is_empty()
                || visible(&mut tx, list.library_id, &items).await?.len() != items.len()
            {
                return Err(Problem::Invalid);
            }
            let current = list.item_ids.iter().copied().collect::<BTreeSet<_>>();
            if !batch && current.contains(&items[0]) {
                return Err(Problem::Invalid);
            }
            list.item_ids
                .extend(items.into_iter().filter(|id| !current.contains(id)));
        }
        Change::Remove { items, batch } => {
            if items.is_empty() {
                return Err(Problem::Invalid);
            }
            let remove = visible(&mut tx, list.library_id, &items).await?;
            let before = list.item_ids.len();
            list.item_ids.retain(|id| !remove.contains(id));
            if !batch && before == list.item_ids.len() {
                return Err(Problem::Missing);
            }
            remove_empty = before != 0 && list.item_ids.is_empty();
        }
    }
    if remove_empty {
        // ABS removes the playlist when the final member is removed, but
        // returns the now-empty representation to the caller.
        delete_row(&mut tx, user.user_id, id).await?;
    } else {
        let stamp = sqlx::query_scalar(
            "UPDATE user_collections SET name=$3, description=$4, item_ids=$5, revision=revision+1
             WHERE user_id=$1 AND collection_id=$2
             AND (name,description,item_ids) IS DISTINCT FROM ($3,$4,$5)
             RETURNING floor(extract(epoch from updated_at)*1000)::bigint",
        )
        .bind(user.user_id)
        .bind(id)
        .bind(&list.name)
        .bind(&list.description)
        .bind(&list.item_ids)
        .fetch_optional(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if let Some(stamp) = stamp {
            list.last_update = stamp;
        }
        expand(&mut tx, user.user_id, std::slice::from_mut(&mut list)).await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(list))
}

async fn delete_row(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<(), Problem> {
    sqlx::query(
        "DELETE FROM user_collections WHERE user_id=$1 AND collection_id=$2 AND name IS NOT NULL",
    )
    .bind(user)
    .bind(id)
    .execute(conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(())
}

async fn remove(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &user).await?;
    find(&mut tx, user.user_id, id).await?;
    delete_row(&mut tx, user.user_id, id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}

// ABS collections are readable by ordinary readers but editing shared catalog
// data is not an ABS reader capability. Expose only the current reader's
// named, single-library lists and never another user's list or favorites.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Collection {
    id: Uuid,
    library_id: Uuid,
    name: String,
    description: Option<String>,
    created_at: i64,
    last_update: i64,
    books: Vec<Arc<Detail>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rss_feed: Option<()>,
}

impl Collection {
    fn from_list(list: Playlist, feed: bool) -> Self {
        Self {
            id: list.id,
            library_id: list.library_id,
            name: list.name,
            description: list.description,
            created_at: list.created_at,
            last_update: list.last_update,
            books: list
                .items
                .into_iter()
                .map(|entry| entry.library_item)
                .collect(),
            rss_feed: feed.then_some(()),
        }
    }
}

#[derive(Serialize)]
struct Collections {
    collections: Vec<Collection>,
}

#[derive(Serialize)]
struct CollectionPage {
    #[serde(flatten)]
    page: serde_json::Value,
    results: Vec<Collection>,
}

async fn collections(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(path): Path<BTreeMap<String, String>>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Response, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let lib = path.get("library").map(|v| resource_id(v)).transpose()?;
    let id = path.get("id").map(|v| resource_id(v)).transpose()?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let (bounds, total) = if let Some(library) = lib {
        catalog::authorized_library(&mut tx, user.user_id, library, false).await?;
        (
            query.bounds()?,
            count(&mut tx, user.user_id, library).await?,
        )
    } else {
        ((None, 0), 0)
    };
    let mut lists = select(&mut tx, user.user_id, lib, id, bounds).await?;
    expand(&mut tx, user.user_id, &mut lists).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut collections = lists
        .into_iter()
        .map(|l| Collection::from_list(l, query.includes_feed()))
        .collect::<Vec<_>>();
    if id.is_some() {
        return Ok(reply(collections.pop().ok_or(Problem::Missing)?));
    }
    if lib.is_none() {
        return Ok(reply(Collections { collections }));
    }
    let mut page = query.envelope(vec![], total);
    page.as_object_mut().unwrap().remove("results");
    Ok(reply(CollectionPage {
        page,
        results: collections,
    }))
}

async fn from_collection(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Problem> {
    let source = resource_id(&id)?;
    let user = principal.user_id;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let mut list = find(&mut tx, user, source).await?;
    let allowed = visible(&mut tx, list.library_id, &list.item_ids).await?;
    list.item_ids.retain(|id| allowed.contains(id));
    if list.item_ids.is_empty() {
        return Err(Problem::Invalid);
    }
    let result = insert(
        &mut tx,
        user,
        list.library_id,
        list.name,
        list.description,
        list.item_ids,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(reply(result))
}
