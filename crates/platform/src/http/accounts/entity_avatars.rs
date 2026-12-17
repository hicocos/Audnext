//! Portraits belong to a catalog person, shared by every library with that
//! entity. Changing a single library's metadata must not grant site-wide edits.
use axum::{
    Json, Router,
    extract::{Extension, Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::json;
use sqlx::Connection;
use url::Url;
use uuid::Uuid;

use super::{Api, Problem, admin, avatar, id, lock_admin_write, typed_input, uuid};
use crate::{
    http::{
        RequestId,
        auth::{check_encoding, single_header},
        avatar_search,
    },
    pg::{self, accounts},
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route(
            "/api/v1/admin/entities/{entity_id}/avatar",
            put(change).delete(change),
        )
        .route(
            "/api/v1/admin/entities/{entity_id}/avatar/search",
            post(search),
        )
        .route(
            "/api/v1/admin/entities/{entity_id}/avatar/previews/{preview_id}",
            get(preview),
        )
        .route("/api/v1/discovery/avatars/{avatar_id}", get(load))
}

// Match discovery's unfiltered membership, including snapshot-only books.
// Evaluate it again on every image read so revoking a library also revokes
// access to uploaded portraits, even via a previously known image ID.
const VISIBLE: &str = "
    e.kind IN ('authors', 'narrators') AND EXISTS (
        SELECT FROM item_entities a JOIN catalog_items i USING (item_id)
        JOIN library_grants g USING (library_id)
        WHERE a.entity_id=e.entity_id AND g.user_id=$1 AND g.can_read AND NOT i.hidden
          AND (i.snapshot_only OR EXISTS (SELECT FROM scan_locations l WHERE l.item_id=i.item_id))
    )";

async fn authorize_search(
    api: &Api,
    headers: &HeaderMap,
    entity: Uuid,
    submit: bool,
    include_works: bool,
) -> Result<(Uuid, avatar_search::Role, avatar_search::Works), Problem> {
    let (mut conn, principal) = admin(api, headers, submit).await?;
    if !pg::plugins::enabled(&mut conn, pg::plugins::AVATAR_SEARCH).await? {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "AVATAR_SEARCH_DISABLED",
            "人物头像搜索已停用，可在插件中心启用",
        ));
    }
    let kind: Option<String> = sqlx::query_scalar(&format!(
        "SELECT e.kind FROM named_entities e WHERE e.entity_id=$2 AND {VISIBLE}"
    ))
    .bind(principal.user_id)
    .bind(entity)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    let role = match kind.as_deref() {
        Some("authors") => avatar_search::Role::Author,
        Some("narrators") => avatar_search::Role::Narrator,
        _ => return Err(Problem::Missing),
    };
    let works = if include_works && role == avatar_search::Role::Author {
        let titles = sqlx::query_scalar(
            "SELECT DISTINCT i.title FROM item_entities a
             JOIN catalog_items i USING (item_id) JOIN library_grants g USING (library_id)
             WHERE a.entity_id=$2 AND g.user_id=$1 AND g.can_read AND NOT i.hidden
               AND (i.snapshot_only OR EXISTS (SELECT FROM scan_locations l WHERE l.item_id=i.item_id))"
        )
        .bind(principal.user_id)
        .bind(entity)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
        avatar_search::Works::new(titles)
    } else {
        avatar_search::Works::default()
    };
    Ok((principal.user_id, role, works))
}

