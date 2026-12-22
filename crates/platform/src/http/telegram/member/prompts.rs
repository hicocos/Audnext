//! Each binding has at most one text prompt or sensitive confirmation.
//! A callback identifies the exact preview and is consumed atomically.
use super::*;

impl Panel<'_> {
    pub(super) async fn leave_input(&self, conn: &mut PgConnection) -> Result<(), pg::Error> {
        sqlx::query("DELETE FROM telegram_inputs WHERE flow_id=$1")
            .bind(self.flow)
            .execute(conn)
            .await?;
        Ok(())
    }

    pub(super) fn prompt(&self, text: impl Into<String>) -> Value {
        card(text, vec![vec![self.buttons.action("取消", "cancel")]])
    }

    pub(super) async fn ask(
        &self,
        conn: &mut PgConnection,
        kind: &str,
        text: impl Into<String>,
    ) -> Result<Value, pg::Error> {
        self.ask_with_buttons(conn, kind, text, vec![]).await
    }

    pub(super) async fn ask_with_buttons(
        &self,
        conn: &mut PgConnection,
        kind: &str,
        text: impl Into<String>,
        mut actions: Vec<Value>,
    ) -> Result<Value, pg::Error> {
        self.leave_input(conn).await?;
        sqlx::query("INSERT INTO telegram_inputs(flow_id,kind) VALUES($1,$2)")
            .bind(self.flow)
            .bind(kind)
            .execute(conn)
            .await?;
        actions.push(self.buttons.action("取消", "cancel"));
        Ok(card(text, vec![actions]))
    }

    pub(super) async fn reply_to_prompt(
        &self,
        conn: &mut PgConnection,
        text: &str,
    ) -> Result<Value, pg::Error> {
        let prompt: Option<String> = sqlx::query_scalar(
            "SELECT kind FROM telegram_inputs WHERE flow_id=$1 AND valid_until>clock_timestamp()",
        )
        .bind(self.flow)
        .fetch_optional(&mut *conn)
        .await?;
        let s = &self.menu.services;
        if !self.view.site.maintenance {
            match prompt.as_deref() {
                Some("search") if self.view.active && s.search => {
                    return self.search(conn, text).await;
                }
                Some("request") if self.view.active && s.requests => {
                    return self.request(conn, text).await;
                }
                Some("voucher") if self.view.renewable && s.vouchers => {
                    return self.voucher(conn, "voucher", text).await;
                }
                _ => (),
            }
        }
        Ok(self.info("没有正在等待输入的操作。请用上一条消息中的按钮确认，或返回首页重新选择。"))
    }

    pub(super) async fn reset_password(
        &self,
        conn: &mut PgConnection,
        name: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        if !self.view.origin.starts_with("https://") {
            return Ok(self.info("密码重置需要 HTTPS 站点，请联系管理员。"));
        }
        if name == "reset" {
            let id:Uuid=sqlx::query_scalar(
                "INSERT INTO telegram_inputs(flow_id,kind,valid_until) VALUES($1,'reset',now()+interval '5 minutes') RETURNING prompt_id"
            ).bind(self.flow).fetch_one(conn).await?;
            return Ok(self.answer(
                "🔑 重置登录密码\n\n重置链接仅供本人使用。密码修改成功后，所有设备都要重新登录。请勿在聊天中输入密码。",
                vec![vec![self.buttons.action("生成一次性链接",&format!("resetok:{id}")),self.buttons.action("取消","cancel")]]));
        }
        let consumed=sqlx::query(
            "DELETE FROM telegram_inputs WHERE flow_id=$1 AND kind='reset' AND prompt_id=$2 AND valid_until>clock_timestamp()"
        ).bind(self.flow).bind(Uuid::parse_str(arg).ok()).execute(&mut *conn).await?;
        if consumed.rows_affected() != 1 {
            return Ok(self.info("确认已使用或过期，请重新开始。"));
        }
        sqlx::query("DELETE FROM account_tokens WHERE telegram_flow=$1")
            .bind(self.flow)
            .execute(&mut *conn)
            .await?;
        let secret = pg::identity::token()?;
        let until:DateTime<Utc>=sqlx::query_scalar(
            "INSERT INTO account_tokens(token_hash,user_id,purpose,expires_at,telegram_flow)
              VALUES($1,$2,'password',clock_timestamp()+interval '10 minutes',$3) RETURNING expires_at"
        ).bind(pg::identity::digest(&secret).as_slice()).bind(self.user).bind(self.flow).fetch_one(&mut *conn).await?;
        accounts::audit(
            conn,
            Some(self.user),
            Some(self.user),
            "password_reset_issued",
            json!({"source":"telegram"}),
        )
        .await?;
        Ok(self.answer(
            format!(
                "账号  {}\n\n请在 {} 前打开链接并设置新密码。链接限用一次，请勿转发。",
                clip(self.view.person.name, 60),
                local_time(until)
            ),
            vec![vec![link(
                "设置新密码",
                format!("{}/app/#tg-reset={secret}", self.view.origin),
            )]],
        ))
    }
}
