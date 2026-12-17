use std::collections::BTreeSet;

use super::*;
use crate::{
    http::{
        RequestId,
        books::{Receipt, job_access},
    },
    pg::{
        catalog, jobs,
        operations::{Batch, BatchTarget},
    },
};
use axum::extract::Extension;
use sqlx::types::Json as SqlJson;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/presence", put(presence))
        .route("/api/v1/me/listening", get(personal_listening))
        .route("/api/v1/admin/operations", get(overview))
        .route("/api/v1/admin/operations/listening", get(listening))
        .route("/api/v1/admin/operations/attention", get(attention))
        .route(
            "/api/v1/admin/operations/playback-faults",
            get(playback_faults),
        )
        .route(
            "/api/v1/admin/operations/scan-anomalies",
            get(scan_anomalies),
        )
        .route("/api/v1/admin/operations/queue", put(pause))
        .route(
            "/api/v1/admin/operations/scan-automation",
            get(scan_automation).put(update_scan_automation),
        )
        .route("/api/v1/operations/libraries", get(libraries))
        .route(
            "/api/v1/operations/libraries/{library_id}/review",
            put(review_policy),
        )
        .route("/api/v1/operations/items", get(items))
        .route("/api/v1/operations/items/{item_id}", get(item))
        .route("/api/v1/operations/items/{item_id}/retry", post(retry))
        .route("/api/v1/jobs/{job_id}/diagnostics", get(diagnostics))
        .route("/api/v1/operations/batches", post(preview_batch))
        .route(
            "/api/v1/operations/batches/{preview_id}/submit",
            post(submit_batch),
        )
        .route("/api/v1/operations/batches/{job_id}", get(batch))
        .route(
            "/api/v1/operations/batches/{job_id}/retry",
            post(retry_batch),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PublicationAction {
    Publish,
    Hide,
    Remove,
    Restore,
}

async fn presence(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    sqlx::query("INSERT INTO user_presence(user_id,device_id) VALUES($1,$2) ON CONFLICT (user_id,device_id) DO UPDATE
        SET seen_at=excluded.seen_at WHERE user_presence.seen_at<excluded.seen_at-interval '45 seconds'")
      .bind(principal.user_id).bind(principal.device_id).execute(&mut *tx).await.map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn overview(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    let mut value: Value = sqlx::query_scalar(&format!(
        "{}, tick AS (SELECT statement_timestamp() AS ts), scoped AS (
            SELECT i.hidden,i.publication,i.snapshot_only,i.version_id,l.state,r.availability,
                   snapshot.state AS snapshot_state,audio.present AS has_audio
            FROM catalog_items i
            JOIN library_grants g USING(library_id) LEFT JOIN scan_locations l USING(item_id)
            LEFT JOIN library_roots r USING(root_id)
            LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id
            LEFT JOIN LATERAL (
                SELECT true AS present FROM media_tracks t
                WHERE NOT i.hidden AND t.version_id=i.version_id LIMIT 1
            ) audio ON true
            WHERE g.user_id=$1 AND g.can_manage
         ), content AS (
            SELECT count(*) AS total,
                   count(*) FILTER (WHERE NOT hidden AND has_audio IS NULL) AS without_audio,
                   count(*) FILTER (WHERE NOT hidden AND snapshot_state='installed' AND has_audio) AS playable,
                   count(*) FILTER (WHERE NOT hidden AND version_id IS NOT NULL) AS verified_versions,
                   count(*) FILTER (WHERE NOT hidden AND snapshot_state='faulted') AS playback_unavailable,
                   count(*) FILTER (WHERE hidden) AS hidden,
                   count(*) FILTER (WHERE publication='draft' AND snapshot_state='installed'
                     AND (snapshot_only OR (state='available' AND availability='online'))) AS ready,
                   count(*) FILTER (WHERE state='invalid') AS invalid,
                   count(*) FILTER (WHERE state='missing' OR availability='offline') AS missing_or_offline,
                   count(*) FILTER (WHERE state='missing') AS missing
            FROM scoped
         ), activity AS (
            SELECT count(DISTINCT user_id) AS active_users,coalesce(sum(listened_ms),0) AS listened_ms
            FROM playback_events,tick WHERE entry IS NOT NULL AND committed_at>=ts-interval '15 minutes'
         ), jobs AS (
            SELECT j.job_id,j.kind,j.state,j.library_id,j.processed,j.total,j.available_at,j.started_at,
              CASE WHEN j.kind='catalog_batch' THEN 'items' WHEN j.version_id IS NOT NULL THEN 'milliseconds'
                   ELSE 'files' END AS unit
            FROM current_jobs j
            WHERE NOT j.quiet AND j.state IN ('queued','retry_wait','running','cancel_requested','failed')
              AND NOT EXISTS (SELECT FROM hidden_job_records h WHERE h.user_id=$1 AND h.job_id=j.job_id)
              AND (j.kind='cleanup' OR EXISTS (
                SELECT FROM library_grants g WHERE g.library_id=j.library_id AND g.user_id=$1 AND g.can_manage))
         ), backlog AS (
            SELECT kind,state,count(*) AS count,
              CASE WHEN state IN ('queued','retry_wait') THEN
                greatest(0,extract(epoch FROM statement_timestamp()-min(available_at)))::bigint END AS oldest_wait_seconds
            FROM jobs GROUP BY kind,state
         ), running AS (
            SELECT j.job_id,j.kind,j.state,l.name AS library,
              jsonb_build_object('processed',j.processed,'total',j.total,'unit',j.unit) AS progress
            FROM jobs j LEFT JOIN libraries l USING(library_id)
            WHERE j.state IN ('running','cancel_requested')
            ORDER BY j.started_at,j.job_id LIMIT 3
         )
         SELECT jsonb_build_object('as_of',ts,'content',to_jsonb(content),
            'accounts',(SELECT jsonb_build_object('enabled',count(*) FILTER(WHERE disabled_at IS NULL),
                'disabled',count(*) FILTER(WHERE disabled_at IS NOT NULL AND erased_at IS NULL)) FROM users),
            'scan_roots',(SELECT jsonb_build_object(
                'total',count(*),
                'unbound',(SELECT count(*) FROM library_grants m WHERE m.user_id=$1 AND m.can_manage
                    AND NOT EXISTS(SELECT FROM library_roots b WHERE b.library_id=m.library_id AND b.detached_at IS NULL)),
                'waiting',count(*) FILTER (WHERE EXISTS(SELECT FROM scan_change_status c WHERE c.root_id=r.root_id)),
                'offline',count(*) FILTER (WHERE availability='offline'),
                'interrupted',count(*) FILTER (WHERE scan_coverage='interrupted'))
                FROM library_roots r JOIN library_grants g USING(library_id) WHERE r.detached_at IS NULL AND g.user_id=$1 AND g.can_manage),
            'feedback_pending',(SELECT count(*) FROM feedback WHERE status=ANY($2::text[])),
            'queues',coalesce((SELECT jsonb_agg(to_jsonb(backlog) ORDER BY kind,state) FROM backlog),'[]'),
            'running',coalesce((SELECT jsonb_agg(to_jsonb(running)) FROM running),'[]'),
            'scan_automation',({AUTOMATION_STATUS}),
            'paused',(SELECT paused FROM operations_queue),
            'worker_claiming',EXISTS(SELECT FROM scan_workers WHERE claiming_until>ts),
            'activity',to_jsonb(activity) || jsonb_build_object('window_seconds',900,
                'active_playback_leases',(SELECT count(*) FROM playback_sessions WHERE NOT closed AND least(active_until,sync_deadline_at)>ts),
                'online',(SELECT count(DISTINCT p.user_id) FROM user_presence p JOIN users u USING(user_id)
                    JOIN devices d ON d.device_id=p.device_id AND d.user_id=p.user_id
                    WHERE p.seen_at>=ts-interval '150 seconds' AND u.disabled_at IS NULL AND d.revoked_at IS NULL),
                'online_window_seconds',150,'basis','acknowledged listened events by committed_at (UTC); per-user distinct; sum includes overlapping devices'),
            'schema',(SELECT max(version) FROM _sqlx_migrations WHERE success))
         FROM tick,content,activity", jobs::HISTORY,
    )).bind(principal.user_id).bind(feedback::UNRESOLVED).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    drop(conn);
    value["release"] = std::env::var("AB_RELEASE_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .into();
    value["backup"] = crate::pg::operations::backup_status(value["schema"].as_i64()).await;
    value["space"] = crate::pg::operations::space().await;
    value["requests"] = api.runtime.metrics().operation_requests();
    Ok(Json(value))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListeningWindow {
    days: i32,
    time_zone: String,
}

async fn listening(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ListeningWindow>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    listening_report(
        &api,
        &mut conn,
        principal.user_id,
        query,
        ListeningScope::Managed,
    )
    .await
}

async fn personal_listening(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ListeningWindow>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    listening_report(
        &api,
        &mut conn,
        principal.user_id,
        query,
        ListeningScope::Personal,
    )
    .await
}

enum ListeningScope {
    Personal,
    Managed,
}

async fn listening_report(
    api: &Api,
    conn: &mut sqlx::PgConnection,
    viewer: Uuid,
    query: Result<Query<ListeningWindow>, QueryRejection>,
    scope: ListeningScope,
) -> Result<Json<Value>, Problem> {
    let Query(window) = query.map_err(|_| Problem::Invalid)?;
    if !matches!(window.days, 1 | 7 | 30) || !(1..=128).contains(&window.time_zone.len()) {
        return Err(Problem::Invalid);
    }
    let known = api.reporting_zones.known(&window.time_zone);
    let result = sqlx::query_scalar(include_str!("../../../queries/overview_listening.sql"))
        .bind(viewer)
        .bind(&window.time_zone)
        .bind(window.days)
        .bind(matches!(scope, ListeningScope::Personal))
        .bind(known)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Invalid)?;
    if !known {
        api.reporting_zones.confirm(window.time_zone);
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttentionPage {
    kind: String,
    after: Option<Uuid>,
}

async fn attention(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<AttentionPage>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if !matches!(
        page.kind.as_str(),
        "unbound" | "offline" | "interrupted" | "waiting" | "ready" | "unrecorded"
    ) {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(include_str!("../../../queries/overview_attention.sql"))
            .bind(principal.user_id)
            .bind(page.kind)
            .bind(page.after)
            .fetch_all(&mut *conn)
            .await
            .map_err(pg::Error::from)?,
    ))
}

async fn playback_faults(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<After>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(
            "SELECT jsonb_build_object('item_id',i.item_id,'title',i.title,'library',l.name)
             FROM catalog_items i JOIN library_grants g USING(library_id)
             JOIN libraries l USING(library_id)
             JOIN media_version_snapshot_states s ON s.version_id=i.version_id
             WHERE g.user_id=$1 AND g.can_manage AND NOT i.hidden AND s.state='faulted'
               AND ($2::uuid IS NULL OR i.item_id>$2)
             ORDER BY i.item_id LIMIT 50",
        )
        .bind(principal.user_id)
        .bind(page.after)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScanAnomaly {
    Invalid,
    Missing,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScanAnomalyPage {
    state: ScanAnomaly,
    after: Option<Uuid>,
}

async fn scan_anomalies(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ScanAnomalyPage>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    let state = match page.state {
        ScanAnomaly::Invalid => "invalid",
        ScanAnomaly::Missing => "missing",
    };
    Ok(Json(
        sqlx::query_scalar(
            "SELECT jsonb_build_object('item_id',i.item_id,'title',i.title,'library',l.name)
             FROM scan_locations s JOIN catalog_items i USING(item_id)
             JOIN library_grants g ON g.library_id=i.library_id
             JOIN libraries l ON l.library_id=i.library_id
             WHERE g.user_id=$1 AND g.can_manage AND s.state=$2
               AND ($3::uuid IS NULL OR i.item_id>$3)
             ORDER BY i.item_id LIMIT 50",
        )
        .bind(principal.user_id)
        .bind(state)
        .bind(page.after)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pause {
    paused: bool,
}

async fn pause(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0);
    let input = typed_input::<Pause>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    jobs::lane_lock(&mut tx, false).await?;
    jobs::lane_lock(&mut tx, true).await?;
    let changed = sqlx::query("UPDATE operations_queue SET paused=$1 WHERE paused<>$1")
        .bind(input.paused)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?
        .rows_affected();
    if changed > 0 {
        store::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "operations_queue_changed",
            json!({"paused":input.paused,"request_id":request_id}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"paused":input.paused})))
}

const AUTOMATION_STATUS:&str="SELECT (to_jsonb(a)-'singleton')||jsonb_build_object(
    'worker_interval_seconds',(SELECT max(reconcile_seconds) FROM scan_workers WHERE claiming_until>statement_timestamp()),
    'cleanup',(SELECT to_jsonb(c) FROM scan_cleanup_status c),
    'paused',(SELECT paused FROM operations_queue)) FROM scan_automation a";

async fn scan_automation(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(AUTOMATION_STATUS)
            .fetch_one(&mut *conn)
            .await
            .map_err(pg::Error::from)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationPolicy {
    revision: i64,
    enabled: bool,
    debounce_seconds: i32,
    reconcile_seconds: Option<i32>,
    local_scans: bool,
}

async fn update_scan_automation(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0);
    let policy = typed_input::<AutomationPolicy>(request).await?;
    if !(1..=3600).contains(&policy.debounce_seconds)
        || policy
            .reconcile_seconds
            .is_some_and(|s| !(5..=86400).contains(&s))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    jobs::queue_lock(&mut tx).await?;
    let current: i64 =
        sqlx::query_scalar("SELECT revision FROM scan_automation WHERE singleton FOR UPDATE")
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    if policy.revision != current {
        return Err(Problem::Revision(current));
    }
    let changed=sqlx::query("UPDATE scan_automation SET enabled=$1,debounce_seconds=$2,reconcile_seconds=$3,
        local_scans=$4,revision=revision+1
        WHERE (enabled,debounce_seconds,reconcile_seconds,local_scans) IS DISTINCT FROM ($1,$2,$3,$4)")
        .bind(policy.enabled).bind(policy.debounce_seconds).bind(policy.reconcile_seconds).bind(policy.local_scans)
        .execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
    if changed > 0 {
        store::audit(&mut tx,None,Some(principal.user_id),"scan_automation_changed",
            json!({"enabled":policy.enabled,"debounce_seconds":policy.debounce_seconds,
                "reconcile_seconds":policy.reconcile_seconds,"local_scans":policy.local_scans,"request_id":request_id})).await?;
    }
    let status = sqlx::query_scalar(AUTOMATION_STATUS)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(status))
}

async fn libraries(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(page): Query<After>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('library_id',l.library_id,'name',l.name,'availability',l.availability,
          'review_new_items',l.review_new_items,'metadata_precedence',l.metadata_precedence,
          'manage',g.can_manage,'edit',coalesce(g.can_edit,g.can_manage),
          'publish',coalesce(g.can_publish,g.can_manage),
          'item_count',(SELECT count(*) FROM catalog_items i WHERE i.library_id=l.library_id),
          'root_count',(SELECT count(*) FROM library_roots r WHERE r.library_id=l.library_id AND detached_at IS NULL))
         FROM libraries l JOIN library_grants g USING(library_id)
         WHERE g.user_id=$1 AND (g.can_manage OR coalesce(g.can_edit,false) OR coalesce(g.can_publish,false))
           AND ($2::uuid IS NULL OR l.library_id>$2) ORDER BY l.library_id LIMIT 100",
    ).bind(principal.user_id).bind(page.after).fetch_all(&mut *conn).await.map_err(pg::Error::from)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewPolicy {
    review_new_items: bool,
    metadata_precedence: Option<Vec<String>>,
}

async fn review_policy(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let library = id(path)?;
    let headers = request.headers().clone();
    let input = typed_input::<ReviewPolicy>(request).await?;
    let expected = crate::scan::METADATA_SOURCES;
    if input.metadata_precedence.as_ref().is_some_and(|order| {
        order.len() != expected.len()
            || !expected.iter().all(|name| order.iter().any(|v| v == name))
    }) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    catalog::authorized_library(&mut tx, principal.user_id, library, true).await?;
    let changed = sqlx::query(
        "UPDATE libraries SET review_new_items=$2,metadata_precedence=coalesce($3,metadata_precedence)
         WHERE library_id=$1 AND (review_new_items<>$2 OR metadata_precedence<>$3)",
    )
    .bind(library)
    .bind(input.review_new_items)
    .bind(&input.metadata_precedence)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected();
    let policy: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('library_id',library_id,'review_new_items',review_new_items,
            'metadata_precedence',metadata_precedence)
            FROM libraries WHERE library_id=$1",
    )
    .bind(library)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if changed > 0 {
        store::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "library_review_policy",
            policy.clone(),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(policy))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    library_id: Uuid,
    after: Option<Uuid>,
    status: Option<String>,
    quality: Option<String>,
    q: Option<String>,
    #[serde(default)]
    include_audio: bool,
    #[serde(default)]
    include_cover: bool,
}

#[derive(Deserialize)]
struct ItemOptions {
    #[serde(default)]
    include_audio: bool,
    #[serde(default)]
    include_cover: bool,
}

const ITEM_VIEW: &str = concat!(
    "
    SELECT i.item_id,i.library_id,i.revision,i.title,i.publication,i.version_id AS media_version_id,
        CASE WHEN snapshot.state='faulted' THEN 'playback_unavailable'
             WHEN r.availability='offline' THEN 'root_offline' WHEN l.state='missing' THEN 'missing'
             WHEN l.state='invalid' THEN 'invalid' WHEN l.state='pending' OR snapshot.state='uninstalled' THEN 'processing'
             WHEN snapshot.state='unknown' THEN 'snapshot_unverified'
             WHEN (i.snapshot_only OR (l.state='available' AND r.availability='online'))
                  AND snapshot.state='installed' THEN 'available' ELSE 'processing' END AS health,
        CASE WHEN i.publication='draft' THEN CASE WHEN (i.snapshot_only OR (l.state='available' AND r.availability='online'))
                  AND snapshot.state='installed'
                  THEN 'ready' ELSE 'pending' END ELSE i.publication END AS status,
        l.state AS scan_state,
        CASE WHEN original.unavailable THEN 'SOURCE_AUDIO_UNAVAILABLE' ELSE l.diagnostic END AS error_code,
        fault.playback_fault,
        coalesce(r.availability,'unknown') AS source_reachability,
        coalesce(r.scan_coverage,'unknown') AS scan_coverage,
        i.version_id IS NOT NULL AS media_verified,
        EXISTS(SELECT FROM media_tracks t WHERE t.version_id=i.version_id) AS has_audio,
        CASE WHEN g.can_read AND NOT i.hidden AND i.cover_id IS NOT NULL AND i.version_id IS NOT NULL
             THEN format('/api/v1/media/%s/covers/%s',i.version_id,i.cover_id) END AS cover_url,
        coalesce((i.metadata->'fields') || i.overrides,'{}') AS fields,
        i.metadata->'fields' AS base_fields,",
    include_str!("../../../queries/scan_sources.sql"),
    " AS base_sources,i.overrides,
        ARRAY(SELECT field FROM unnest(ARRAY['authors','narrators','description']) AS field
            WHERE coalesce((i.overrides->field),i.metadata->'fields'->field,'null') IN ('null','[]','\"\"')) AS missing_fields,
        EXISTS(SELECT FROM catalog_items peer WHERE peer.library_id=i.library_id AND peer.title_key=i.title_key
            AND peer.item_id<>i.item_id AND peer.publication<>'removed') AS duplicate_candidate,
        coalesce(g.can_edit,g.can_manage) AS can_edit,coalesce(g.can_publish,g.can_manage) AS can_publish,
        g.can_manage AS can_manage
    FROM catalog_items i JOIN library_grants g USING(library_id) LEFT JOIN scan_locations l USING(item_id)
    LEFT JOIN library_roots r USING(root_id)
    LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id
    LEFT JOIN media_source_versions original ON original.version_id=i.version_id
    LEFT JOIN LATERAL (
        SELECT jsonb_build_object('error_code',p.error_code,
                                  'request_id',CASE WHEN p.version_id=i.version_id THEN p.request_id END,
                                  'observed_at',p.observed_at) AS playback_fault
        FROM version_snapshot_faults p WHERE original.version_id IS NULL AND snapshot.state='faulted' AND EXISTS (
            SELECT FROM media_tracks t WHERE t.version_id=i.version_id
                AND t.sha256=p.sha256 AND t.size_bytes=p.size_bytes)
        ORDER BY (p.version_id=i.version_id) DESC,p.observed_at,p.sha256,p.size_bytes LIMIT 1
    ) fault ON true
    WHERE g.user_id=$1 AND (g.can_manage OR coalesce(g.can_edit,false) OR coalesce(g.can_publish,false))"
);

async fn items(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(filter) = query.map_err(|_| Problem::Invalid)?;
    let search = filter.q.as_deref().map(str::trim);
    if search.is_some_and(|q| !catalog::valid_text(q, 128)) {
        return Err(Problem::Invalid);
    }
    if filter.status.as_deref().is_some_and(|s| {
        !matches!(
            s,
            "pending"
                | "ready"
                | "published"
                | "hidden"
                | "removed"
                | "invalid"
                | "missing"
                | "root_offline"
                | "playback_unavailable"
                | "snapshot_unverified"
        )
    }) || filter
        .quality
        .as_deref()
        .is_some_and(|s| !matches!(s, "missing" | "duplicate" | "unrecorded"))
    {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(sqlx::query_scalar(&format!(
        "SELECT to_jsonb(v) - array_remove(ARRAY[
             CASE WHEN NOT $7 THEN 'has_audio' END,CASE WHEN NOT $8 THEN 'cover_url' END],NULL)
         FROM ({ITEM_VIEW} AND i.library_id=$2 AND ($3::uuid IS NULL OR i.item_id>$3)
           AND ($6::text IS NULL OR strpos(i.item_id::text,$6)>0
                OR EXISTS (SELECT FROM unnest(i.search_fields) field WHERE strpos(field,$6)>0))) v
         WHERE ($4::text IS NULL OR v.status=$4 OR v.health=$4)
           AND ($5::text IS NULL OR ($5='missing' AND cardinality(v.missing_fields)>0)
                OR ($5='duplicate' AND v.duplicate_candidate) OR ($5='unrecorded' AND NOT v.has_audio))
         ORDER BY v.item_id LIMIT 50",
    )).bind(principal.user_id).bind(filter.library_id).bind(filter.after).bind(filter.status).bind(filter.quality)
       .bind(search.map(catalog::normalized)).bind(filter.include_audio).bind(filter.include_cover)
       .fetch_all(&mut *conn).await.map_err(pg::Error::from)?))
}

async fn item(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    options: Result<Query<ItemOptions>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let item = id(path)?;
    let Query(options) = options.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(
        sqlx::query_scalar(&format!(
            "SELECT to_jsonb(v) - array_remove(ARRAY[
                 CASE WHEN NOT $3 THEN 'has_audio' END,CASE WHEN NOT $4 THEN 'cover_url' END],NULL)
             FROM ({ITEM_VIEW} AND i.item_id=$2) v"
        ))
        .bind(principal.user_id)
        .bind(item)
        .bind(options.include_audio)
        .bind(options.include_cover)
        .fetch_optional(&mut *conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)?,
    ))
}

