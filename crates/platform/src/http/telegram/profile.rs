//! The reader page exposes just the bot username, binding time and the
//! caller's own expiry preference. No other reader or chat can be specified.
use super::*;
use crate::http::{auth::Api, input::typed_input};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection};

#[derive(sqlx::FromRow)]
struct Profile {
    flow_id: Uuid,
    username: String,
    registered_at: DateTime<Utc>,
    menu: Option<sqlx::types::Json<menu::Menu>>,
    revision: i64,
    eligible: bool,
    subscribed: bool,
}

impl Profile {
    async fn read(conn: &mut PgConnection, user: Uuid) -> Result<Self, Problem> {
        sqlx::query_as(
            "SELECT b.flow_id,t.username,b.registered_at,t.menu,t.revision,b.expiry_opt_in AS subscribed,
               NOT s.maintenance AND u.membership_expires_at IS NOT NULL AND u.membership_expires_at>now() AS eligible
             FROM telegram_settings t JOIN telegram_registrations b USING(bot_id)
             JOIN users u USING(user_id) CROSS JOIN site_rules s
             WHERE t.singleton AND t.enabled AND u.user_id=$1 AND NOT u.is_operator
               AND u.disabled_at IS NULL AND u.erased_at IS NULL"
        ).bind(user).fetch_optional(conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)
    }
    fn available(&self) -> bool {
        self.eligible
            && self
                .menu
                .as_ref()
                .is_some_and(|m| m.on(menu::Feature::Remind))
    }
    fn view(&self) -> Json<Value> {
        let schedule = self.menu.as_ref().filter(|_| self.available()).map(|m| {
            json!({
                "lead_days":m.lead_days,"hour":m.hour,"end_hour":m.end_hour
            })
        });
        Json(json!({"revision":self.revision,"username":self.username,
                    "registered_at":self.registered_at,"subscribed":self.subscribed,"schedule":schedule}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    revision: i64,
    subscribed: bool,
}

pub(super) async fn read(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    if headers.contains_key(header::ORIGIN) {
        api.check_origin(&headers)?;
    }
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    Ok(Profile::read(&mut conn, principal.user_id).await?.view())
}

pub(super) async fn change(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Choice>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    // Match the bot and administrator lock order. A concurrent disable or
    // unbind cannot change the recipient after consent was checked.
    if pg::telegram::policy(&mut tx, true).await?.is_none() {
        return Err(Problem::Missing);
    }
    api.lock_write(&mut tx, &headers, &principal).await?;
    let mut profile = Profile::read(&mut tx, principal.user_id).await?;
    if (input.subscribed && !profile.available()) || input.revision != profile.revision {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "TELEGRAM_CHANGED",
            "提醒设置已变更，请刷新后重试",
        ));
    }
    pg::telegram::subscription(
        &mut tx,
        principal.user_id,
        profile.flow_id,
        input.subscribed,
    )
    .await?;
    profile.subscribed = input.subscribed;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(profile.view())
}
