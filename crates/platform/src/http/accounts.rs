use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, Postgres, pool::PoolConnection};
use uuid::Uuid;

use super::{
    Problem,
    auth::{Api, credential_digest, length, uuid},
    catalog::{Page, PageQuery, library_cursor, page, page_query},
    input::typed_input,
};
use crate::pg::{
    self, accounts as store,
    identity::{self, Library, Principal},
};

mod audit;
mod avatar;
mod codes;
pub(super) use avatar::jpeg_response;
mod directories;
mod email;
mod entity_avatars;
mod feedback;
mod groups;
pub(super) mod invites;
mod mail_templates;
mod membership;
mod messages;
mod operations;
mod plugins;
mod renewal;
mod smtp;

const MIN_NEW_PASSWORD_CHARS: usize = 12;
const MIN_RESET_PASSWORD_CHARS: usize = 9;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/site", get(site))
        .route("/api/v1/auth/setup", post(setup))
        .merge(invites::routes())
        .merge(codes::routes())
        .merge(avatar::routes())
        .merge(entity_avatars::routes())
        .route("/api/v1/auth/recover", post(recover))
        .route("/api/v1/me", get(me))
        .route("/api/v1/me/password", post(password))
        .route("/api/v1/me/logout-others", post(logout_others))
        .route("/api/v1/me/preferences", put(preferences))
        .route("/api/v1/me/closure", post(closure))
        .merge(audit::routes())
        .merge(directories::routes())
        .route("/api/v1/me/export", get(export_status).post(export_request))
        .route("/api/v1/me/export/{export_id}", get(export_download))
        .route("/api/v1/me/export/{export_id}/next", post(export_next))
        .merge(email::routes())
        .merge(groups::routes())
        .merge(feedback::routes())
        .merge(mail_templates::routes())
        .merge(membership::routes())
        .merge(messages::routes())
        .merge(renewal::routes())
        .merge(operations::routes())
        .merge(plugins::routes())
        .merge(smtp::routes())
        .route("/api/v1/admin/rules", get(admin_rules).put(change_rules))
        .route("/api/v1/admin/libraries", get(admin_libraries))
        .route("/api/v1/admin/libraries/{library_id}", get(admin_library))
        .route("/api/v1/admin/users", get(users))
        .route("/api/v1/admin/users/{user_id}/state", put(user_state))
        .route(
            "/api/v1/admin/users/{user_id}/grants/{library_id}",
            put(grant),
        )
        .route(
            "/api/v1/admin/users/{user_id}/download-groups/{library_id}",
            put(download_group),
        )
        .route("/api/v1/admin/users/{user_id}/recovery", post(mint_reset))
        .route(
            "/api/v1/admin/users/{user_id}/closure",
            post(decide_closure),
        )
        .route(
            "/api/v1/admin/users/{user_id}/revoke-devices",
            post(revoke_user_devices),
        )
        .route("/api/v1/items/{item_id}/publication", put(publication))
        .route(
            "/api/v1/me/downloads/{version_id}",
            axum::routing::delete(release_download),
        )
}

pub(super) async fn admin(
    api: &Api,
    headers: &HeaderMap,
    write: bool,
) -> Result<(PoolConnection<Postgres>, Principal), Problem> {
    let (conn, principal, _) = api.authenticate(headers, write, false).await?;
    if !principal.is_operator {
        return Err(Problem::Forbidden);
    }
    Ok((conn, principal))
}

pub(super) async fn lock_admin_write(
    api: &Api,
    conn: &mut sqlx::PgConnection,
    headers: &HeaderMap,
    principal: &Principal,
) -> Result<(), Problem> {
    if !api.lock_write(conn, headers, principal).await?.is_operator {
        return Err(Problem::Forbidden);
    }
    Ok(())
}

fn id(path: Result<Path<String>, PathRejection>) -> Result<Uuid, Problem> {
    uuid(&path.map_err(|_| Problem::Invalid)?.0)
}

pub(super) fn reject_han(value: &str) -> Result<(), Problem> {
    use icu_properties::{CodePointMapData, props::Script};
    let scripts = CodePointMapData::<Script>::new();
    if value.chars().any(|c| scripts.get(c) == Script::Han) {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "HAN_CHARACTERS_NOT_ALLOWED",
            "用户名和密码不能包含中文",
        ));
    }
    Ok(())
}

fn password_fields(username: &str, password: &str, minimum: usize) -> bool {
    length(username, 128)
        && !username.contains(['\n', '\r'])
        && length(password, 1024)
        && password.chars().count() >= minimum
        && !password.contains(['\n', '\r'])
}

