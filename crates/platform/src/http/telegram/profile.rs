//! Private, binding-scoped reader preferences shared with the bot.
//! The website can revoke auto-renewal. Only a confirmed chat quote enables it.
use super::*;
use crate::http::{auth::Api, input::typed_input};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
};
use chrono::{DateTime, Utc};
use pg::telegram::Preference;
use sqlx::{Connection, PgConnection};

#[derive(sqlx::FromRow)]
struct Profile {
    flow_id: Uuid,
    username: String,
    registered_at: DateTime<Utc>,
    menu: Option<sqlx::types::Json<menu::Menu>>,
    revision: i64,
    active: bool,
    timed: bool,
    points_enabled: bool,
    subscribed: bool,
    expiry_series: bool,
    announcements: bool,
    leaderboard: bool,
    auto_renew_limit: Option<i64>,
}

impl Profile {
    async fn read(conn: &mut PgConnection, user: Uuid) -> Result<Self, Problem> {
        sqlx::query_as(
            "SELECT b.flow_id,t.username,b.registered_at,t.menu,t.revision,b.expiry_opt_in AS subscribed,
                    b.expiry_series,b.announcements,b.leaderboard,b.auto_renew_limit,s.points_enabled,
                    u.membership_expires_at IS NOT NULL AS timed,
                    t.running AND NOT s.maintenance AND b.community_grace_until IS NULL
                      AND b.community_frozen_at IS NULL
                      AND (u.membership_expires_at IS NULL OR u.membership_expires_at>now()) AS active
             FROM telegram_settings t JOIN telegram_registrations b USING(bot_id)
             JOIN users u USING(user_id) CROSS JOIN site_rules s
             WHERE t.singleton AND u.user_id=$1 AND NOT u.is_operator
               AND u.disabled_at IS NULL AND u.erased_at IS NULL"
        ).bind(user).fetch_optional(conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)
    }

    fn menu(&self) -> &menu::Menu {
        menu::Menu::or_default(self.menu.as_deref())
    }

    fn expiry_available(&self) -> bool {
        self.active && self.timed && self.menu().on(menu::Feature::Remind)
    }

    fn news_available(&self) -> bool {
        self.active && self.menu().services.announcements
    }

    fn board_available(&self) -> bool {
        self.active && self.points_enabled && self.menu().services.leaderboard
    }

    fn view(&self) -> Json<Value> {
        let schedule = self.expiry_available().then(|| {
            let m=self.menu();
            json!({
                "lead_days":m.lead_days,"hour":m.hour,"end_hour":m.end_hour,"days":m.services.reminder_days
            })
        });
        Json(json!({
            "revision":self.revision,"username":self.username,"registered_at":self.registered_at,
            "subscribed":self.subscribed,"series":self.expiry_series,"schedule":schedule,
            "announcements":self.announcements,"announcements_available":self.news_available(),
            "leaderboard":self.leaderboard,"leaderboard_available":self.board_available(),
            "auto_renew_limit":self.auto_renew_limit
        }))
    }

    fn preference(&self, choice: Choice) -> Result<Preference, Problem> {
        // Mutate only the requested preference, even when another client
        // changed a different toggle since the last refresh.
        let (revision, preference) = match choice {
            Choice::Expiry {
                revision,
                subscribed,
                series,
            } if !subscribed
                || (self.expiry_available()
                    && (!series || !self.menu().services.reminder_days.is_empty())) =>
            {
                (
                    revision,
                    Preference::Expiry {
                        enabled: subscribed,
                        series,
                    },
                )
            }
            Choice::News {
                revision,
                announcements,
            } if !announcements || self.news_available() => {
                (revision, Preference::Announcements(announcements))
            }
            Choice::Board {
                revision,
                leaderboard,
            } if !leaderboard || self.board_available() => {
                (revision, Preference::Leaderboard(leaderboard))
            }
            Choice::Auto {
                revision,
                auto_renew: false,
            } => (revision, Preference::AutoRenew(None)),
            Choice::Auto { .. } => return Err(Problem::InvalidFields),
            _ => return Err(CHANGED),
        };
        if revision != self.revision {
            return Err(CHANGED);
        }
        Ok(preference)
    }
}

const CHANGED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "TELEGRAM_CHANGED",
    "Telegram 服务设置已变更，请刷新后重试",
);

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Choice {
    Expiry {
        revision: i64,
        subscribed: bool,
        #[serde(default)]
        series: bool,
    },
    News {
        revision: i64,
        announcements: bool,
    },
    Board {
        revision: i64,
        leaderboard: bool,
    },
    Auto {
        revision: i64,
        auto_renew: bool,
    },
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
    // Match the bot's lock order. A paused service can still be opted out of.
    pg::telegram::running_bot(&mut tx, true).await?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    pg::accounts::membership::locked_policy(&mut tx).await?;
    let profile = Profile::read(&mut tx, principal.user_id).await?;
    profile
        .preference(input)?
        .apply(&mut tx, principal.user_id, profile.flow_id)
        .await?;
    let result = Profile::read(&mut tx, principal.user_id).await?.view();
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(result)
}
