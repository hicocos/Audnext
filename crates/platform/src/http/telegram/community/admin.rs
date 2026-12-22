use super::*;
use crate::http::{
    accounts::{admin, lock_admin_write},
    auth::Api,
    input::typed_input,
};
use axum::{
    Json,
    extract::{Request, State},
};
use sqlx::Connection;

const INVALID: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "TELEGRAM_COMMUNITY_INVALID",
    "请检查频道与群组的标识、加入链接、按钮文字和宽限期。",
);
const REQUIRED: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "TELEGRAM_REQUIRED",
    "请先配置可用的机器人令牌。",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    enabled: bool,
    target: String,
    url: String,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: i64,
    prompt: String,
    channel: Option<Target>,
    group: Option<Target>,
    notify: bool,
    delete_after_days: Option<i32>,
    #[serde(default)]
    grace_hours: i32,
    #[serde(default)]
    confirm_freeze: bool,
    #[serde(default)]
    confirm_delete: bool,
}

fn identifier(raw: &str) -> Option<Value> {
    if raw.starts_with('-') {
        let number = raw.parse::<i64>().ok()?;
        return ((-MAX_TELEGRAM_ID..=-1).contains(&number) && number.to_string() == raw)
            .then(|| json!(number));
    }
    let name = raw
        .strip_prefix('@')
        .or_else(|| raw.strip_prefix("https://t.me/"))
        .or_else(|| raw.strip_prefix("t.me/"))?;
    let name = name.strip_suffix('/').unwrap_or(name);
    username(name).then(|| json!(format!("@{name}")))
}

