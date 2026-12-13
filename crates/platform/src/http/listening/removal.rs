use super::*;
use crate::{
    http::{
        cleanup::{LIMIT, Preview},
        input::typed_input,
    },
    pg::catalog::ITEM_VIEW,
};
use axum::{extract::Request, http::StatusCode, routing::delete};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route(
            "/api/v1/items/{item_id}/history/{event_id}",
            delete(remove_event),
        )
        .route(
            "/api/v1/items/{item_id}/history/cleanup",
            post(clear_events),
        )
        .route("/api/v1/me/recent/{item_id}", delete(remove_recent))
        .route("/api/v1/me/recent/cleanup", post(clear_recent))
}

async fn remove_event(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let Path((item, event)) = path.map_err(|_| Problem::Invalid)?;
    let (item, event) = (uuid(&item)?, uuid(&event)?);
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, true).await?;
    if hide_events(&mut tx, principal.user_id, item, &[event]).await? == 0 {
        return Err(Problem::Missing);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn hide_events(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    ids: &[Uuid],
) -> Result<u64, Problem> {
    Ok(sqlx::query(
        "UPDATE playback_events SET hidden_from_history=true
         WHERE user_id=$1 AND item_id=$2 AND event_id=ANY($3) AND entry IS NOT NULL AND NOT hidden_from_history"
    ).bind(user).bind(item).bind(ids).execute(conn).await.map_err(pg::Error::from)?.rows_affected())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Events {
    snapshot: Option<String>,
}

async fn clear_events(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Preview>, Problem> {
    let item = path_id(path)?;
    let headers = request.headers().clone();
    let input = typed_input::<Events>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, true).await?;
    let mut ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT event_id FROM playback_events
         WHERE user_id=$1 AND item_id=$2 AND entry IS NOT NULL AND NOT hidden_from_history
         ORDER BY committed_at,event_id LIMIT $3",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind((LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let preview = Preview::check(
        "history",
        principal.user_id,
        &mut ids,
        input.snapshot.as_deref(),
    )?;
    if input.snapshot.is_some()
        && hide_events(&mut tx, principal.user_id, item, &ids).await? != preview.count as u64
    {
        return Err(Problem::Conflict);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Shelf {
    InProgress,
    Completed,
}

impl Shelf {
    fn table(self) -> &'static str {
        match self {
            Self::InProgress => "user_progress",
            Self::Completed => "user_completion",
        }
    }
    // Same visible set as /me/continue and the completed-history card list.
    async fn rows(
        self,
        conn: &mut PgConnection,
        user: Uuid,
        item: Option<Uuid>,
    ) -> Result<Vec<(Uuid, i64)>, Problem> {
        let condition=match self{
            Self::InProgress=>"p.position IS NOT NULL AND coalesce(g.can_play,g.can_read)
                AND s.availability='available' AND NOT EXISTS
                  (SELECT FROM user_completion c WHERE c.user_id=$1 AND c.item_id=p.item_id AND c.completed)",
            Self::Completed=>"p.completed",
        };
        Ok(sqlx::query_as(&format!(
            "WITH summary AS ({ITEM_VIEW})
             SELECT p.item_id,p.revision FROM {} p JOIN summary s USING(item_id)
             JOIN catalog_items i USING(item_id)
             JOIN library_grants g ON g.user_id=$1 AND g.library_id=i.library_id AND g.can_read
              WHERE p.user_id=$1 AND NOT i.hidden AND p.hidden_revision IS DISTINCT FROM p.revision
                AND ($2::uuid IS NULL OR p.item_id=$2) AND {condition}
              ORDER BY p.item_id LIMIT $3",
            self.table()
        ))
        .bind(user)
        .bind(item)
        .bind((LIMIT + 1) as i64)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?)
    }

    async fn hide(
        self,
        conn: &mut PgConnection,
        user: Uuid,
        rows: &[(Uuid, i64)],
    ) -> Result<(), Problem> {
        let (ids, revisions): (Vec<Uuid>, Vec<i64>) = rows.iter().copied().unzip();
        let count = sqlx::query(&format!(
            "UPDATE {} p SET hidden_revision=p.revision
             FROM unnest($2::uuid[],$3::bigint[]) AS seen(item_id,revision)
             WHERE p.user_id=$1 AND p.item_id=seen.item_id AND p.revision=seen.revision
               AND p.hidden_revision IS DISTINCT FROM p.revision",
            self.table()
        ))
        .bind(user)
        .bind(ids)
        .bind(revisions)
        .execute(conn)
        .await
        .map_err(pg::Error::from)?
        .rows_affected();
        if count != rows.len() as u64 {
            return Err(Problem::Conflict);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecentRow {
    shelf: Shelf,
    revision: i64,
}

async fn remove_recent(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RecentRow>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let item = path_id(path)?;
    let Query(input) = query.map_err(|_| Problem::Invalid)?;
    valid_revision(input.revision)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let rows = input
        .shelf
        .rows(&mut tx, principal.user_id, Some(item))
        .await?;
    let (_, revision) = rows.first().ok_or(Problem::Missing)?;
    if *revision != input.revision {
        return Err(Problem::Revision(*revision));
    }
    input.shelf.hide(&mut tx, principal.user_id, &rows).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecentSelection {
    shelf: Shelf,
    snapshot: Option<String>,
}

async fn clear_recent(State(api): State<Api>, request: Request) -> Result<Json<Preview>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<RecentSelection>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let mut rows = input.shelf.rows(&mut tx, principal.user_id, None).await?;
    let preview = Preview::check(
        input.shelf.table(),
        principal.user_id,
        &mut rows,
        input.snapshot.as_deref(),
    )?;
    if input.snapshot.is_some() {
        input.shelf.hide(&mut tx, principal.user_id, &rows).await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}
