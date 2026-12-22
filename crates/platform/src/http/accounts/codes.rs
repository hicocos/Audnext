//! One admin ledger for registration invitations and membership renewal
//! codes. An ordinary page never includes a full, redeemable secret.
mod changes;
use super::{Api, Problem, admin, id, lock_admin_write, typed_input, uuid};
use crate::http::auth::single_header;
use crate::pg::{
    self,
    accounts::invites::{self as store, Issue, Progress},
    identity,
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderName, StatusCode},
    routing::{get, post},
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/codes", post(issue))
        .route("/api/v1/admin/codes/list", post(list))
        .route(
            "/api/v1/admin/codes/batches/{batch_id}/generate",
            post(super::invites::generate),
        )
        .route("/api/v1/admin/codes/reveal", post(reveal))
        .route("/api/v1/admin/codes/change", post(changes::change))
        .route("/api/v1/admin/codes/{code_id}/redemptions", get(history))
}

async fn issue(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Progress>), Problem> {
    let headers = request.headers().clone();
    let key = single_header(&headers, HeaderName::from_static("idempotency-key"))
        .ok()
        .flatten()
        .ok_or(Problem::Invalid)
        .and_then(uuid)?;
    let mut input = typed_input::<Issue>(request).await?;
    input.note = input.note.trim().to_owned();
    input.designated_username = input
        .designated_username
        .map(|v| v.trim().to_owned())
        .filter(|s| !s.is_empty());
    if !input.valid() || key.is_nil() {
        return Err(Problem::InvalidFields);
    }
    if let Some(until) = input.redeem_until {
        if until <= Utc::now() {
            return Err(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CODE_DEADLINE",
                "兑换截止时间必须晚于现在",
            ));
        }
        // Postgres timestamps have microsecond precision, including retries.
        input.redeem_until = chrono::DateTime::from_timestamp_micros(until.timestamp_micros());
    }
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    if input.kind == "invite"
        && let Some(name) = &input.designated_username
    {
        super::reject_han(name)?;
        if name.chars().count() < 6 {
            return Err(Problem::InvalidFields);
        }
        if identity::account(&mut tx, name).await?.is_some() {
            return Err(Problem::Domain(
                StatusCode::CONFLICT,
                "USERNAME_TAKEN",
                "用户名已注册，已有读者请使用续期码",
            ));
        }
    }
    let target = input.kind == "renewal" && input.designated_username.is_some();
    let result = store::issue(&mut tx, actor.user_id, key, input, &api.invite_key)
        .await
        .map_err(|err| match err {
            pg::Error::Missing if target => Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "RENEWAL_READER_NOT_FOUND",
                "请检查指定用户名，只有未停用且在服务期或宽限期内的限时读者可以兑换",
            ),
            other => other.into(),
        })?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(result)))
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Invite,
    Renewal,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Invite => "invite",
            Self::Renewal => "renewal",
        }
    }
    fn digest(self, raw: &str) -> Option<[u8; 32]> {
        match self {
            Self::Invite => super::invites::digest(raw).ok(),
            Self::Renewal => identity::renewal_digest(raw),
        }
    }
    fn recover(self, api: &Api, id: Uuid, hash: &[u8]) -> Option<String> {
        let value = match self {
            Self::Invite => identity::invitation_code(&api.invite_key, id),
            Self::Renewal => identity::renewal_code(&api.invite_key, id),
        };
        (self.digest(&value)?.as_slice() == hash).then_some(value)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    kind: Kind,
    q: Option<String>,
    status: Option<String>,
    batch_id: Option<Uuid>,
    page: i64,
    #[serde(default)]
    batches: bool,
}

// A submitted search can contain an entire credential. Pass it in the body
// and compare hashes. Never put a code in a URL, audit event or log field.
const FILTER:&str="WITH entries AS NOT MATERIALIZED (
    SELECT c.*,coalesce(g.name,l.name) AS group_name,
           coalesce(c.designated_username,CASE WHEN target.erased_at IS NULL THEN target.username END) AS target,
           creator.username AS issuer,
           c.cancelled_at IS NULL AND c.generated<c.quantity AS pending
    FROM membership_codes c
    LEFT JOIN access_groups g USING(group_id)
    LEFT JOIN libraries l ON l.library_id=c.library_id
    LEFT JOIN users target ON target.user_id=c.target_user_id
    JOIN users creator ON creator.user_id=c.created_by
    WHERE c.kind=$1 AND ($2::uuid IS NULL OR c.batch_id=$2)
), matching AS (
    SELECT * FROM entries c WHERE ($3::text IS NULL OR c.token_hash=$4 OR strpos(lower(concat_ws(' ',c.note,c.group_name,
        c.target,c.issuer,c.batch_id::text,c.code_id::text)),lower($3))>0
        OR (c.uses>0 AND CASE WHEN c.kind='renewal' THEN EXISTS (
         SELECT FROM renewal_redemptions r JOIN users u USING(user_id) WHERE r.voucher_id=c.code_id
            AND r.redeemed_at>=now()-interval '180 days' AND u.erased_at IS NULL AND strpos(lower(u.username),lower($3))>0
        ) ELSE EXISTS (
         SELECT FROM account_events e JOIN users u ON u.user_id=e.subject WHERE e.action='account_joined'
            AND e.details->>'invite_id'=c.code_id::text AND e.occurred_at>=now()-interval '180 days'
            AND u.erased_at IS NULL AND strpos(lower(u.username),lower($3))>0
        ) END))
)";