fn username(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn private_link(value: &str) -> bool {
    value
        .strip_prefix("https://t.me/+")
        .or_else(|| value.strip_prefix("https://t.me/joinchat/"))
        .is_some_and(|hash| {
            (8..=128).contains(&hash.len())
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn problem(group: bool, permission: bool) -> Problem {
    let message = match (group, permission) {
        (true, true) => "请先把机器人设为该群组的管理员，再检查权限。",
        (false, true) => "请先把机器人设为该频道的管理员，再检查权限。",
        (true, false) => "没有找到对应群组，请检查群组 ID 或公开用户名，并确认机器人已加入。",
        (false, false) => "没有找到对应频道，请检查频道 ID 或公开用户名，并确认机器人已加入。",
    };
    Problem::Domain(
        StatusCode::UNPROCESSABLE_ENTITY,
        "TELEGRAM_COMMUNITY_TARGET",
        message,
    )
}

fn translated(error: Failure, group: bool) -> Problem {
    match error.code {
        "not_admin" | "blocked" => problem(group, true),
        "chat" | "rejected" | "response" => problem(group, false),
        _ => error.problem(),
    }
}

// Telegram accepts usernames when resolving public chats. Always store and
// query the returned numeric identity so a renamed channel cannot redirect checks.
async fn resolve(
    service: &Service,
    token: &str,
    bot: i64,
    group: bool,
    spec: &Target,
) -> Result<Room, Problem> {
    let target = identifier(spec.target.trim()).ok_or(INVALID)?;
    let value = service
        .client
        .request(token, "getChat", json!({"chat_id":target}))
        .await
        .map_err(|e| translated(e, group))?;
    let id = value["id"]
        .as_i64()
        .filter(|n| (-MAX_TELEGRAM_ID..=-1).contains(n))
        .ok_or(problem(group, false))?;
    if !matches!(
        (group, value["type"].as_str()),
        (true, Some("group" | "supergroup")) | (false, Some("channel"))
    ) || target.as_i64().is_some_and(|n| n != id)
    {
        return Err(problem(group, false));
    }
    let public = value["username"].as_str().filter(|name| username(name));
    let valid_name = |name: &str| {
        public.is_some_and(|s| s.eq_ignore_ascii_case(name))
            || value["active_usernames"].as_array().is_some_and(|names| {
                names
                    .iter()
                    .any(|s| s.as_str().is_some_and(|s| s.eq_ignore_ascii_case(name)))
            })
    };
    if target
        .as_str()
        .is_some_and(|s| !valid_name(s.trim_start_matches('@')))
    {
        return Err(problem(group, false));
    }
    require_admin(&service.client, token, id, bot)
        .await
        .map_err(|e| translated(e, group))?;
    let url = spec.url.trim();
    let url = if private_link(url) {
        url.to_owned()
    } else if url.is_empty() {
        format!(
            "https://t.me/{}",
            public.ok_or(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "TELEGRAM_COMMUNITY_LINK",
                "私密频道或群组需要提供可用的 Telegram 邀请链接。"
            ))?
        )
    } else {
        let name = url
            .strip_prefix("https://t.me/")
            .map(|s| s.trim_end_matches('/'))
            .filter(|s| username(s) && valid_name(s))
            .ok_or(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "TELEGRAM_COMMUNITY_LINK",
                "请提供该社群对应的公开链接或 Telegram 邀请链接。",
            ))?;
        format!("https://t.me/{name}")
    };
    let title = cards::clip(value["title"].as_str().unwrap_or(""), 80);
    if title.is_empty() {
        return Err(problem(group, false));
    }
    Ok(Room {
        chat_id: id,
        title,
        label: spec.label.clone(),
        enabled: spec.enabled,
        url,
    })
}

async fn resolve_slot(
    service: &Service,
    old: &Settings,
    group: bool,
    spec: Option<&Target>,
    check_all: bool,
) -> Result<Option<Room>, Problem> {
    let Some(spec) = spec else { return Ok(None) };
    if spec.label.trim() != spec.label
        || !menu::clean(&spec.label, 18, false)
        || spec.target.len() > 128
        || spec.url.len() > 180
        || (!spec.url.is_empty() && !menu::clean(&spec.url, 180, false))
    {
        return Err(INVALID);
    }
    // An operator must be able to turn off a broken integration offline.
    let saved = if group {
        &old.community().group
    } else {
        &old.community().channel
    };
    if !check_all
        && !spec.enabled
        && let Some(room) = saved
        && room.chat_id.to_string() == spec.target
        && spec.url == room.url
    {
        return Ok(Some(Room {
            enabled: false,
            label: spec.label.clone(),
            ..room.clone()
        }));
    }
    let token = old.token(service).ok_or(REQUIRED)?;
    Ok(Some(
        resolve(service, &token, old.bot_id.ok_or(REQUIRED)?, group, spec).await?,
    ))
}

async fn normalized(
    service: &Service,
    old: &Settings,
    input: &Input,
    check_all: bool,
) -> Result<Policy, Problem> {
    old.expect(input.revision)?;
    if !menu::clean(&input.prompt, 240, true)
        || !(0..=720).contains(&input.grace_hours)
        || input
            .delete_after_days
            .is_some_and(|n| !(1..=90).contains(&n))
    {
        return Err(INVALID);
    }
    let (channel, group) = tokio::try_join!(
        resolve_slot(service, old, false, input.channel.as_ref(), check_all),
        resolve_slot(service, old, true, input.group.as_ref(), check_all)
    )?;
    if let (Some(c), Some(g)) = (&channel, &group)
        && c.chat_id == g.chat_id
    {
        return Err(INVALID);
    }
    let policy = Policy {
        channel,
        group,
        prompt: input.prompt.clone(),
        delete_after_days: input.delete_after_days,
        grace_hours: input.grace_hours,
        notify: input.notify,
    };
    if !policy.active() && (policy.delete_after_days.is_some() || policy.notify) {
        return Err(INVALID);
    }
    Ok(policy)
}

pub(in crate::http::telegram) async fn validate_active(
    service: &Service,
    token: &str,
    bot: i64,
    policy: &Policy,
) -> Result<(), Problem> {
    let ensure = |slot: Option<Room>, group| async move {
        if let Some(room) = slot.filter(|r| r.enabled) {
            let spec = Target {
                target: room.chat_id.to_string(),
                enabled: true,
                url: room.url,
                label: room.label,
            };
            resolve(service, token, bot, group, &spec).await?;
        }
        Ok::<_, Problem>(())
    };
    tokio::try_join!(
        ensure(policy.channel.clone(), false),
        ensure(policy.group.clone(), true)
    )?;
    Ok(())
}

pub(in crate::http::telegram) async fn check(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    change(api, request, true).await
}

pub(in crate::http::telegram) async fn save(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    change(api, request, false).await
}

async fn change(api: Api, request: Request, check_all: bool) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Input>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let old = Settings::read(&mut conn).await?;
    drop(conn);
    let service = api.runtime.telegram();
    let policy = {
        let _permit = service
            .admin
            .try_acquire()
            .map_err(|_| Problem::Quota("telegram_rate", 1, 3))?;
        tokio::time::timeout(ADMIN_TIMEOUT, normalized(service, &old, &input, check_all))
            .await
            .map_err(|_| Failure::new("timeout").problem())??
    };
    if check_all {
        if policy.channel.is_none() && policy.group.is_none() {
            return Err(INVALID);
        }
        return Ok(Json(json!({"community":policy})));
    }
    let changed = old.community().ids() != policy.ids();
    let grace_changed = old.community().grace_hours != policy.grace_hours;
    if (changed || grace_changed) && policy.active() && !input.confirm_freeze {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "TELEGRAM_COMMUNITY_CONFIRM",
            "请确认未满足加入要求的读者会被冻结。",
        ));
    }
    if policy.delete_after_days.is_some()
        && (changed || policy.delete_after_days != old.community().delete_after_days)
        && !input.confirm_delete
    {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "TELEGRAM_COMMUNITY_CONFIRM_DELETE",
            "请确认宽限期后将清理仍未重新加入的读者账号和个人记录。",
        ));
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    settings::lock_revision(&mut tx, input.revision).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let write = sqlx::query(
        "UPDATE telegram_settings SET community=$1,revision=revision+1,
        enabled_at=CASE WHEN enabled AND $3 THEN clock_timestamp() ELSE enabled_at END,
        poller=NULL,lease_until=NULL WHERE singleton AND revision=$2",
    )
    .bind(sqlx::types::Json(&policy))
    .bind(input.revision)
    .bind(changed)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if write.rows_affected() != 1 {
        return Err(settings::STALE);
    }
    if changed {
        reset(&mut tx, old.enabled && policy.active()).await?;
        // Fence all proofs that could have been checked against different targets.
        sqlx::query("DELETE FROM telegram_registrations WHERE user_id IS NULL")
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    } else if old.community().delete_after_days != policy.delete_after_days {
        sqlx::query(
            "UPDATE telegram_registrations SET
            community_delete_at=CASE WHEN $1::int IS NOT NULL AND community_verified_at IS NOT NULL
                THEN clock_timestamp()+make_interval(hours=>$1*24) END,
            community_next_at=now() WHERE community_frozen_at IS NOT NULL",
        )
        .bind(policy.delete_after_days)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    }
    if !changed && grace_changed {
        // Recheck at the new deadline. Never convert a timer into a freeze
        // without another definitive Telegram response.
        sqlx::query("UPDATE telegram_registrations SET community_grace_until=clock_timestamp()+make_interval(hours=>$1),
            community_next_at=now() WHERE community_grace_until IS NOT NULL")
            .bind(policy.grace_hours).execute(&mut *tx).await.map_err(pg::Error::from)?;
    }
    sqlx::query("DELETE FROM telegram_inputs")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_renewals")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM telegram_quizzes")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    pg::accounts::audit(
        &mut tx,
        None,
        Some(actor.user_id),
        "telegram_community_configured",
        json!({"channel":policy.ids()[0].is_some(),"group":policy.ids()[1].is_some(),
        "delete_after_days":policy.delete_after_days,"grace_hours":policy.grace_hours,"notify":policy.notify}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    service.changed.notify_one();
    Settings::read(&mut conn)
        .await?
        .view(&mut conn, service)
        .await
}