async fn retry(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let item = id(path)?;
    let headers = request.headers();
    let (mut conn, principal, _) = api.authenticate(headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, headers, &principal).await?;
    let library: Uuid = sqlx::query_scalar(
        "SELECT i.library_id FROM catalog_items i JOIN scan_locations l USING(item_id)
         WHERE i.item_id=$1 AND l.path_claimed",
    )
    .bind(item)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    catalog::authorized_library(&mut tx, principal.user_id, library, true).await?;
    let receipt = Receipt::new(
        headers,
        &principal,
        "retryScanItem",
        item.to_string(),
        catalog::digest(&()),
    )?;
    if let Some(result) = receipt.lookup(&mut tx).await? {
        return Ok((StatusCode::ACCEPTED, Json(result)));
    }
    let job = jobs::enqueue(
        &mut tx,
        jobs::ScanSubmission {
            actor: principal.user_id,
            library,
            mode: "incremental",
            retry_of: None,
            priority: 50,
            max_queue: crate::scan::max_queue().map_err(|_| Problem::InvalidFields)?,
            target: jobs::ScanTarget::Item(item),
        },
    )
    .await?;
    let result = job.value();
    receipt.save(&mut tx, &result).await?;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "scan_item_retry",
        json!({"job_id":job.job_id,"item_id":item}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticPage {
    after: Option<Uuid>,
    generation: Option<i64>,
    root_id: Option<Uuid>,
    file_after: Option<i64>,
}

async fn diagnostics(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<DiagnosticPage>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let job = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let task = job_access(&mut conn, &principal, job).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.generation.is_some_and(|generation| generation <= 0)
        || (page.root_id.is_some() && page.after.is_some())
        || page.file_after.is_some_and(|file_after| {
            page.generation.is_none()
                || page.root_id.is_none()
                || !(1..=crate::pg::catalog::MAX_SAFE).contains(&file_after)
        })
    {
        return Err(Problem::Invalid);
    }
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('root_id',r.root_id,'coverage',r.state,'generation',r.execution_generation,
             'walked_entries',r.walked_entries,'inventory_slices',r.inventory_slices,
             'reused_entries',r.reused_entries,'enumeration_buffer_peak',r.enumeration_buffer_peak,
             'files',d.files,'next_file_after',d.next_file_after,'file_pages',d.file_pages,
             'root_pages',(SELECT (count(*)+19)/20 FROM scan_runs
                           WHERE job_id=$1 AND execution_generation=$3),
             'more_roots',$4::uuid IS NULL AND EXISTS (SELECT FROM scan_runs next
               WHERE next.job_id=$1 AND next.execution_generation=$3 AND next.root_id>r.root_id))
         FROM scan_runs r
         CROSS JOIN LATERAL (
           WITH files AS NOT MATERIALIZED (
               SELECT key,value FROM jsonb_each(r.file_diagnostics)
               UNION ALL
               SELECT f.path,jsonb_build_object('state',f.state,'code',f.code) FROM scan_run_files f
               WHERE f.job_id=r.job_id AND f.root_id=r.root_id AND f.execution_generation=r.execution_generation
           ), page AS (
             SELECT key,value FROM files
             ORDER BY key COLLATE \"C\" OFFSET $5 LIMIT 51
           ), head AS (SELECT * FROM page ORDER BY key COLLATE \"C\" LIMIT 50)
           SELECT coalesce((SELECT jsonb_agg(jsonb_build_object(
                  'path',key,'state',value->'state','code',value->'code') ORDER BY key COLLATE \"C\") FROM head),'[]') AS files,
                  (SELECT (count(*)+49)/50 FROM files) AS file_pages,
                  CASE WHEN (SELECT count(*) FROM page)>50 THEN $5::bigint+50 END AS next_file_after
         ) d
         WHERE r.job_id=$1 AND r.execution_generation=$3 AND ($2::uuid IS NULL OR r.root_id>$2)
           AND ($4::uuid IS NULL OR r.root_id=$4) ORDER BY r.root_id LIMIT 20",
    ).bind(job).bind(page.after).bind(page.generation.unwrap_or(task.generation))
     .bind(page.root_id).bind(page.file_after.unwrap_or(0)).fetch_all(&mut *conn).await.map_err(pg::Error::from)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchPreview {
    library_id: Uuid,
    selected: Vec<Selected>,
    tags: Vec<String>,
    filter: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selected {
    item_id: Uuid,
    revision: i64,
}

async fn edit_library(
    conn: &mut sqlx::PgConnection,
    user: Uuid,
    library: Uuid,
) -> Result<(), Problem> {
    let allowed:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM library_grants WHERE user_id=$1 AND library_id=$2 AND coalesce(can_edit,can_manage))",
    ).bind(user).bind(library).fetch_one(conn).await.map_err(pg::Error::from)?;
    if !allowed {
        return Err(Problem::Missing);
    }
    Ok(())
}

async fn preview_batch(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<BatchPreview>(request).await?;
    if input.selected.is_empty()
        || input.selected.len() > 50
        || input
            .selected
            .iter()
            .map(|s| s.item_id)
            .collect::<BTreeSet<_>>()
            .len()
            != input.selected.len()
        || !(catalog::Fields {
            tags: Some(input.tags.clone()),
            ..Default::default()
        })
        .valid()
        || input
            .filter
            .as_deref()
            .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    edit_library(&mut tx, principal.user_id, input.library_id).await?;
    let (limit,pending):(i32,i64)=sqlx::query_as(
        "SELECT admin_batch,(SELECT count(*) FROM catalog_batch_previews
            WHERE actor=$1 AND created_at>=statement_timestamp()-interval '1 hour') FROM account_limits($1)",
    ).bind(principal.user_id).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if input.selected.len() > limit as usize {
        return Err(pg::Error::Quota("admin_batch", limit.into(), 1).into());
    }
    if pending >= 100 {
        return Err(pg::Error::Quota("batch_previews", 100, 3600).into());
    }
    let ids: Vec<_> = input.selected.iter().map(|s| s.item_id).collect();
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT item_id,revision,title FROM catalog_items WHERE library_id=$1 AND item_id=ANY($2)",
    )
    .bind(input.library_id)
    .bind(ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let mut targets = Vec::with_capacity(rows.len());
    for selected in input.selected {
        let (_, revision, title) = rows
            .iter()
            .find(|r| r.0 == selected.item_id)
            .ok_or(Problem::Missing)?;
        if *revision != selected.revision {
            return Err(Problem::Revision(*revision));
        }
        targets.push(BatchTarget {
            item_id: selected.item_id,
            revision: *revision,
            title: title.clone(),
        });
    }
    let snapshot = Batch {
        actor: principal.user_id,
        tags: input.tags,
        targets,
        filter: input.filter,
    };
    let (preview, expires): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "INSERT INTO catalog_batch_previews(actor,library_id,snapshot) VALUES($1,$2,$3)
         RETURNING preview_id,created_at+interval '1 hour'",
    )
    .bind(principal.user_id)
    .bind(input.library_id)
    .bind(SqlJson(&snapshot))
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"preview_id":preview,"expires_at":expires,"snapshot":snapshot,
        "count":snapshot.targets.len()}),
        ),
    ))
}