const SUMMARY: &str = "SELECT jsonb_build_object(
    'total',count(*),'active',count(*) FILTER(WHERE status='active'),
    'disabled',count(*) FILTER(WHERE status='disabled'),
    'used',count(*) FILTER(WHERE status='used'),
    'expired',count(*) FILTER(WHERE status='expired'),
    'revoked',count(*) FILTER(WHERE status='revoked'),
    'redemptions',coalesce(sum(uses),0),
    'matches',count(*) FILTER(WHERE $5::text IS NULL OR status=$5),
    'batches',count(DISTINCT batch_id) FILTER(WHERE $5::text IS NULL OR status=$5)
) FROM matching";
const PAGE: i64 = 20;
const INDIVIDUAL:&str="
    SELECT to_jsonb(x)-'token_hash',x.code_id,x.token_hash FROM (
        SELECT code_id,position,status,uses,max_uses,per_user_limit,revision,batch_id,quantity,generated,pending,
            created_by=$6 AS mine,issuer,kind,membership_days,group_name,note,expires_at,created_at,
            target,target_user_id IS NOT NULL AS restricted,token_hash
        FROM matching WHERE $5::text IS NULL OR status=$5
        ORDER BY batch_created_at DESC,batch_id,position LIMIT $7 OFFSET $8
    ) x";
// Search selects the matching batches. Show the entire batch's numbers
// so that an exact code search never understates the scope of a bulk action.
const BATCHES:&str="
    SELECT to_jsonb(x) FROM (
      SELECT batch_id,kind,min(note) AS note,min(group_name) AS group_name,min(target) AS target,
        bool_or(target_user_id IS NOT NULL) AS restricted,min(issuer) AS issuer,
        min(batch_created_at) AS created_at,min(expires_at) AS expires_at,min(membership_days) AS membership_days,
        min(quantity) AS quantity,min(generated) AS generated,bool_or(pending) AS pending,bool_or(created_by=$6) AS mine,
        count(*) AS total,count(*) FILTER(WHERE status='active') AS active,
        count(*) FILTER(WHERE status='disabled') AS disabled,count(*) FILTER(WHERE uses=0) AS unused,
        sum(uses) AS uses,sum(max_uses) AS capacity,
        min(max_uses) AS max_uses,min(per_user_limit) AS per_user_limit
      FROM entries WHERE batch_id IN (
        SELECT batch_id FROM matching WHERE $5::text IS NULL OR status=$5
        GROUP BY batch_id ORDER BY min(batch_created_at) DESC,batch_id LIMIT $7 OFFSET $8
      ) GROUP BY batch_id,kind ORDER BY created_at DESC,batch_id
    ) x";

