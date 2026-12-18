//! Only compatibility sessions belonging to this reader are visible here.
use axum::{
    Json, Router,
    extract::{Extension, Path, Query, Request, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, patch},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;

use super::{REFRESH_COOKIE, catalog::resource_id, refresh_credential};
use crate::{
    http::{Problem, accounts, auth::Api, input::typed_input},
    pg::{
        self,
        identity::{self, Principal},
    },
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/me/sessions", get(sessions))
        .route("/api/me/sessions/{id}", delete(revoke))
        .route("/api/me/password", patch(password))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Paging {
    #[serde(default)]
    page: u32,
    items_per_page: Option<u32>,
}
impl Paging {
    fn limit(&self) -> usize {
        self.items_per_page.filter(|&l| l > 0).unwrap_or(10) as usize
    }

    pub fn slice<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        let start = (self.page as usize)
            .saturating_mul(self.limit())
            .min(items.len());
        &items[start..start.saturating_add(self.limit()).min(items.len())]
    }

    pub fn envelope(&self, total: usize, items: Vec<Value>) -> Value {
        let limit = self.limit();
        json!({"page":self.page,"itemsPerPage":limit,"total":total,"numPages":total.div_ceil(limit),"sessions":items})
    }
}

async fn sessions(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    q: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(q) = q.map_err(|_| Problem::Invalid)?;
    let mut conn = api.runtime.pg().acquire().await?;
    // Identified installations support device-wide logout. On the shared
    // slot each login must be visible and independently revocable.
    let limit = q.limit() as i64;
    let offset = i64::from(q.page).saturating_mul(limit);
    let (total, rows): (i64, Vec<Value>) = sqlx::query_as(
        "WITH logins AS (
           SELECT DISTINCT ON (d.device_id,CASE WHEN d.abs_installation IS NULL THEN f.family_id END)
             d.name, f.family_id, c.issued_at,
             CASE WHEN d.abs_installation IS NULL THEN f.created_at ELSE d.created_at END AS created_at,
             CASE WHEN d.abs_installation IS NULL THEN f.family_id=$3 ELSE d.device_id=$2 END AS is_current
           FROM devices d JOIN credential_families f USING(device_id) JOIN credentials c USING(family_id)
           WHERE d.user_id=$1 AND d.plugin_id='audiobookshelf' AND d.revoked_at IS NULL AND d.removed_at IS NULL
             AND f.revoked_at IS NULL AND f.expires_at>statement_timestamp() AND c.consumed_at IS NULL
           ORDER BY d.device_id,CASE WHEN d.abs_installation IS NULL THEN f.family_id END,
                    c.issued_at DESC,f.family_id
         )
         SELECT (SELECT count(*) FROM logins),ARRAY(
            SELECT jsonb_build_object('id',family_id,'createdAt',floor(extract(epoch from created_at)*1000),
                'updatedAt',floor(extract(epoch from issued_at)*1000),'current',is_current,
                'ipAddress',null,'userAgent',name,'deviceInfo',jsonb_build_object('device',name))
            FROM logins ORDER BY issued_at DESC,family_id LIMIT $4 OFFSET $5
         )",
    )
    .bind(p.user_id)
    .bind(p.device_id)
    .bind(p.family_id)
    .bind(limit)
    .bind(offset)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(Json(q.envelope(total as usize, rows)))
}

async fn revoke(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    let id = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &p).await?;
    identity::revoke_abs_login(&mut tx, p.user_id, id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Password {
    password: String,
    new_password: String,
}

async fn password(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    request: Request,
) -> Result<Response, Problem> {
    let headers = request.headers().clone();
    let input: Password = typed_input(request).await?;
    let refresh = refresh_credential(&api, &headers)?;
    if let Some((credential, _)) = &refresh {
        let mut conn = api.runtime.pg().acquire().await?;
        let pair = identity::abs_refresh_login(&mut conn, credential).await?;
        if pair != (principal.user_id, principal.device_id, principal.family_id) {
            return Err(Problem::Unauthorized);
        }
    }
    let issued = accounts::change_password(
        &api,
        &headers,
        input.password,
        input.new_password,
        refresh.as_ref().map(|r| &r.0),
    )
    .await?;
    let mut response = StatusCode::OK.into_response();
    if let Some(issued) = issued {
        if refresh.is_some_and(|(_, tokens)| tokens) {
            return Ok(Json(json!({"success":true,"user":{"accessToken":issued.access,"refreshToken":issued.refresh}})).into_response());
        }
        api.cookies(&headers).append(
            &mut response,
            REFRESH_COOKIE,
            &issued.refresh,
            "/abs",
            issued.refresh_max_age,
        );
    }
    Ok(response)
}
