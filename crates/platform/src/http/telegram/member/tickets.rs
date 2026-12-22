use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use pg::requests;

fn label(status: &str) -> &'static str {
    match status {
        "open" => "待处理",
        "working" => "已受理",
        _ => "已完成",
    }
}

const FORM: &str = "作品名称：\n演播者：\n平台：\n是否完结：\n目前集数：\n作品链接：";

/// Older clients used a type prefix in slash commands. A prompted title may
/// actually start with "Book" or "播客", so only remove it in that syntax.
pub(super) fn command_body(raw: &str) -> &str {
    match raw.split_once(' ') {
        Some((kind, text))
            if matches!(
                kind.to_ascii_lowercase().as_str(),
                "book" | "书" | "podcast" | "播客"
            ) =>
        {
            text.trim()
        }
        _ => raw,
    }
}

fn description(text: &str) -> Option<String> {
    let text = text.trim();
    if !menu::clean(text, 1200, true) {
        return None;
    }
    let lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let field = lines.iter().enumerate().find_map(|(n, line)| {
        let (key, title) = line.split_once(['：', ':'])?;
        matches!(key.trim(), "作品名称" | "书名" | "名字").then_some((n, title.trim()))
    });
    let (index, title) = field.unwrap_or((0, *lines.first()?));
    if !menu::clean(title, 200, false) {
        return None;
    }
    Some(
        std::iter::once(title)
            .chain(
                lines
                    .iter()
                    .enumerate()
                    .filter_map(|(n, &s)| (n != index).then_some(s)),
            )
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[derive(sqlx::FromRow)]
struct Detail {
    feedback_id: Uuid,
    message: String,
    reply: Option<String>,
    status: String,
    revision: i64,
    created_at: DateTime<Utc>,
    username: String,
}

impl Detail {
    fn title(&self) -> String {
        clip(self.message.lines().next().unwrap_or_default(), 40)
    }
    fn view(&self, operator: bool) -> String {
        let mut text = format!(
            "📮 求书工单 · {}\n提交时间  {}",
            label(&self.status),
            local_time(self.created_at)
        );
        if operator {
            text.push_str(&format!("\n读者  {}", clip(&self.username, 60)));
        }
        text.push_str(&format!("\n\n{}", self.message));
        if let Some(reply) = &self.reply {
            text.push_str(&format!("\n\n管理员回复\n{}", clip(reply, 550)));
        }
        text
    }
}

pub(in crate::http::telegram) fn actions(
    buttons: &Buttons<'_>,
    id: Uuid,
    revision: i64,
    open: bool,
) -> Vec<Vec<Value>> {
    let key = format!("{}:{revision}", URL_SAFE_NO_PAD.encode(id.as_bytes()));
    let mut first = vec![];
    if open {
        first.push(buttons.action("接受请求", &format!("take:{key}")))
    }
    first.push(buttons.action("回复工单", &format!("say:{key}")));
    vec![
        first,
        vec![buttons.action("已入库 / 完成", &format!("done:{key}"))],
    ]
}

fn target(arg: &str) -> Option<(Uuid, i64)> {
    let (id, revision) = arg.split_once(':')?;
    Some((
        Uuid::from_slice(&URL_SAFE_NO_PAD.decode(id).ok()?).ok()?,
        revision.parse().ok()?,
    ))
}

impl Panel<'_> {
    pub(super) async fn request(
        &self,
        conn: &mut PgConnection,
        raw: &str,
    ) -> Result<Value, pg::Error> {
        let Some(message) = description(&raw.replacen('|', "\n", 1)) else {
            let hint = if raw.is_empty() {
                self.menu.services.request_hint.as_str()
            } else {
                "请填写书名（最多 200 字），可另起一行补充版本。全文不超过 1200 字。"
            };
            return self.ask_with_buttons(
                conn,"request",
                format!("📮 求有声书\n\n{hint}\n\n最多同时保留 3 张待处理工单。请勿发送密码或个人联系方式。"),
                vec![json!({"text":"复制填写模板","copy_text":{"text":FORM}})]
            ).await;
        };
        self.leave_input(conn).await?;
        let text = match requests::create(conn, self.user, &message, "telegram").await {
            Ok(_) => format!(
                "✅ 求书工单已提交\n\n《{}》 · 待处理\n管理员处理后会在这里通知你。",
                clip(message.lines().next().unwrap_or(""), 80)
            ),
            Err(pg::Error::Reused) => "这本书已经有待处理工单，请查看原工单。".to_owned(),
            Err(pg::Error::Capacity) => {
                "最多同时保留 3 张待处理工单，请等待管理员处理。".to_owned()
            }
            Err(pg::Error::Quota(..)) => "过去 24 小时的反馈次数已用完，请稍后再试。".to_owned(),
            Err(err) => return Err(err),
        };
        Ok(self.answer(text, vec![vec![self.buttons.action("我的工单", "tickets")]]))
    }

    pub(super) async fn tickets(
        &self,
        conn: &mut PgConnection,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        self.ticket_list(conn, arg, false).await
    }

    async fn ticket_list(
        &self,
        conn: &mut PgConnection,
        arg: &str,
        operator: bool,
    ) -> Result<Value, pg::Error> {
        let id = Uuid::parse_str(arg).ok();
        if !arg.is_empty() && id.is_none() {
            return Ok(self.info("工单编号无效。"));
        }
        let rows:Vec<Detail>=sqlx::query_as(
            "SELECT f.feedback_id,f.message,f.status,f.revision,f.reply,f.created_at,u.username
             FROM feedback f JOIN users u USING(user_id)
             WHERE f.category='request' AND ($1::uuid IS NULL OR f.feedback_id=$1)
               AND CASE WHEN $2 THEN f.status<>'resolved' AND f.admin_hidden_revision IS DISTINCT FROM f.revision
                 ELSE f.user_id=$3 AND f.reader_hidden_revision IS DISTINCT FROM f.revision END
             ORDER BY CASE WHEN $2 THEN f.created_at END,f.created_at DESC,f.feedback_id LIMIT 10"
        ).bind(id).bind(operator).bind(self.user).fetch_all(conn).await?;
        let mut buttons = vec![];
        let title = if operator {
            "工单管理"
        } else {
            "我的工单"
        };
        let action = if operator { "view" } else { "ticket" };
        let mut text = format!("📮 {title}\n");
        if rows.is_empty() {
            text.push_str(if id.is_some() {
                "\n该工单不存在或已处理。"
            } else if operator {
                "\n暂无待处理工单。"
            } else {
                "\n暂无求书工单。"
            });
        } else if id.is_some() {
            let item = &rows[0];
            text = item.view(operator);
            if operator {
                buttons = actions(
                    self.buttons,
                    item.feedback_id,
                    item.revision,
                    item.status == "open",
                );
            }
        } else {
            for (n, item) in rows.iter().enumerate() {
                let caption = format!("{} · {} · {}", n + 1, label(&item.status), item.title());
                buttons.push(vec![self.buttons.action(
                    &caption,
                    &format!("{action}:{}", item.feedback_id.simple()),
                )]);
            }
            text.push_str(if operator {
                "\n按提交时间从早到晚，最多列出 10 张。请选择要处理的工单。"
            } else {
                "\n选择工单查看详情和管理员回复，最多显示最近 10 张。"
            });
        }
        if operator {
            buttons.push(vec![self.buttons.action("刷新工单", "queue")]);
        } else {
            buttons.push(vec![
                self.personal("网页查看", "?tab=feedback"),
                self.buttons.action("提交求书", "request"),
            ]);
        }
        Ok(self.answer(text, buttons))
    }

    pub(super) async fn operator(
        &self,
        conn: &mut PgConnection,
        name: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        if !self.menu.services.requests {
            return Ok(self.info("求书工单已暂停。"));
        }
        let stale = || {
            self.answer(
                "工单已更新或不存在，请重新选择。",
                vec![vec![self.buttons.action("刷新工单", "queue")]],
            )
        };
        let (id, expected, reply) = match name {
            "queue" | "view" => return self.ticket_list(conn, arg, true).await,
            "take" | "say" | "done" => {
                let Some((id, revision)) = target(arg) else {
                    return Ok(stale());
                };
                (id, revision, None)
            }
            "text" => {
                let prompt: Option<(Uuid, i64)> = sqlx::query_as(
                    "SELECT feedback_id,feedback_revision FROM telegram_inputs
                     WHERE flow_id=$1 AND kind='reply' AND valid_until>clock_timestamp()",
                )
                .bind(self.flow)
                .fetch_optional(&mut *conn)
                .await?;
                let Some((id, revision)) = prompt else {
                    return Ok(self.info("回复流程已结束，请重新选择工单。"));
                };
                if !menu::clean(arg, 500, true) {
                    return Ok(self.prompt("请发送 1 至 500 字的回复，或点取消。"));
                }
                self.leave_input(conn).await?;
                (id, revision, Some(arg))
            }
            _ => {
                let pending:i64=sqlx::query_scalar(
                    "SELECT count(*) FROM feedback WHERE category='request' AND status<>'resolved' AND admin_hidden_revision IS DISTINCT FROM revision"
                ).fetch_one(conn).await?;
                return Ok(card(
                    format!(
                        "📮 工单管理\n\n待处理和已受理  {pending} 张\n可在私聊接受、回复或完成工单。账号与权限请在网页管理。"
                    ),
                    vec![
                        vec![
                            self.buttons.action("查看工单", "queue"),
                            self.buttons.action("刷新", "admin"),
                        ],
                        vec![link(
                            "网页控制台",
                            format!("{}/app/#/admin/feedback", self.view.origin),
                        )],
                    ],
                ));
            }
        };
        let old = match requests::lock(conn, id).await {
            Ok(ticket)
                if ticket.category == "request"
                    && ticket.revision == expected
                    && ticket.status != "resolved" =>
            {
                ticket
            }
            Ok(_) | Err(pg::Error::Missing) => return Ok(stale()),
            Err(e) => return Err(e),
        };
        if name == "say" {
            sqlx::query("INSERT INTO telegram_inputs(flow_id,kind,feedback_id,feedback_revision) VALUES($1,'reply',$2,$3)")
                .bind(self.flow).bind(id).bind(expected).execute(conn).await?;
            return Ok(self.prompt(
                "请在 10 分钟内直接发送给读者的回复（1 至 500 字）。发送 /cancel 可以取消。",
            ));
        }
        let state = if name == "done" {
            "resolved"
        } else {
            "working"
        };
        let job = old.job_id;
        requests::review(
            conn,
            old,
            requests::Review {
                id,
                actor: self.user,
                status: state,
                reply,
                job,
                request_id: None,
                relay: self.buttons.relay,
            },
        )
        .await?;
        let text = if reply.is_some() {
            "已回复，读者可在个人中心查看。"
        } else if state == "working" {
            "已接受工单。"
        } else {
            "已完成工单。"
        };
        Ok(self.answer(text, vec![vec![self.buttons.action("继续处理", "queue")]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn free_text_and_multiline_forms_keep_a_useful_title() {
        assert_eq!(
            description("作品名称：山海经\n演播者：甲").as_deref(),
            Some("山海经\n演播者：甲")
        );
        assert_eq!(
            description(" 南方 \n 第二版 ").as_deref(),
            Some("南方\n第二版")
        );
        assert_eq!(description("作品名称：\n平台：电台"), None);
        assert!(description(FORM).is_none());
        for kind in ["BOOK", "书", "PodCast", "播客"] {
            let text = format!("{kind} 山海经");
            assert_eq!(command_body(&text), "山海经");
        }
        assert_eq!(description("Book of Days").as_deref(), Some("Book of Days"));
        assert!(description(&"长".repeat(201)).is_none());
    }
}