async fn enqueue_batch(
    conn: &mut sqlx::PgConnection,
    actor: Uuid,
    library: Uuid,
    snapshot: &Batch,
    previous: Option<Uuid>,
) -> Result<jobs::Job, Problem> {
    jobs::queue_lock(conn).await?;
    // A group or its limits may have changed since preview or a prior run.
    let (count, limit): (i64, i32) = sqlx::query_as(
        "SELECT count(*), (SELECT admin_batch FROM account_limits($1))
         FROM scan_jobs WHERE kind='catalog_batch' AND state IN ('queued','retry_wait')",
    )
    .bind(actor)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    if snapshot.targets.len() > limit as usize {
        return Err(pg::Error::Quota("admin_batch", limit.into(), 1).into());
    }
    if count >= 32 {
        return Err(pg::Error::Quota("batch_queue", 32, 2).into());
    }
    Ok(sqlx::query_as(
        "INSERT INTO scan_jobs(library_id,kind,mode,generation_spec,retry_of_job_id,priority)
         VALUES($1,'catalog_batch','tags',$2,$3,20) RETURNING *",
    )
    .bind(library)
    .bind(SqlJson(snapshot))
    .bind(previous)
    .fetch_one(conn)
    .await
    .map_err(pg::Error::from)?)
}

