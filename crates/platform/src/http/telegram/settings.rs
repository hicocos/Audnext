//! Operator settings for the site-wide registration and login policy.
use super::*;
use crate::{
    http::{
        accounts::{admin, lock_admin_write},
        auth::Api,
        input::typed_input,
    },
    pg::accounts,
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    routing::{delete, get, post, put},
};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection};
use tokio::time::timeout;

pub(in crate::http) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/telegram", get(read).put(save).delete(clear))
        .route("/api/v1/admin/telegram/test", post(test))
        .route(
            "/api/v1/admin/telegram/operations",
            get(operations::read).post(operations::change),
        )
        .route("/api/v1/admin/telegram/menu", put(save_menu))
        .route("/api/v1/admin/telegram/community", put(community::save))
        .route(
            "/api/v1/admin/telegram/community/check",
            post(community::check),
        )
        .route(
            "/api/v1/admin/telegram/bindings/{binding_id}",
            delete(unbind),
        )
        .route(
            "/api/v1/me/telegram",
            get(profile::read).put(profile::change),
        )
        .route(
            "/api/v1/me/telegram/pair",
            get(pairing::status).post(pairing::change),
        )
        .route("/api/v1/auth/telegram", post(handoff::lookup))
}

const KEY: Problem = Problem::Domain(
    StatusCode::SERVICE_UNAVAILABLE,
    "TELEGRAM_KEY",
    "无法使用机器人密钥，请检查 AB_TELEGRAM_KEY_FILE 或 AB_INVITE_KEY_FILE",
);
const REQUIRED: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "TELEGRAM_REQUIRED",
    "请填写机器人令牌",
);
pub(super) const STALE: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "TELEGRAM_CHANGED",
    "设置或待绑定人数已变更，请刷新后重试",
);

#[derive(sqlx::FromRow)]
pub(super) struct Settings {
    menu: Option<sqlx::types::Json<menu::Menu>>,
    community: Option<sqlx::types::Json<community::Policy>>,
    pub revision: i64,
    pub enabled: bool,
    pub running: bool,
    pub new_users_only: bool,
    owner_id: Option<Uuid>,
    chat_id: Option<i64>,
    pub bot_id: Option<i64>,
    pub username: Option<String>,
    token_ciphertext: Option<Vec<u8>>,
    pub enabled_at: Option<DateTime<Utc>>,
    pub next_update: Option<i64>,
    last_poll_at: Option<DateTime<Utc>>,
    pub last_update_at: Option<DateTime<Utc>>,
    last_command_at: Option<DateTime<Utc>>,
    last_sent_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    retry_at: Option<DateTime<Utc>>,
    commands: i64,
    sent: i64,
}

impl Settings {
    pub async fn read(conn: &mut PgConnection) -> Result<Self, pg::Error> {
        let mut current: Self = sqlx::query_as("SELECT * FROM telegram_settings WHERE singleton")
            .fetch_one(conn)
            .await?;
        if let Some(menu) = current.menu.as_deref_mut()
            && menu.needs_lines_button()
        {
            menu.include_lines_button(menu::Menu::or_default(None));
        }
        Ok(current)
    }

    pub(super) fn expect(&self, revision: i64) -> Result<(), Problem> {
        if self.revision == revision {
            Ok(())
        } else {
            Err(STALE)
        }
    }

    pub fn menu(&self) -> &menu::Menu {
        menu::Menu::or_default(self.menu.as_deref())
    }

    pub fn community(&self) -> &community::Policy {
        static DEFAULT: std::sync::LazyLock<community::Policy> =
            std::sync::LazyLock::new(community::Policy::default);
        self.community.as_deref().unwrap_or(&DEFAULT)
    }

    pub fn binding(&self) -> Option<Binding> {
        Some(Binding {
            owner: self.owner_id?,
            chat: self.chat_id?,
            bot: self.bot_id?,
        })
    }

    pub fn token(&self, service: &Service) -> Option<String> {
        service
            .key
            .as_ref()?
            .open(self.binding()?, self.token_ciphertext.as_ref()?)
    }