async fn site(State(api): State<Api>) -> Result<Json<Value>, Problem> {
    #[derive(sqlx::FromRow)]
    struct Site {
        #[sqlx(flatten)]
        rules: store::Rules,
        registration_email_required: bool,
        initialized: bool,
        telegram_bot: Option<String>,
        telegram_service: Option<String>,
        telegram_registration: bool,
        book_requests: bool,
        #[sqlx(flatten)]
        geetest: super::geetest::Settings,
    }

    // One snapshot for the public registration and challenge policy.
    // Avoid loading even the sealed profiles when the provider is disabled.
    let mut conn = api.runtime.pg().acquire().await?;
    let settings: Site = sqlx::query_as(
        "SELECT r.version,r.name,r.announcement,r.help,r.contact,r.registration,r.maintenance,
                EXISTS (SELECT FROM administrator_initialization) AS initialized,
                r.scanner_parse_subtitle,r.default_group_id,s.registration_email_required,
                t.running AND coalesce((t.menu#>>'{services,requests}')::boolean,true) AS book_requests,
                CASE WHEN t.enabled THEN t.username END AS telegram_bot,
                CASE WHEN t.running THEN t.username END AS telegram_service,
                r.registration<>'closed' AND NOT r.maintenance AND NOT EXISTS (
                    SELECT FROM jsonb_array_elements(t.menu->'buttons') b
                    WHERE b->>'id'='register' AND b->>'enabled'='false'
                ) AS telegram_registration,
                g.revision,g.enabled,g.policy,CASE WHEN g.enabled THEN g.profiles ELSE '{}'::jsonb END AS profiles
         FROM site_rules r JOIN smtp_settings s USING(singleton) JOIN geetest_settings g USING(singleton) JOIN telegram_settings t USING(singleton)",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    let mut site = settings.rules.public();
    site["setup_required"] = json!(api.web_setup && !settings.initialized);
    site["recent_item_sort"] = json!(true);
    site["track_favorites"] = json!(true);
    site["collection_tracks"] = json!(true);
    site["site_messages"] = json!(true);
    if settings.book_requests {
        site["book_requests"] = json!(true);
    }
    if let Some(bot) = settings.telegram_service {
        site["telegram_service"] = json!(bot);
        site["telegram_registration"] = json!(settings.telegram_registration);
    }
    if let Some(bot) = settings.telegram_bot {
        site["telegram_bot"] = json!(bot);
    }
    super::media_access::site(&mut conn, &mut site).await?;
    site["registration_email_required"] = json!(settings.registration_email_required);
    if let Some(policy) = settings.geetest.public()? {
        site["geetest"] = policy;
    }
    Ok(Json(site))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    username: String,
    password: String,
    site_name: Option<String>,
}

async fn setup(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    const COMPLETE: Problem = Problem::Domain(
        StatusCode::CONFLICT,
        "SETUP_COMPLETE",
        "管理员已创建，请直接登录",
    );
    api.check_origin(request.headers())?;
    if !api.web_setup {
        return Err(COMPLETE);
    }
    let input = typed_input::<Setup>(request).await?;
    let username = input.username.trim();
    let title = input.site_name.as_deref().map(str::trim);
    if !password_fields(username, &input.password, MIN_NEW_PASSWORD_CHARS)
        || username.chars().any(char::is_control)
        || title.is_some_and(|value| !length(value, 100) || value.chars().any(char::is_control))
    {
        return Err(Problem::InvalidFields);
    }
    let pg = api.runtime.pg();
    // Skip password work once installed. The database function also checks
    // atomically, including when a CLI bootstrap races this request.
    if sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM administrator_initialization)")
        .fetch_one(&mut *pg.acquire().await?)
        .await
        .map_err(pg::Error::from)?
    {
        return Err(COMPLETE);
    }
    let hash = api.hash(input.password).await?;
    let created = sqlx::query_scalar::<_, bool>("SELECT initialize_administrator($1,$2,$3)")
        .bind(username)
        .bind(hash)
        .bind(title)
        .fetch_one(&mut *pg.acquire().await?)
        .await
        .map_err(pg::Error::from)?;
    if !created {
        return Err(COMPLETE);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    geetest: Option<crate::http::geetest::Proof>,
    username: String,
    password: String,
    code: String,
}

async fn recover(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    api.check_origin(request.headers())?;
    let input = typed_input::<Proof>(request).await?;
    reject_han(&input.password)?;
    if !password_fields(&input.username, &input.password, MIN_RESET_PASSWORD_CHARS) {
        return Err(Problem::InvalidFields);
    }
    let gate = api
        .guard(
            crate::http::geetest::Scene::Recover,
            "recover",
            &input.username,
            input.geetest,
        )
        .await;
    let challenge = match gate {
        Err(required @ Problem::Domain(_, "GEETEST_REQUIRED", _)) => Some(required),
        other => {
            other?;
            None
        }
    };
    let proof = credential_digest(&input.code).map_err(|e| challenge.unwrap_or(e))?;
    let account = {
        let mut conn = api.runtime.pg().acquire().await?;
        let account = identity::account(&mut conn, &input.username)
            .await?
            .filter(|account| account.active)
            .ok_or(challenge.unwrap_or(Problem::Unauthorized))?;
        if let Some(required) = challenge {
            // A valid reset code establishes identity before the exemption.
            // change_password still consumes the code atomically under lock.
            let valid_code: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM account_tokens WHERE user_id=$1 AND token_hash=$2
                  AND purpose='password' AND expires_at>clock_timestamp())",
            )
            .bind(account.user_id)
            .bind(proof.as_slice())
            .fetch_one(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
            if !account.is_operator || !valid_code {
                return Err(required);
            }
        }
        account
    };
    let hash = api.hash(input.password).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, account.user_id).await?;
    if let Some(required) = challenge {
        let operator: bool = sqlx::query_scalar("SELECT is_operator FROM users WHERE user_id=$1")
            .bind(account.user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        if !operator {
            return Err(required);
        }
    }
    store::change_password(&mut tx, account.user_id, None, Some(&proof), &hash).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let data: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('username',username,'administrator',is_operator,'preferences',preferences,
          'limits',(SELECT to_jsonb(l) FROM account_limits($1) l),
          'avatar_id',(SELECT avatar_id FROM account_avatars WHERE user_id=$1),
          'closure_requested_at',closure_requested_at,'closure_decided_at',closure_decided_at,
          'can_scan',EXISTS(SELECT FROM library_grants WHERE user_id=$1 AND can_manage),
          'can_operate',EXISTS(SELECT FROM library_grants WHERE user_id=$1
            AND (can_manage OR coalesce(can_edit,false) OR coalesce(can_publish,false))))
         FROM users WHERE user_id=$1",
    ).bind(principal.user_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Password {
    current_password: String,
    new_password: String,
}

async fn password(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Password>(request).await?;
    change_password(
        &api,
        &headers,
        input.current_password,
        input.new_password,
        None,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn change_password(
    api: &Api,
    headers: &HeaderMap,
    current_password: String,
    new_password: String,
    abs_refresh: Option<&pg::identity::Credential>,
) -> Result<Option<pg::identity::Issued>, Problem> {
    use pg::identity::{self, SignIn, SignInChannel};
    let (mut conn, principal, _) = api.authenticate(headers, true, false).await?;
    let username: String = sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
        .bind(principal.user_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    reject_han(&new_password)?;
    if !length(&current_password, 1024)
        || !password_fields(&username, &new_password, MIN_NEW_PASSWORD_CHARS)
    {
        return Err(Problem::InvalidFields);
    }
    store::auth_budget(&mut conn, "recover", &username).await?;
    drop(conn);
    let verified = match api.verify(&username, current_password).await {
        Ok(account) => Ok((account, api.hash(new_password).await?)),
        Err(Problem::Unauthorized) => Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CURRENT_PASSWORD_INCORRECT",
            "当前密码不正确，请重新输入",
        )),
        Err(error) => return Err(error),
    };
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, headers, &principal).await?;
    let (account, hash) = verified?;
    if let Some(credential) = abs_refresh
        && identity::abs_refresh_login(&mut tx, credential).await?
            != (principal.user_id, principal.device_id, principal.family_id)
    {
        return Err(Problem::Unauthorized);
    }
    store::change_password(
        &mut tx,
        principal.user_id,
        Some(&account.password_hash),
        None,
        &hash,
    )
    .await?;
    if api.is_audiobookshelf() {
        // An ABS client may have no persistent installation identifier.
        // Do not leave invalidated devices occupying its remaining slots.
        let keep = abs_refresh.map(|_| principal.device_id);
        sqlx::query(
            "UPDATE devices SET revoked_at=clock_timestamp()
                    WHERE user_id=$1 AND plugin_id='audiobookshelf' AND revoked_at IS NULL
                      AND device_id IS DISTINCT FROM $2",
        )
        .bind(principal.user_id)
        .bind(keep)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    }
    let issued = if abs_refresh.is_some() {
        let account = identity::Account {
            password_hash: hash,
            ..account
        };
        let config = api.runtime.config();
        Some(
            identity::login(
                &mut tx,
                SignIn {
                    account: &account,
                    device_id: Some(principal.device_id),
                    device_name: "Audiobookshelf",
                    channel: SignInChannel::Audiobookshelf(identity::AbsDevice::Shared),
                    telegram: None,
                    access_ttl: config.access_ttl,
                    family_ttl: config.refresh_ttl,
                },
            )
            .await?,
        )
    } else {
        None
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(issued)
}

async fn logout_others(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::invalidate(&mut tx, principal.user_id, Some(principal.device_id)).await?;
    sqlx::query("UPDATE devices SET revoked_at=clock_timestamp() WHERE user_id=$1 AND device_id<>$2 AND revoked_at IS NULL")
        .bind(principal.user_id).bind(principal.device_id).execute(&mut *tx).await.map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        Some(principal.user_id),
        Some(principal.user_id),
        "other_devices_revoked",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    theme: String,
    font_size: u32,
}

async fn preferences(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Preferences>(request).await?;
    if !matches!(input.theme.as_str(), "system" | "light" | "dark")
        || !(80..=150).contains(&input.font_size)
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let output = json!(input);
    sqlx::query(
        "UPDATE users SET preferences=$2 WHERE user_id=$1 AND preferences IS DISTINCT FROM $2",
    )
    .bind(principal.user_id)
    .bind(&output)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(output))
}

async fn closure(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let changed = sqlx::query(
        "UPDATE users SET closure_requested_at=clock_timestamp(),closure_decided_at=NULL
         WHERE user_id=$1 AND disabled_at IS NULL AND (closure_requested_at IS NULL OR closure_decided_at IS NOT NULL)",
    ).bind(principal.user_id).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
    if changed == 1 {
        store::audit(
            &mut tx,
            Some(principal.user_id),
            Some(principal.user_id),
            "closure_requested",
            json!({}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_rules(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<store::Rules>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(store::rules(&mut conn).await?))
}

async fn change_rules(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<store::Rules>, Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let rules = typed_input::<store::Rules>(request).await?;
    if !rules.valid() {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let saved = store::update_rules(&mut tx, principal.user_id, rules, request_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(saved))
}

async fn admin_libraries(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<Library>>, Problem> {
    let PageQuery { limit, cursor } = page_query(query)?;
    let after = cursor.as_deref().map(library_cursor).transpose()?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let rows = sqlx::query_as::<_,Library>(
        "SELECT library_id,name,availability FROM libraries
         WHERE ($1::text IS NULL OR (normalize(name,NFC) COLLATE public.library_name_order,library_id)>
           (normalize($1,NFC) COLLATE public.library_name_order,$2::uuid))
         ORDER BY normalize(name,NFC) COLLATE public.library_name_order,library_id LIMIT $3",
    ).bind(after.map(|(name,_)|name)).bind(after.map(|(_,id)|id)).bind((limit+1) as i64)
        .fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(page(rows, limit, |library| {
        format!("l2.{}.{}", library.library_id, library.name)
    })))
}

async fn admin_library(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Library>, Problem> {
    let id = id(path)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let row =
        sqlx::query_as("SELECT library_id,name,availability FROM libraries WHERE library_id=$1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
    Ok(Json(row))
}

#[derive(Deserialize)]
struct After {
    after: Option<Uuid>,
}

#[derive(Deserialize)]
struct UserListQuery {
    after: Option<Uuid>,
    q: Option<String>,
    group_id: Option<Uuid>,
    status: Option<String>,
    #[serde(default)]
    include_groups: bool,
    #[serde(default)]
    include_membership: bool,
}

async fn users(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<UserListQuery>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let search = page.q.as_deref().filter(|q| !q.is_empty());
    if search.is_some_and(|q| !length(q, 128))
        || !matches!(
            page.status.as_deref(),
            None | Some(
                "disabled"
                    | "closure"
                    | "limited"
                    | "admin"
                    | "operator"
                    | "noRead"
                    | "telegramBlocked"
                    | "telegramCommunity"
            )
        )
    {
        return Err(Problem::Invalid);
    }
    let items = sqlx::query_scalar(
        "SELECT jsonb_build_object('user_id',u.user_id,'username',u.username,'administrator',u.is_operator,
          'disabled_at',u.disabled_at,'closure_requested_at',u.closure_requested_at,'closure_decided_at',u.closure_decided_at,
          'devices',(SELECT count(*) FROM devices d WHERE d.user_id=u.user_id AND d.revoked_at IS NULL),
          'active_playback',(SELECT count(*) FROM playback_sessions s WHERE s.user_id=u.user_id AND NOT s.closed
                              AND least(s.active_until,s.sync_deadline_at)>statement_timestamp()),
          'active_downloads',(SELECT count(*) FROM active_account_downloads d WHERE d.user_id=u.user_id),
          'grants',(SELECT COALESCE(jsonb_agg((to_jsonb(g)-'user_id') || jsonb_build_object(
              'download_group_member',d.user_id IS NOT NULL,
              'can_download',g.can_read AND d.user_id IS NOT NULL AND u.disabled_at IS NULL
          ) ORDER BY g.library_id),'[]') FROM library_grants g LEFT JOIN library_downloaders d USING(user_id,library_id)
          WHERE g.user_id=u.user_id)) ||
         CASE WHEN NOT u.is_operator AND EXISTS (SELECT FROM telegram_settings WHERE bot_id IS NOT NULL)
         THEN jsonb_build_object(
            'telegram_binding',(SELECT b.flow_id FROM telegram_registrations b WHERE b.user_id=u.user_id),
            'telegram_frozen',NOT telegram_access_allowed(u.user_id)
         ) || COALESCE((SELECT jsonb_build_object(
              'telegram_missing',b.community_missing,
              'telegram_grace_until',b.community_grace_until,
              'telegram_frozen_at',b.community_frozen_at,
              'telegram_delete_at',b.community_delete_at,
              'telegram_check_failed',b.community_failed_at IS NOT NULL)
            FROM telegram_registrations b WHERE b.user_id=u.user_id AND b.community_missing<>0),
            '{}'::jsonb)
         ELSE '{}'::jsonb END ||
         CASE WHEN $4 THEN jsonb_build_object(
            'groups',(SELECT COALESCE(jsonb_agg(jsonb_build_object('group_id',a.group_id,'name',a.name)
                ORDER BY a.name,a.group_id),'[]') FROM access_groups a JOIN access_group_members m USING(group_id)
                WHERE m.user_id=u.user_id),
            'individual_grants',(SELECT COALESCE(jsonb_agg(CASE WHEN i.user_id IS NOT NULL THEN
                (to_jsonb(i)-'user_id'-'assigned') || jsonb_build_object('download_group_member',i.can_download,
                'can_download',i.can_download AND u.disabled_at IS NULL)
                ELSE (to_jsonb(g)-'user_id') || jsonb_build_object('download_group_member',d.user_id IS NOT NULL,
                'can_download',g.can_read AND d.user_id IS NOT NULL AND u.disabled_at IS NULL) END
                ORDER BY g.library_id),'[]')
                FROM library_grants g LEFT JOIN library_downloaders d USING(user_id,library_id)
                LEFT JOIN individual_grants i USING(user_id,library_id)
                WHERE g.user_id=u.user_id AND COALESCE(i.assigned,true))
         ) ELSE '{}'::jsonb END ||
         CASE WHEN $3 THEN jsonb_build_object(
          'membership_expires_at',u.membership_expires_at,'grace_ends_at',u.membership_expires_at+interval '168 hours',
          'membership_status',CASE WHEN u.membership_expires_at IS NULL THEN 'permanent'
            WHEN u.membership_expires_at>statement_timestamp() THEN 'active'
            WHEN u.membership_expires_at+interval '168 hours'>statement_timestamp() THEN 'grace'
            ELSE 'expired' END)
         ELSE '{}'::jsonb END
         FROM users u WHERE erased_at IS NULL AND ($1::uuid IS NULL OR user_id>$1)
           AND ($2::text IS NULL OR strpos(lower(u.username),lower($2))>0)
           AND ($5::uuid IS NULL OR EXISTS (SELECT FROM access_group_members m WHERE m.user_id=u.user_id AND m.group_id=$5))
           AND CASE $6::text
             WHEN 'disabled' THEN u.disabled_at IS NOT NULL
             WHEN 'closure' THEN u.closure_requested_at IS NOT NULL AND u.closure_decided_at IS NULL
             WHEN 'limited' THEN u.membership_expires_at IS NOT NULL
             WHEN 'admin' THEN u.is_operator
             WHEN 'operator' THEN NOT u.is_operator AND EXISTS (
               SELECT FROM library_grants g WHERE g.user_id=u.user_id AND (g.can_manage OR g.can_edit OR g.can_publish))
             WHEN 'telegramBlocked' THEN NOT u.is_operator AND u.disabled_at IS NULL AND NOT telegram_access_allowed(u.user_id)
               AND NOT EXISTS (SELECT FROM telegram_registrations b WHERE b.user_id=u.user_id)
             WHEN 'telegramCommunity' THEN NOT u.is_operator AND u.disabled_at IS NULL
               AND EXISTS (SELECT FROM telegram_registrations b WHERE b.user_id=u.user_id AND b.community_missing<>0)
             WHEN 'noRead' THEN NOT EXISTS (SELECT FROM library_grants g WHERE g.user_id=u.user_id AND g.can_read)
             ELSE true END
         ORDER BY user_id LIMIT 50",
    ).bind(page.after).bind(search).bind(page.include_membership).bind(page.include_groups).bind(page.group_id).bind(page.status).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(items))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountState {
    disabled: bool,
}

async fn user_state(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let input = typed_input::<AccountState>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let account = store::lock_account(&mut tx, user).await?;
    if account.operator || account.erased {
        return Err(Problem::Forbidden);
    }
    if account.disabled != input.disabled {
        sqlx::query(
            "UPDATE users SET disabled_at=CASE WHEN $2 THEN clock_timestamp() ELSE NULL END WHERE user_id=$1",
        ).bind(user).bind(input.disabled).execute(&mut *tx).await.map_err(pg::Error::from)?;
        // Manual suspension cancels an automatic erasure. On restoration
        // check again before making this binding eligible for a new timer.
        sqlx::query(
            "UPDATE telegram_registrations SET community_next_at=clock_timestamp(),
             community_verified_at=NULL,community_delete_at=NULL,community_failed_at=NULL,community_grace_until=NULL,
             community_missing=CASE WHEN community_frozen_at IS NULL THEN 0 ELSE community_missing END
             WHERE user_id=$1 AND community_next_at IS NOT NULL",
        )
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if input.disabled {
            store::invalidate(&mut tx, user, None).await?;
            sqlx::query("DELETE FROM account_tokens WHERE user_id=$1")
                .bind(user)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
        }
        store::audit(
            &mut tx,
            Some(user),
            Some(principal.user_id),
            if input.disabled {
                "account_disabled"
            } else {
                "account_restored"
            },
            json!({"request_id":request_id}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    read: bool,
    play: bool,
    #[serde(default)]
    download: bool,
    edit: bool,
    manage: bool,
    publish: bool,
}

async fn grant(
    State(api): State<Api>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let Path((user, library)) = path.map_err(|_| Problem::Invalid)?;
    let (user, library) = (uuid(&user)?, uuid(&library)?);
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let input = typed_input::<Grant>(request).await?;
    if input.download || (input.play && !input.read) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    if store::lock_account(&mut tx, user).await?.erased {
        return Err(Problem::Missing);
    }
    store::require_library(&mut tx, library).await?;
    let covered = sqlx::query(
        "UPDATE individual_grants SET assigned=true,can_read=$3,can_play=$4,can_edit=$5,can_manage=$6,can_publish=$7,
            can_download=can_download AND $3 WHERE user_id=$1 AND library_id=$2"
    ).bind(user).bind(library).bind(input.read).bind(input.play).bind(input.edit).bind(input.manage).bind(input.publish)
        .execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected()>0;
    if covered {
        store::groups::refresh(&mut tx, &[user]).await?;
    } else {
        sqlx::query("INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_edit,can_manage,can_publish)
          VALUES($1,$2,$3,$4,$5,$6,$7)
          ON CONFLICT(user_id,library_id) DO UPDATE SET can_read=$3,can_play=$4,can_edit=$5,can_manage=$6,can_publish=$7")
        .bind(user).bind(library).bind(input.read).bind(input.play).bind(input.edit).bind(input.manage).bind(input.publish)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    }
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        "library_grant_changed",
        json!({"library_id":library,"rights":input,"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadGroup {
    enabled: bool,
}

async fn download_group(
    State(api): State<Api>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let Path((user, library)) = path.map_err(|_| Problem::Invalid)?;
    let (user, library) = (uuid(&user)?, uuid(&library)?);
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let input = typed_input::<DownloadGroup>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    store::lock_user(&mut tx, user).await?;
    store::require_library(&mut tx, library).await?;
    let (active, can_read,covered): (bool, bool,bool) = sqlx::query_as(
        "SELECT u.disabled_at IS NULL, COALESCE(i.can_read,g.can_read,false),i.user_id IS NOT NULL FROM users u
         LEFT JOIN library_grants g ON g.user_id=u.user_id AND g.library_id=$2
         LEFT JOIN individual_grants i ON i.user_id=u.user_id AND i.library_id=$2
         WHERE u.user_id=$1 AND u.erased_at IS NULL",
    )
    .bind(user)
    .bind(library)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if input.enabled && (!active || !can_read) {
        return Err(Problem::Forbidden);
    }
    let changed = if covered {
        let changed=sqlx::query("UPDATE individual_grants SET can_download=$3 WHERE user_id=$1 AND library_id=$2 AND can_download<>$3")
            .bind(user).bind(library).bind(input.enabled).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
        if changed > 0 {
            store::groups::refresh(&mut tx, &[user]).await?;
        }
        changed
    } else {
        let statement = if input.enabled {
            "INSERT INTO library_downloaders(user_id,library_id) VALUES($1,$2) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM library_downloaders WHERE user_id=$1 AND library_id=$2"
        };
        sqlx::query(statement)
            .bind(user)
            .bind(library)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?
            .rows_affected()
    };
    if changed == 1 {
        store::audit(
            &mut tx,
            Some(user),
            Some(principal.user_id),
            "download_group_changed",
            json!({"library_id":library,"enabled":input.enabled,"request_id":request_id}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_user_devices(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let user = id(path)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let account = store::lock_account(&mut tx, user).await?;
    if account.operator || account.erased {
        return Err(Problem::Forbidden);
    }
    store::invalidate(&mut tx, user, None).await?;
    sqlx::query(
        "UPDATE devices SET revoked_at=clock_timestamp() WHERE user_id=$1 AND revoked_at IS NULL",
    )
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        "administrator_revoked_devices",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mint_reset(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let user = id(path)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let code = store::mint_password_reset_in(&mut tx, user, Some(principal.user_id)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"code":code,"expires_in_seconds":1800})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClosureDecision {
    erase: bool,
}

async fn decide_closure(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let decision = typed_input::<ClosureDecision>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let processed: bool = sqlx::query_scalar("SELECT decide_account_closure($1,$2)")
        .bind(user)
        .bind(decision.erase)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if !processed {
        return Err(Problem::Conflict);
    }
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        if decision.erase {
            "closure_erased"
        } else {
            "closure_declined"
        },
        json!({"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    hidden: Option<bool>,
    action: Option<operations::PublicationAction>,
    revision: i64,
}

async fn publication(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let item = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let input = typed_input::<Publication>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (revision, allowed, visible, current, ready): (i64,bool,bool,String,bool) = sqlx::query_as(
        "SELECT i.revision,COALESCE(g.can_publish,g.can_manage),g.can_read AND NOT i.hidden,
            i.publication,(i.snapshot_only AND snapshot.state='installed') IS TRUE
            OR coalesce(l.state='available' AND r.availability='online' AND i.version_id IS NOT NULL,false)
         FROM catalog_items i JOIN library_grants g USING(library_id)
         LEFT JOIN scan_locations l USING(item_id) LEFT JOIN library_roots r USING(root_id)
         LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id
         WHERE i.item_id=$1 AND g.user_id=$2 FOR NO KEY UPDATE OF i",
    ).bind(item).bind(principal.user_id).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    if !allowed {
        return Err(if visible {
            Problem::Forbidden
        } else {
            Problem::Missing
        });
    }
    if revision != input.revision {
        return Err(Problem::Revision(revision));
    }
    use operations::PublicationAction::{Hide, Publish, Remove, Restore};
    let action = match (input.action, input.hidden) {
        (Some(action), None) => action,
        (None, Some(true)) => Hide,
        (None, Some(false)) => Publish,
        _ => return Err(Problem::InvalidFields),
    };
    let next = match action {
        Publish if current == "removed" || current == "draft" && !ready => {
            return Err(Problem::Conflict);
        }
        Publish => "published",
        Hide if current == "draft" || current == "removed" => return Err(Problem::Conflict),
        Hide => "hidden",
        Remove => "removed",
        Restore if current == "removed" => "draft",
        Restore if current == "hidden" => "published",
        Restore => return Err(Problem::Conflict),
    };
    let hidden = next != "published";
    let revision: i64 = sqlx::query_scalar("UPDATE catalog_items SET publication=$2,hidden=$3,revision=revision+1 WHERE item_id=$1 RETURNING revision")
        .bind(item).bind(next).bind(hidden).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "publication_changed",
        json!({"item_id":item,"hidden":hidden,"revision":revision,"previous":current,"publication":next,"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(
        json!({"item_id":item,"hidden":hidden,"revision":revision,"publication":next}),
    ))
}

async fn export_request(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), Problem> {
    queue_export(&api, &headers, None).await
}

async fn export_next(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    queue_export(&api, &headers, Some(id(path)?)).await
}

async fn queue_export(
    api: &Api,
    headers: &HeaderMap,
    previous: Option<Uuid>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let (mut conn, principal, _) = api.authenticate(headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, headers, &principal).await?;
    let user = principal.user_id;
    sqlx::query("DELETE FROM account_exports WHERE user_id=$1 AND expires_at<=clock_timestamp()")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT export_id FROM account_exports
         WHERE user_id=$1 AND ($2::uuid IS NULL OR previous_id=$2)
         ORDER BY page_number DESC LIMIT 1",
    )
    .bind(user)
    .bind(previous)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if let Some(ticket) = current {
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok((StatusCode::ACCEPTED, Json(json!({"export_id":ticket}))));
    }
    let (number, cursor) = if let Some(prior) = previous {
        let row: Option<(i64,Option<Value>)> = sqlx::query_as(
            "SELECT page_number,next_cursor_state FROM account_exports WHERE user_id=$1 AND export_id=$2",
        ).bind(user).bind(prior).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?;
        let (number, cursor) = row.ok_or(Problem::Missing)?;
        (number + 1, cursor.ok_or(Problem::Conflict)?)
    } else {
        (1, json!({}))
    };
    sqlx::query("SELECT pg_advisory_xact_lock(6064872031)")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account_exports WHERE size_bytes IS NULL AND error IS NULL AND expires_at>statement_timestamp()",
    ).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if pending >= 64 {
        return Err(pg::Error::Quota("export_queue", 64, 2).into());
    }
    let ticket: Uuid = sqlx::query_scalar(
        "INSERT INTO account_exports(user_id,export_id,previous_id,page_number,cursor_state)
         VALUES($1,$2,$3,$4,$5) RETURNING export_id",
    )
    .bind(user)
    .bind(Uuid::new_v4())
    .bind(previous)
    .bind(number)
    .bind(cursor)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM account_exports WHERE user_id=$1 AND page_number<$2-1")
        .bind(user)
        .bind(number)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"export_id":ticket}))))
}

async fn export_status(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let state: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('export_id',export_id,'expires_at',expires_at,'error',error,
          'page_number',page_number,'has_more',next_cursor_state IS NOT NULL,
          'state',CASE WHEN error IS NOT NULL THEN 'failed' WHEN size_bytes IS NULL THEN 'queued' ELSE 'ready' END)
         FROM account_exports WHERE user_id=$1 AND expires_at>statement_timestamp() ORDER BY page_number DESC LIMIT 1",
    ).bind(principal.user_id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(state.unwrap_or(json!({"state":"none"}))))
}

async fn export_download(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<impl IntoResponse, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let export = id(path)?;
    let size: i32 = sqlx::query_scalar(
        "SELECT size_bytes FROM account_exports WHERE user_id=$1 AND export_id=$2
           AND size_bytes IS NOT NULL AND expires_at>statement_timestamp()",
    )
    .bind(principal.user_id)
    .bind(export)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    drop(conn);
    let stream = futures_util::stream::try_unfold(
        (api.runtime, 0),
        move |(runtime, index)| async move {
            if index * 65536 >= size {
                return Ok::<_, std::io::Error>(None);
            }
            let outcome = async {
            let mut conn = runtime.pg().acquire().await?;
            let data: Vec<u8> = sqlx::query_scalar(
                "SELECT c.data FROM account_export_chunks c JOIN account_exports e USING(export_id)
                 JOIN users u USING(user_id) WHERE e.user_id=$1 AND c.export_id=$2 AND c.chunk_index=$3
                 AND u.disabled_at IS NULL AND e.expires_at>statement_timestamp()",
            ).bind(principal.user_id).bind(export).bind(index).fetch_optional(&mut *conn).await?.ok_or(pg::Error::Missing)?;
            Ok::<_,pg::Error>(data)
        }.await;
            let data = outcome.map_err(|error| std::io::Error::other(error.category()))?;
            Ok(Some((axum::body::Bytes::from(data), (runtime, index + 1))))
        },
    );
    let headers = [
        (
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        ),
        (
            axum::http::header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("attachment; filename=audiobook-account.json"),
        ),
        (
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from(size),
        ),
    ];
    Ok((headers, axum::body::Body::from_stream(stream)))
}

async fn release_download(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let version = id(path)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    sqlx::query("DELETE FROM download_leases WHERE user_id=$1 AND device_id=$2 AND version_id=$3")
        .bind(principal.user_id)
        .bind(principal.device_id)
        .bind(version)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