async fn submit_batch(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    Extension(request): Extension<RequestId>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let preview = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (library,SqlJson(snapshot),existing):(Uuid,SqlJson<Batch>,Option<Uuid>)=sqlx::query_as(
        "SELECT library_id,snapshot,job_id FROM catalog_batch_previews WHERE preview_id=$1 AND actor=$2
           AND created_at>=statement_timestamp()-interval '1 hour' FOR NO KEY UPDATE",
    ).bind(preview).bind(principal.user_id).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    edit_library(&mut tx, principal.user_id, library).await?;
    let result = if let Some(existing) = existing {
        job_access(&mut tx, &principal, existing).await?.value()
    } else {
        let job = enqueue_batch(&mut tx, principal.user_id, library, &snapshot, None).await?;
        sqlx::query("UPDATE catalog_batch_previews SET job_id=$2 WHERE preview_id=$1")
            .bind(preview)
            .bind(job.job_id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        store::audit(&mut tx,None,Some(principal.user_id),"catalog_batch_submitted",
            json!({"preview_id":preview,"job_id":job.job_id,"count":snapshot.targets.len(),"request_id":request.0})).await?;
        job.value()
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

async fn batch(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let job = job_access(&mut conn, &principal, id).await?;
    if job.kind != "catalog_batch" {
        return Err(Problem::Missing);
    }
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('job',$2::jsonb,'snapshot',j.generation_spec,
            'results',coalesce((SELECT jsonb_agg(to_jsonb(r)-'job_id' ORDER BY r.item_id) FROM catalog_batch_results r
             WHERE r.job_id=j.job_id),'[]')) FROM scan_jobs j WHERE j.job_id=$1",
    ).bind(id).bind(job.value()).fetch_one(&mut *conn).await.map_err(pg::Error::from)?))
}