    pub(super) async fn view(
        &self,
        conn: &mut PgConnection,
        service: &Service,
    ) -> Result<Json<Value>, Problem> {
        // Only aggregate counts leave this endpoint. Raw Telegram IDs and
        // enrollment secrets are not part of the user or administrator views.
        let (bound,unbound,has_invites,subscribed):(i64,i64,bool,i64)=sqlx::query_as(
            "SELECT count(b.user_id),count(*) FILTER (WHERE b.user_id IS NULL AND u.disabled_at IS NULL),
                EXISTS (SELECT FROM invite_state WHERE status='active'),count(*) FILTER (WHERE b.expiry_opt_in)
             FROM users u LEFT JOIN telegram_registrations b ON b.user_id=u.user_id AND b.bot_id=$1
             WHERE NOT u.is_operator AND u.erased_at IS NULL")
            .bind(self.bot_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
        let unbound_new:i64=sqlx::query_scalar(
            "SELECT count(*) FROM telegram_required_users m JOIN users u USING(user_id)
             WHERE NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
               AND NOT EXISTS(SELECT FROM telegram_registrations b WHERE b.user_id=m.user_id AND b.bot_id=$1)"
        ).bind(self.bot_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
        let stats:Value=sqlx::query_scalar("SELECT jsonb_build_object(
            'grace',count(*) FILTER (WHERE b.community_grace_until IS NOT NULL),
            'frozen',count(*) FILTER (WHERE b.community_frozen_at IS NOT NULL),
            'deleting',count(*) FILTER (WHERE b.community_delete_at IS NOT NULL),
            'failed',count(*) FILTER (WHERE b.community_failed_at IS NOT NULL),
            'pending',count(*) FILTER (WHERE b.community_checked_at IS NULL AND b.community_next_at IS NOT NULL))
            FROM telegram_registrations b JOIN users u USING(user_id)
            WHERE b.bot_id=$1 AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL")
            .bind(self.bot_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
        let site = accounts::rules(conn).await?;
        let policy = accounts::membership::policy(conn).await?;
        let challenge:bool=sqlx::query_scalar(
            "SELECT enabled AND policy->'scenes'->>'checkin' IS NOT NULL FROM geetest_settings WHERE singleton"
        ).fetch_one(conn).await.map_err(pg::Error::from)?;
        Ok(Json(json!({
            "community":self.community(),"community_stats":stats,
            "menu":self.menu(),"defaults":menu::Menu::default(),"subscribed":subscribed,
            "context":{"site":site.public(),"points":policy,"checkin_challenge":challenge},
            "revision":self.revision,"enabled":self.enabled,"running":self.running,"new_users_only":self.new_users_only,
            "configured":self.token_ciphertext.is_some(),"key_available":service.key.is_some(),
            "readable":self.token(service).is_some(),"username":self.username,
            "bound":bound,"unbound":unbound,"unbound_new":unbound_new,"has_invites":has_invites,"last_poll_at":self.last_poll_at,
            "last_command_at":self.last_command_at,"last_sent_at":self.last_sent_at,
            "last_error":self.last_error,"retry_at":self.retry_at,"commands":self.commands,"sent":self.sent,
            "online":self.running && self.last_poll_at.is_some_and(|t|(Utc::now()-t).num_seconds()<45)
                        && self.retry_at.is_none_or(|t| t<=Utc::now())
        })))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: i64,
    enabled: bool,
    running: Option<bool>,
    new_users_only: Option<bool>,
    token: Option<String>,
    #[serde(default)]
    confirm_freeze: bool,
    expected_unbound: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MenuInput {
    revision: i64,
    menu: menu::Menu,
}

// The poller locks settings before an account. The account may now be
// the operator themselves, so every settings write follows the same order.
pub(super) async fn lock_revision(conn: &mut PgConnection, revision: i64) -> Result<(), Problem> {
    let current: i64 =
        sqlx::query_scalar("SELECT revision FROM telegram_settings WHERE singleton FOR UPDATE")
            .fetch_one(conn)
            .await
            .map_err(pg::Error::from)?;
    if current != revision {
        return Err(STALE);
    }
    Ok(())
}

async fn invalidate_prompts(conn: &mut PgConnection) -> Result<(), pg::Error> {
    sqlx::query("DELETE FROM telegram_inputs")
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM telegram_pair_codes")
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM account_tokens WHERE telegram_flow IS NOT NULL")
        .execute(conn)
        .await?;
    Ok(())
}

// No upstream contact, credential changes, account freezes or synthetic sends.
// A revision change expires keyboards, web pairing links and Telegram password links.
async fn save_menu(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let MenuInput { revision, mut menu } = typed_input::<MenuInput>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    if menu.needs_lines_button() {
        let current = Settings::read(&mut conn).await?;
        current.expect(revision)?;
        menu.include_lines_button(current.menu());
    }
    if !menu.valid() {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TELEGRAM_MENU_INVALID",
            "请检查按钮、线路网址、HTTPS 链接、消息变量和续期天数",
        ));
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_revision(&mut tx, revision).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let result = sqlx::query(
        "UPDATE telegram_settings SET menu=$1,revision=revision+1,poller=NULL,lease_until=NULL
         WHERE singleton AND revision=$2",
    )
    .bind(sqlx::types::Json(&menu))
    .bind(revision)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if result.rows_affected() != 1 {
        return Err(STALE);
    }
    invalidate_prompts(&mut tx).await?;
    sqlx::query("DELETE FROM telegram_quizzes")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_renewals")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if menu.services.reminder_days.is_empty() {
        sqlx::query("UPDATE telegram_registrations SET expiry_series=false WHERE expiry_series")
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    if !menu.on(menu::Feature::Register) {
        sqlx::query(
            "DELETE FROM telegram_registrations WHERE stage IN ('invite','username','password')",
        )
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    }
    accounts::audit(
        &mut tx,
        None,
        Some(actor.user_id),
        "telegram_menu_updated",
        json!({"revision":revision+1,"reminders":menu.on(menu::Feature::Remind)}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let service = api.runtime.telegram();
    service.changed.notify_one();
    Settings::read(&mut conn)
        .await?
        .view(&mut conn, service)
        .await
}

async fn read(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    if headers.contains_key(header::ORIGIN) {
        api.check_origin(&headers)?;
    }
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Settings::read(&mut conn)
        .await?
        .view(&mut conn, api.runtime.telegram())
        .await
}

async fn verify(service: &Service, token: &str) -> Result<transport::Identity, Problem> {
    timeout(ADMIN_TIMEOUT, service.client.verify(token))
        .await
        .map_err(|_| Failure::new("timeout").problem())?
        .map_err(Failure::problem)
}

async fn save(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Input>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let service = api.runtime.telegram();
    let old = Settings::read(&mut conn).await?;
    old.expect(input.revision)?;
    drop(conn);
    // Legacy callers only knew the mandatory login switch.
    // Updating a token through an old client must not stop a voluntary bot.
    let running = input
        .running
        .unwrap_or(input.enabled || (old.running && !old.enabled));
    let new_only = input.new_users_only.unwrap_or(old.new_users_only);
    let changing_scope = old.new_users_only != new_only;
    if input.enabled && !running {
        return Err(Problem::InvalidFields);
    }
    if input.enabled && (!old.enabled || changing_scope) && !input.confirm_freeze {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "TELEGRAM_CONFIRM_FREEZE",
            "开启后未绑定的读者将暂时冻结，请先确认",
        ));
    }
    // Turning enforcement off must work with a lost key or a broken upstream.
    let change_bot = input.token.is_some();
    let prepared = if change_bot || input.enabled || (running && !old.running) {
        let _permit = service
            .admin
            .try_acquire()
            .map_err(|_| Problem::Quota("telegram_rate", 1, 3))?;
        let key = service.key.as_ref().ok_or(KEY)?;
        let token = match input.token {
            Some(t) => t,
            None if old.token_ciphertext.is_none() => return Err(REQUIRED),
            None => old.token(service).ok_or(KEY)?,
        };
        let me = timeout(ADMIN_TIMEOUT, async {
            let me = service
                .client
                .verify(&token)
                .await
                .map_err(Failure::problem)?;
            if input.enabled && old.bot_id == Some(me.id) {
                community::validate_active(service, &token, me.id, old.community()).await?;
            }
            Ok::<_, Problem>(me)
        })
        .await
        .map_err(|_| Failure::new("timeout").problem())??;
        if old.bot_id.is_some_and(|bot| bot != me.id) {
            return Err(Problem::Domain(
                StatusCode::CONFLICT,
                "TELEGRAM_DIFFERENT_BOT",
                "更换机器人前请先关闭并清除原有绑定。同一机器人的新令牌可直接保存。",
            ));
        }
        // The old installation used a private chat ID in its authenticated
        // encryption context. Fresh seals only need the site owner and bot.
        let ctx = Binding {
            owner: actor.user_id,
            bot: me.id,
            chat: me.id,
        };
        Some((me, key.seal(ctx, &token)?))
    } else {
        None
    };

    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_revision(&mut tx, input.revision).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    if let Some((me, ciphertext)) = prepared {
        sqlx::query("UPDATE telegram_settings SET owner_id=$1,bot_id=$2,chat_id=$2,username=$3,token_ciphertext=$4 WHERE singleton")
            .bind(actor.user_id).bind(me.id).bind(me.username).bind(ciphertext)
            .execute(&mut *tx).await.map_err(pg::Error::from)?;
    }
    let changed=sqlx::query(
        "UPDATE telegram_settings SET revision=revision+1,enabled=$1,running=$3,new_users_only=$4,enabled_at=CASE WHEN $3 THEN now() END,
          poller=NULL,lease_until=NULL,last_poll_at=NULL,last_error=NULL,last_failure_at=NULL,retry_at=NULL
         WHERE singleton AND revision=$2")
        .bind(input.enabled).bind(input.revision).bind(running).bind(new_only).execute(&mut *tx).await.map_err(pg::Error::from)?;
    if changed.rows_affected() != 1 {
        return Err(STALE);
    }
    invalidate_prompts(&mut tx).await?;
    sqlx::query("DELETE FROM telegram_quizzes")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_renewals")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_registrations WHERE user_id IS NULL")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if input.enabled != old.enabled || changing_scope {
        community::reset(&mut tx, input.enabled && old.community().active()).await?;
    }
    if !running {
        sqlx::query(
            "UPDATE telegram_registrations SET notify_after=NULL WHERE notify_after IS NOT NULL",
        )
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    }
    if input.enabled && (!old.enabled || changing_scope) {
        freeze(&mut tx, input.expected_unbound).await?;
    }
    accounts::audit(
        &mut tx,
        None,
        Some(actor.user_id),
        "telegram_configured",
        json!({"enabled":input.enabled,"running":running,"new_users_only":new_only,"token_replaced":change_bot}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    service.changed.notify_one();
    Settings::read(&mut conn)
        .await?
        .view(&mut conn, service)
        .await
}

async fn freeze(conn: &mut PgConnection, expected: Option<i64>) -> Result<(), Problem> {
    // The caller holds the policy row exclusively. A join, login or unbind
    // cannot change the set of bindings between pages. Keep every batch in
    // that one transaction so an error or stale count rolls everything back.
    const PAGE: i64 = 4096;
    let mut after: Option<Uuid> = None;
    let mut count = 0i64;
    loop {
        // Lock in UUID order, just like account writers. A second statement
        // sees any leases committed while we were waiting for these readers.
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT u.user_id FROM users u
             WHERE NOT u.is_operator AND u.erased_at IS NULL AND u.disabled_at IS NULL
               AND telegram_binding_required(u.user_id)
               AND ($1::uuid IS NULL OR u.user_id>$1)
               AND NOT EXISTS (
                   SELECT FROM telegram_registrations b WHERE b.user_id=u.user_id
                     AND b.bot_id=(SELECT bot_id FROM telegram_settings WHERE singleton)
               )
             ORDER BY u.user_id LIMIT $2 FOR NO KEY UPDATE OF u",
        )
        .bind(after)
        .bind(PAGE)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
        count += ids.len() as i64;
        let last = ids.len() < PAGE as usize;
        if expected.is_some_and(|n| count > n || (last && count != n)) {
            return Err(STALE);
        }
        if ids.is_empty() {
            break;
        }
        sqlx::query(
            "WITH revoked AS (
                UPDATE credential_families f SET revoked_at=clock_timestamp()
                FROM devices d WHERE d.user_id=ANY($1) AND f.device_id=d.device_id AND f.revoked_at IS NULL
             ), playback AS (
                UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
                WHERE user_id=ANY($1) AND NOT closed
             )
             DELETE FROM download_leases WHERE user_id=ANY($1)"
        ).bind(&ids).execute(&mut *conn).await.map_err(pg::Error::from)?;
        if last {
            break;
        }
        after = ids.last().copied();
    }
    Ok(())
}

async fn clear(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Revision>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_revision(&mut tx, input.revision).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let result=sqlx::query(
        "UPDATE telegram_settings SET revision=revision+1,menu=NULL,community=NULL,new_users_only=false,owner_id=NULL,chat_id=NULL,bot_id=NULL,
         username=NULL,token_ciphertext=NULL,enabled_at=NULL,poller=NULL,lease_until=NULL,next_update=NULL,
         last_poll_at=NULL,last_update_at=NULL,last_command_at=NULL,last_sent_at=NULL,
         last_failure_at=NULL,last_error=NULL,retry_at=NULL,commands=0,sent=0,test_after=NULL
         WHERE singleton AND NOT running AND revision=$1")
         .bind(input.revision).execute(&mut *tx).await.map_err(pg::Error::from)?;
    if result.rows_affected() != 1 {
        return Err(STALE);
    }
    invalidate_prompts(&mut tx).await?;
    sqlx::query("DELETE FROM telegram_required_users")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_broadcasts")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_registrations")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    accounts::audit(
        &mut tx,
        None,
        Some(actor.user_id),
        "telegram_removed",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    api.runtime.telegram().changed.notify_one();
    Settings::read(&mut conn)
        .await?
        .view(&mut conn, api.runtime.telegram())
        .await
}

async fn test(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Revision>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let service = api.runtime.telegram();
    let _permit = service
        .admin
        .try_acquire()
        .map_err(|_| Problem::Quota("telegram_rate", 1, 3))?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_revision(&mut tx, input.revision).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let settings = Settings::read(&mut tx).await?;
    settings.expect(input.revision)?;
    if settings.token_ciphertext.is_none() {
        return Err(REQUIRED);
    }
    let token = settings.token(service).ok_or(KEY)?;
    if sqlx::query(
        "UPDATE telegram_settings SET test_after=now()+interval '15 seconds'
         WHERE singleton AND revision=$1 AND (test_after IS NULL OR test_after<=now())",
    )
    .bind(input.revision)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected()
        != 1
    {
        return Err(Problem::Quota("telegram_test_rate", 1, 15));
    }
    accounts::audit(
        &mut tx,
        None,
        Some(actor.user_id),
        "telegram_test",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    drop(conn);
    let me = verify(service, &token).await?;
    Ok(Json(json!({"username":me.username})))
}

async fn unbind(
    State(api): State<Api>,
    axum::extract::Path(binding): axum::extract::Path<Uuid>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let headers = request.headers();
    api.check_origin(headers)?;
    let (mut conn, actor) = admin(&api, headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let enabled = pg::telegram::policy(&mut tx, true).await?.is_some();
    lock_admin_write(&api, &mut tx, headers, &actor).await?;
    let user: Uuid = sqlx::query_scalar(
        "SELECT user_id FROM telegram_registrations WHERE flow_id=$1 AND user_id IS NOT NULL",
    )
    .bind(binding)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    let account = accounts::lock_account(&mut tx, user).await?;
    if account.operator || account.erased {
        return Err(Problem::Forbidden);
    }
    if sqlx::query("DELETE FROM telegram_registrations WHERE user_id=$1 AND flow_id=$2")
        .bind(user)
        .bind(binding)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?
        .rows_affected()
        != 1
    {
        return Err(Problem::Missing);
    }
    let enabled = enabled && pg::telegram::required(&mut tx, user).await?;
    if enabled {
        accounts::invalidate(&mut tx, user, None).await?
    }
    accounts::audit(
        &mut tx,
        Some(user),
        Some(actor.user_id),
        "telegram_unbound",
        json!({"frozen":enabled}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
