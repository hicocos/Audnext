use super::*;
use crate::http::cleanup::{LIMIT, Preview};
use crate::http::input::typed_input;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route(
            "/api/v1/jobs/{job_id}/history",
            axum::routing::delete(remove),
        )
        .route("/api/v1/jobs/history/cleanup", post(cleanup))
}

// Shared by the list, the preview and the write. A finished task is still
// addressable by ID for diagnostics, retry receipts and dependent artifacts.
pub(super) const VISIBLE: &str = "
    FROM current_jobs j
    LEFT JOIN library_grants g ON g.library_id=j.library_id AND g.user_id=$1
    WHERE ((j.kind<>'catalog_batch' AND g.can_manage) OR
          (j.kind='catalog_batch' AND coalesce(g.can_edit,g.can_manage)
            AND j.generation_spec->>'actor'=$1::uuid::text)
          OR (j.kind='cleanup' AND $2))
      AND NOT EXISTS (SELECT FROM hidden_job_records h WHERE h.user_id=$1 AND h.job_id=j.job_id)";
const FINISHED: &str = "AND j.state IN ('succeeded','failed','cancelled','deferred')";

pub(super) fn valid_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        None | Some("scan" | "prebuild" | "cleanup" | "on_demand" | "catalog_batch")
    )
}

async fn insert(
    conn: &mut PgConnection,
    principal: &Principal,
    ids: &[Uuid],
) -> Result<u64, Problem> {
    let count = sqlx::query(&format!(
        "{} INSERT INTO hidden_job_records(user_id,job_id)
         SELECT $1,j.job_id {VISIBLE} {FINISHED} AND j.job_id=ANY($3)
         ON CONFLICT DO NOTHING",
        jobs::HISTORY
    ))
    .bind(principal.user_id)
    .bind(principal.is_operator)
    .bind(ids)
    .execute(conn)
    .await
    .map_err(pg::Error::from)?
    .rows_affected();
    Ok(count)
}

async fn remove(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let job = job_access(&mut tx, &principal, id).await?;
    if !matches!(
        job.state.as_str(),
        "succeeded" | "failed" | "cancelled" | "deferred"
    ) {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "JOB_STILL_ACTIVE",
            "任务尚未结束，不能删除记录。",
        ));
    }
    if insert(&mut tx, &principal, &[id]).await? == 0 {
        return Err(Problem::Missing);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    #[serde(rename = "type")]
    kind: Option<String>,
    state: Option<String>,
    library_id: Option<Uuid>,
    hide_unchanged: bool,
    snapshot: Option<String>,
}

async fn cleanup(State(api): State<Api>, request: Request) -> Result<Json<Preview>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Selection>(request).await?;
    if !valid_kind(input.kind.as_deref())
        || !matches!(
            input.state.as_deref(),
            None | Some("succeeded" | "cancelled" | "failed" | "deferred")
        )
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let mut ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "{} SELECT j.job_id {VISIBLE} {FINISHED}
          AND ($3::text IS NULL OR j.state=$3) AND ($4::text IS NULL OR j.kind=$4)
          AND ($5::uuid IS NULL OR j.library_id=$5) AND (NOT $6 OR NOT j.quiet)
          ORDER BY j.submitted_at,j.job_id LIMIT $7",
        jobs::HISTORY
    ))
    .bind(principal.user_id)
    .bind(principal.is_operator)
    .bind(input.state)
    .bind(input.kind)
    .bind(input.library_id)
    .bind(input.hide_unchanged)
    .bind((LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let preview = Preview::check(
        "jobs",
        principal.user_id,
        &mut ids,
        input.snapshot.as_deref(),
    )?;
    if input.snapshot.is_some() && insert(&mut tx, &principal, &ids).await? != preview.count as u64
    {
        return Err(Problem::Conflict);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}
