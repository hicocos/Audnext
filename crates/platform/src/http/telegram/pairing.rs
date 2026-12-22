//! Voluntary reader pairing in either direction and explicit operator grants.
//! Neither mechanism issues a session. An operator can only link their own
//! account from an authenticated website session after re-entering a password.
use super::*;
use crate::http::{auth::Api, input::typed_input};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
};
use pg::{accounts, identity, telegram};
use sqlx::{Connection, PgConnection};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Issue { password: String },
    Bind { password: String, code: String },
    Authorize { password: String, code: String },
    Unlink { password: String },
}

pub(super) async fn status(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let data:Value=sqlx::query_scalar(
        "SELECT jsonb_build_object('bound',b.flow_id IS NOT NULL,'operator',o.flow_id IS NOT NULL AND u.is_operator,
            'registered_at',b.registered_at,'required',telegram_binding_required(u.user_id) AND NOT u.is_operator,'running',t.running,
            'username',t.username)
         FROM telegram_settings t CROSS JOIN users u
         LEFT JOIN telegram_registrations b ON b.user_id=u.user_id AND b.bot_id=t.bot_id
         LEFT JOIN telegram_operators o ON o.flow_id=b.flow_id
         WHERE t.singleton AND u.user_id=$1"
    ).bind(principal.user_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

pub(super) async fn change(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let action = typed_input::<Action>(request).await?;
    let password = match &action {
        Action::Issue { password }
        | Action::Bind { password, .. }
        | Action::Authorize { password, .. }
        | Action::Unlink { password } => password,
    };
    if password.is_empty() || password.len() > 4096 {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let user = principal.user_id;
    let name: String = sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
        .bind(user)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    accounts::auth_budget(&mut conn, "login", &name).await?;
    drop(conn);
    let verified = api
        .verify(&name, password.clone())
        .await
        .map_err(|err| match err {
            Problem::Unauthorized => Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CURRENT_PASSWORD_INCORRECT",
                "当前密码不正确，请重新输入",
            ),
            other => other,
        })?;
    if verified.user_id != user {
        return Err(Problem::Unauthorized);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let bot = telegram::running_bot(&mut tx, true).await?;
    let current = api.lock_write(&mut tx, &headers, &principal).await?;
    let settings = Settings::read(&mut tx).await?;
    let operator = current.is_operator;
    let required = telegram::required(&mut tx, user).await?;
    let binding: Option<Uuid> =
        sqlx::query_scalar("SELECT flow_id FROM telegram_registrations WHERE user_id=$1")
            .bind(user)
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    let result = match action {
        // A mandatory, unbound reader cannot have a valid session. Keep
        // those accounts on the login path with its live community checks.
        Action::Bind { code, .. } if !operator && !required => {
            let bot = bot.ok_or(Problem::Missing)?;
            let hash = handoff::code_digest(&code).ok_or(pg::Error::TelegramExpired)?;
            telegram::bind_login(&mut tx, Some(bot), user, Some(telegram::Proof::Code(hash)))
                .await?;
            json!({"bound":true})
        }
        Action::Unlink { .. } => {
            if required && !operator {
                return Err(Problem::Forbidden);
            }
            let flow = binding.ok_or(Problem::Missing)?;
            sqlx::query("DELETE FROM telegram_registrations WHERE flow_id=$1")
                .bind(flow)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
            accounts::audit(
                &mut tx,
                Some(user),
                Some(user),
                "telegram_unbound",
                json!({"operator":operator}),
            )
            .await?;
            json!({"bound":false})
        }
        Action::Issue { .. } if !operator && !required => {
            let bot = bot.ok_or(Problem::Missing)?;
            if binding.is_some() {
                return Err(pg::Error::TelegramBound.into());
            }
            let secret = identity::token()?;
            let code = format!("TG-{secret}");
            sqlx::query("DELETE FROM telegram_pair_codes WHERE user_id=$1")
                .bind(user)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
            let expiry:chrono::DateTime<chrono::Utc>=sqlx::query_scalar(
                "INSERT INTO telegram_pair_codes(user_id,bot_id,token_hash) VALUES($1,$2,$3) RETURNING expires_at"
            ).bind(user).bind(bot).bind(identity::digest(&code).as_slice()).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
            accounts::audit(
                &mut tx,
                Some(user),
                Some(user),
                "telegram_pair_requested",
                json!({}),
            )
            .await?;
            json!({"code":code,"username":settings.username,"expires_at":expiry})
        }
        Action::Authorize { code, .. }
            if operator
                && settings.menu().services.ticket_admin
                && settings.menu().services.requests =>
        {
            let bot = bot.ok_or(Problem::Missing)?;
            if binding.is_some() {
                return Err(pg::Error::TelegramBound.into());
            }
            let hash = handoff::code_digest(&code).ok_or(pg::Error::TelegramExpired)?;
            let draft = telegram::find(&mut tx, bot, telegram::Proof::Code(hash), true).await?;
            if draft.stage != "bind" {
                return Err(pg::Error::TelegramExpired.into());
            }
            telegram::finish(&mut tx, &draft, user, false).await?;
            sqlx::query("INSERT INTO telegram_operators(flow_id) VALUES($1)")
                .bind(draft.flow_id)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
            sqlx::query(
                "UPDATE telegram_registrations SET community_next_at=NULL,notify_after=NULL WHERE flow_id=$1",
            )
            .bind(draft.flow_id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
            accounts::audit(
                &mut tx,
                Some(user),
                Some(user),
                "telegram_operator_authorized",
                json!({}),
            )
            .await?;
            json!({"bound":true})
        }
        _ => return Err(Problem::Forbidden),
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

impl cards::Buttons<'_> {
    pub(super) async fn pair_reader(
        &mut self,
        conn: &mut PgConnection,
        origin: &str,
        code: &str,
        menu: &menu::Menu,
        site: &accounts::Rules,
    ) -> Result<Value, pg::Error> {
        let invalid = || {
            menu.guest(
                self,
                site,
                Some("绑定码无效、已使用或已过期。请在网站的设备安全中重新生成。"),
            )
        };
        if code.len() != 46 || !code.starts_with("TG-") {
            return Ok(invalid());
        }
        let digest = identity::digest(code);
        let user:Option<Uuid>=sqlx::query_scalar(
            "SELECT user_id FROM telegram_pair_codes WHERE bot_id=$1 AND token_hash=$2 AND expires_at>now()"
        ).bind(self.binding.bot).bind(digest.as_slice()).fetch_optional(&mut *conn).await?;
        let Some(user) = user else {
            return Ok(invalid());
        };
        accounts::lock_user(conn, user).await?;
        let name:Option<String>=sqlx::query_scalar(
            "DELETE FROM telegram_pair_codes p USING users u,telegram_settings t
             WHERE p.user_id=$1 AND p.bot_id=$2 AND p.token_hash=$3 AND p.expires_at>clock_timestamp()
               AND u.user_id=p.user_id AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
               AND (u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())
               AND t.running AND NOT telegram_binding_required(p.user_id) AND t.bot_id=p.bot_id
               AND NOT EXISTS (SELECT FROM telegram_registrations b WHERE b.user_id=p.user_id)
             RETURNING u.username"
        ).bind(user).bind(self.binding.bot).bind(digest.as_slice()).fetch_optional(&mut *conn).await?;
        let Some(name) = name else {
            return Ok(invalid());
        };
        sqlx::query(
            "DELETE FROM telegram_registrations WHERE bot_id=$1 AND chat_id=$2 AND user_id IS NULL",
        )
        .bind(self.binding.bot)
        .bind(self.binding.chat)
        .execute(&mut *conn)
        .await?;
        let flow:Uuid=sqlx::query_scalar(
            "INSERT INTO telegram_registrations(bot_id,chat_id,user_id,stage,registered_at,expires_at)
             VALUES($1,$2,$3,'complete',now(),now()+interval '15 minutes') RETURNING flow_id"
        ).bind(self.binding.bot).bind(self.binding.chat).bind(user).fetch_one(&mut *conn).await?;
        accounts::audit(
            conn,
            Some(user),
            Some(user),
            "telegram_bound",
            json!({"registration":false,"from_web":true}),
        )
        .await?;
        self.scope = Some(flow);
        Ok(cards::receipt(
            origin,
            "✅ 绑定成功",
            &name,
            self.action("返回首页", "home"),
        ))
    }
}