async fn preview(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Response, Problem> {
    let Path((entity, preview_id)) = path.map_err(|_| Problem::Invalid)?;
    let (user, _, _) = authorize_search(&api, &headers, entity, false, false).await?;
    let jpeg = avatar_search::previews::load(user, entity, preview_id).await?;
    authorize_search(&api, &headers, entity, false, false).await?;
    Ok(avatar::jpeg_response(jpeg))
}

async fn search(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<avatar_search::Results>, Problem> {
    let entity = id(path)?;
    let headers = request.headers().clone();
    let input: avatar_search::Query = typed_input(request).await?;
    let (user, role, works) =
        authorize_search(&api, &headers, entity, true, input.checks_works()).await?;
    // Never hold a pool connection during a remote call. A grant or plugin
    // may have been revoked while the remote service was responding.
    let mut results = avatar_search::lookup(input, role, &works).await?;
    authorize_search(&api, &headers, entity, true, false).await?;
    avatar_search::previews::issue(user, entity, &mut results);
    Ok(Json(results))
}

async fn load(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, Problem> {
    let avatar_id = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let jpeg = sqlx::query_scalar(&format!(
        "SELECT p.jpeg FROM entity_avatars p JOIN named_entities e USING(entity_id)
         WHERE p.avatar_id=$2 AND p.jpeg IS NOT NULL AND {VISIBLE}"
    ))
    .bind(principal.user_id)
    .bind(avatar_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    Ok(avatar::jpeg_response(jpeg))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    url: String,
}

// Only the browser loads manually supplied links. No server fetch, redirects or
// credentials. Keep signed query strings in the image URL, never audit data.
fn direct_link(value: &str) -> Result<String, Problem> {
    let invalid = Problem::Domain(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_AVATAR_URL",
        "请填写有效的 HTTPS 图片直链，地址中不能包含用户名或密码",
    );
    let value = value.trim();
    let (scheme, rest) = value.split_once("://").ok_or(invalid)?;
    let url = Url::parse(value).map_err(|_| invalid)?;
    if !scheme.eq_ignore_ascii_case("https")
        || rest.starts_with('/')
        || value.contains('\\')
        || value.chars().any(char::is_control)
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid);
    }
    Ok(url.into())
}

async fn change(
    State(api): State<Api>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Response, Problem> {
    let entity = id(path)?;
    let headers = request.headers().clone();
    let (conn, principal) = admin(&api, &headers, true).await?;
    drop(conn);
    let expected = match single_header(&headers, header::IF_MATCH)?
        .and_then(|s| s.strip_prefix('"')?.strip_suffix('"'))
        .ok_or(Problem::Invalid)?
    {
        "default" => None,
        revision => Some(uuid(revision)?),
    };
    check_encoding(&headers)?;
    let reset = request.method() == Method::DELETE;
    let (jpeg, url) = if reset {
        (None, None)
    } else if single_header(&headers, header::CONTENT_TYPE)? == Some("image/jpeg") {
        (
            Some(avatar::read_jpeg(&api, request.into_body()).await?),
            None,
        )
    } else {
        let link: Link = typed_input(request).await?;
        (None, Some(direct_link(&link.url)?))
    };

    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    // Serialize on the parent even when two editors both saw a default icon.
    let kind: String = sqlx::query_scalar(&format!(
        "SELECT e.kind FROM named_entities e WHERE e.entity_id=$2 AND {VISIBLE}
         FOR NO KEY UPDATE OF e"
    ))
    .bind(principal.user_id)
    .bind(entity)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    let current: Option<Uuid> =
        sqlx::query_scalar("SELECT avatar_id FROM entity_avatars WHERE entity_id=$1")
            .bind(entity)
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    if current != expected {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "AVATAR_CHANGED",
            "头像已被其他人修改，请刷新后再试",
        ));
    }
    let (response, action) = if reset {
        sqlx::query("DELETE FROM entity_avatars WHERE entity_id=$1")
            .bind(entity)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        (
            StatusCode::NO_CONTENT.into_response(),
            "entity_avatar_reset",
        )
    } else {
        let avatar_id: Uuid = sqlx::query_scalar(
            "INSERT INTO entity_avatars(entity_id,jpeg,image_url) VALUES($1,$2,$3)
             ON CONFLICT (entity_id) DO UPDATE SET avatar_id=excluded.avatar_id,
               jpeg=excluded.jpeg,image_url=excluded.image_url RETURNING avatar_id",
        )
        .bind(entity)
        .bind(jpeg)
        .bind(&url)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        (
            Json(json!({"avatar_id":avatar_id,"url":url})).into_response(),
            "entity_avatar_updated",
        )
    };
    accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        action,
        json!({"entity_id":entity,"kind":kind,"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(response)
}