async fn retry_batch(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let id = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let job = job_access(&mut tx, &principal, id).await?;
    if job.kind != "catalog_batch" {
        return Err(Problem::Missing);
    }
    let receipt = Receipt::new(
        &headers,
        &principal,
        "retryCatalogBatch",
        id.to_string(),
        catalog::digest(&()),
    )?;
    if let Some(result) = receipt.lookup(&mut tx).await? {
        return Ok((StatusCode::ACCEPTED, Json(result)));
    }
    if !matches!(job.state.as_str(), "cancelled" | "failed" | "succeeded") {
        return Err(Problem::Conflict);
    }
    let SqlJson(mut snapshot): SqlJson<Batch> =
        sqlx::query_scalar("SELECT generation_spec FROM scan_jobs WHERE job_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    let done:Vec<Uuid>=sqlx::query_scalar(
        "SELECT item_id FROM catalog_batch_results WHERE job_id=$1 AND state IN ('saved','revision_conflict')",
    ).bind(id).fetch_all(&mut *tx).await.map_err(pg::Error::from)?;
    snapshot
        .targets
        .retain(|entry| !done.contains(&entry.item_id));
    if snapshot.targets.is_empty() {
        return Err(Problem::Conflict);
    }
    // One retry per generation of a batch, regardless of device/key.
    let previous: Option<Uuid> = sqlx::query_scalar(
        "SELECT job_id FROM scan_jobs WHERE retry_of_job_id=$1 AND kind='catalog_batch' LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let result = if let Some(previous) = previous {
        job_access(&mut tx, &principal, previous).await?.value()
    } else {
        let retry = enqueue_batch(
            &mut tx,
            principal.user_id,
            job.library_id.ok_or(Problem::Missing)?,
            &snapshot,
            Some(id),
        )
        .await?;
        store::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "catalog_batch_retried",
            json!({"job_id":retry.job_id,"retry_of_job_id":id,"count":snapshot.targets.len()}),
        )
        .await?;
        retry.value()
    };
    receipt.save(&mut tx, &result).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}