async fn list(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let f = typed_input::<Filter>(request).await?;
    let term = f.q.as_deref().map(str::trim).filter(|v| !v.is_empty());
    if !(1..=100_000_000).contains(&f.page)
        || term.is_some_and(|v| v.chars().count() > 128 || v.contains('\0'))
        || !matches!(
            f.status.as_deref(),
            None | Some("active" | "disabled" | "revoked" | "expired" | "used")
        )
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = pg::catalog::read_snapshot(&mut conn).await?;
    let hash = term.and_then(|v| f.kind.digest(v));
    macro_rules! args {
        ($q:expr) => {
            $q.bind(f.kind.name())
                .bind(f.batch_id)
                .bind(term)
                .bind(hash.as_ref().map(|h| h.as_slice()))
                .bind(&f.status)
        };
    }
    let summary = format!("{FILTER} {SUMMARY}");
    let counts: Value = args!(sqlx::query_scalar(&summary))
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let total = counts[if f.batches { "batches" } else { "matches" }]
        .as_i64()
        .ok_or(pg::Error::Schema)?;
    let pages = (total + PAGE - 1) / PAGE;
    let page = f.page.min(pages.max(1));
    let sql = format!("{FILTER} {}", if f.batches { BATCHES } else { INDIVIDUAL });
    let rows: Vec<Value> = if f.batches {
        args!(sqlx::query_scalar(&sql))
            .bind(actor.user_id)
            .bind(PAGE)
            .bind((page - 1) * PAGE)
            .fetch_all(&mut *tx)
            .await
            .map_err(pg::Error::from)?
    } else {
        let data: Vec<(Value, Uuid, Vec<u8>)> = args!(sqlx::query_as(&sql))
            .bind(actor.user_id)
            .bind(PAGE)
            .bind((page - 1) * PAGE)
            .fetch_all(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        data.into_iter()
            .map(|(mut row, id, hash)| {
                let code = f.kind.recover(&api, id, &hash);
                row["suffix"] = json!(code.as_ref().map(|v| &v[v.len() - 4..]));
                row
            })
            .collect()
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(
        json!({"items":rows,"page":page,"total":total,"total_pages":pages,"statistics":counts}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reveal {
    kind: Kind,
    ids: Option<Vec<Uuid>>,
    batch_id: Option<Uuid>,
    after: Option<i64>,
}

fn valid_selection(ids: Option<&[Uuid]>, batch: Option<Uuid>) -> bool {
    match (ids, batch) {
        (Some(items), None) => {
            !items.is_empty()
                && items.len() <= store::PAGE as usize
                && items.iter().collect::<std::collections::HashSet<_>>().len() == items.len()
        }
        (None, Some(_)) => true,
        _ => false,
    }
}

async fn reveal(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Reveal>(request).await?;
    if !valid_selection(input.ids.as_deref(), input.batch_id)
        || input
            .after
            .is_some_and(|v| v < 0 || input.batch_id.is_none())
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, _) = admin(&api, &headers, true).await?;
    let mut rows: Vec<(Uuid, i64, Vec<u8>)> = sqlx::query_as(
        "SELECT code_id,position,token_hash FROM membership_codes
         WHERE kind=$1 AND (code_id=ANY($2) OR batch_id=$3) AND status='active'
         AND position>$4 ORDER BY batch_created_at DESC,batch_id,position LIMIT $5",
    )
    .bind(input.kind.name())
    .bind(input.ids.as_deref())
    .bind(input.batch_id)
    .bind(input.after.unwrap_or_default())
    .bind(store::PAGE + 1)
    .fetch_all(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    if input
        .ids
        .as_ref()
        .is_some_and(|ids| ids.len() != rows.len())
    {
        return Err(Problem::Conflict);
    }
    let next = if rows.len() > store::PAGE as usize {
        rows.pop();
        rows.last().map(|v| v.1)
    } else {
        None
    };
    let mut values = vec![];
    for (id, _, hash) in rows {
        let code = input.kind.recover(&api, id, &hash).ok_or(Problem::Domain(
            StatusCode::CONFLICT,
            "CODE_NOT_RECOVERABLE",
            "历史码或密钥已更换，无法重新显示，请使用首次保存的原码",
        ))?;
        values.push(json!({"code_id":id,"code":code}));
    }
    Ok(Json(json!({"items":values,"next_after":next})))
}

#[derive(Deserialize)]
struct History {
    kind: Kind,
    page: i64,
}
async fn history(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<History>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let code = id(path)?;
    let Query(h) = query.map_err(|_| Problem::Invalid)?;
    if !(1..=10_000).contains(&h.page) {
        return Err(Problem::Invalid);
    }
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let source=match h.kind{
        Kind::Invite=>"SELECT e.occurred_at AS redeemed_at,CASE WHEN u.erased_at IS NULL THEN u.username END AS username,
                     'registration' AS source,NULL::timestamptz AS previous_expiry,NULL::timestamptz AS membership_expires_at
                     FROM account_events e JOIN users u ON u.user_id=e.subject
                     WHERE e.action='account_joined' AND e.details->>'invite_id'=$1::uuid::text
                       AND e.occurred_at>=statement_timestamp()-interval '180 days' ORDER BY e.event_id DESC",
        Kind::Renewal=>"SELECT r.redeemed_at,CASE WHEN u.erased_at IS NULL THEN u.username END AS username,
                       r.source,r.previous_expiry,r.membership_expires_at
                       FROM renewal_redemptions r JOIN users u USING(user_id)
                       WHERE r.voucher_id=$1 AND r.redeemed_at>=statement_timestamp()-interval '180 days'
                       ORDER BY r.redeemed_at DESC,r.redemption_id",
    };
    let rows:Value=sqlx::query_scalar(&format!(
        "WITH receipts AS ({source})
         SELECT jsonb_build_object('total',(SELECT count(*) FROM receipts),
               'items',coalesce((SELECT jsonb_agg(to_jsonb(d)) FROM (SELECT * FROM receipts LIMIT 20 OFFSET $2) d),'[]'))
         FROM membership_codes WHERE code_id=$1 AND kind=$3"
    )).bind(code).bind((h.page-1)*20).bind(h.kind.name())
        .fetch_optional(&mut *conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    Ok(Json(rows))
}
