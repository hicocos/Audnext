//! Administrator-authored inbox messages. No feedback tickets or external
//! deliveries are created. An all-site message may also reach new accounts.
use super::*;
use crate::http::auth::single_header;
use axum::{http::HeaderName, routing::delete};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/messages", get(history).post(send))
        .route("/api/v1/admin/messages/preview", post(preview))
        .route("/api/v1/admin/messages/{message_id}", delete(recall))
        .route(
            "/api/v1/admin/messages/{message_id}/history",
            delete(remove_history),
        )
        .route(
            "/api/v1/admin/messages/{message_id}/future-users",
            put(future_users),
        )
        .route("/api/v1/me/messages/{message_id}", get(detail))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    title: String,
    body: String,
    audience: String,
    target_ids: Vec<Uuid>,
    #[serde(default)]
    include_future_users: bool,
}

impl Draft {
    fn normalize(&mut self) -> Result<(), Problem> {
        self.title = self.title.trim().to_owned();
        self.body = self.body.trim().to_owned();
        self.target_ids.sort_unstable();
        if !length(&self.title, 100)
            || self.title.chars().any(char::is_control)
            || !length(&self.body, 4000)
            || !matches!(self.audience.as_str(), "all" | "users" | "groups")
            || (self.audience == "all") != self.target_ids.is_empty()
            || (self.include_future_users && self.audience != "all")
            || self.target_ids.iter().any(Uuid::is_nil)
            || self.target_ids.windows(2).any(|pair| pair[0] == pair[1])
        {
            return Err(Problem::InvalidFields);
        }
        Ok(())
    }

    // Include the exact set, not just the count. An equal-sized change of
    // members between preview and send must require a new confirmation.
    fn snapshot(&self, actor: Uuid, recipients: &[Uuid]) -> String {
        let mut hash = Sha256::new();
        // Keep the legacy snapshot byte-for-byte when the option is off.
        if self.include_future_users {
            hash.update(b"site-message-v1-with-signups");
        } else {
            hash.update(b"site-message-v1");
        }
        hash.update(actor.as_bytes());
        for text in [&self.title, &self.body, &self.audience] {
            hash.update(text.as_bytes());
            hash.update([0]); // NUL is rejected on input
        }
        hash.update((self.target_ids.len() as u64).to_be_bytes());
        for id in self.target_ids.iter().chain(recipients) {
            hash.update(id.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    async fn recipients(&self, conn: &mut PgConnection, actor: Uuid) -> Result<Vec<Uuid>, Problem> {
        let cap: i32 = sqlx::query_scalar("SELECT admin_batch FROM account_limits($1)")
            .bind(actor)
            .fetch_one(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        if self.target_ids.len() > cap as usize {
            return Err(Problem::Quota("admin_batch", cap.into(), 1));
        }
        // One snapshot. EXISTS handles overlapping groups without fan-out.
        let (valid, users): (bool, Vec<Uuid>) = sqlx::query_as(
            "WITH selected_groups AS (
                 SELECT group_id FROM access_groups WHERE group_id=ANY($2) AND retired_at IS NULL
             )
             SELECT $1::text <> 'groups' OR (SELECT count(*) FROM selected_groups)=cardinality($2),
                ARRAY(SELECT u.user_id FROM users u
                      WHERE u.disabled_at IS NULL AND u.erased_at IS NULL AND
                        CASE $1
                          WHEN 'all' THEN true
                          WHEN 'users' THEN u.user_id=ANY($2)
                          WHEN 'groups' THEN EXISTS (
                              SELECT FROM access_group_members m JOIN selected_groups USING(group_id)
                              WHERE m.user_id=u.user_id)
                          ELSE false
                        END
                      ORDER BY u.user_id)",
        )
        .bind(&self.audience)
        .bind(&self.target_ids)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
        if !valid || (self.audience == "users" && self.target_ids.len() != users.len()) {
            return Err(changed());
        }
        if users.is_empty() {
            return Err(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "MESSAGE_NO_RECIPIENTS",
                "所选范围内没有可接收消息的账号。",
            ));
        }
        Ok(users)
    }
}

fn changed() -> Problem {
    Problem::Domain(
        StatusCode::CONFLICT,
        "MESSAGE_CHANGED",
        "收件人或消息内容已变化，请重新核对。",
    )
}

async fn preview(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let mut draft = typed_input::<Draft>(request).await?;
    draft.normalize()?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let users = draft.recipients(&mut conn, actor.user_id).await?;
    Ok(Json(json!({
        "recipient_count": users.len(),
        "snapshot": draft.snapshot(actor.user_id, &users)
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    draft: Draft,
    snapshot: String,
}

async fn send(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let key = single_header(&headers, HeaderName::from_static("idempotency-key"))
        .ok()
        .flatten()
        .ok_or(Problem::Invalid)
        .and_then(uuid)?;
    let mut input = typed_input::<Confirmation>(request).await?;
    if key.is_nil()
        || input.snapshot.len() != 64
        || !input.snapshot.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err(Problem::InvalidFields);
    }
    input.draft.normalize()?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let result = deliver(&mut tx, actor.user_id, key, &input).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

async fn previous(
    conn: &mut PgConnection,
    actor: Uuid,
    key: Uuid,
    input: &Confirmation,
) -> Result<Option<Value>, Problem> {
    let draft = &input.draft;
    let row: Option<(bool, Value)> = sqlx::query_as(
        "SELECT removed_at IS NULL AND snapshot=$3 AND title=$4 AND body=$5 AND audience=$6 AND target_ids=$7
                AND future_users_at_send=$8,
                jsonb_build_object('message_id',message_id,'recipient_count',recipient_count)
         FROM site_messages WHERE sender_id=$1 AND idempotency_key=$2",
    )
    .bind(actor)
    .bind(key)
    .bind(&input.snapshot)
    .bind(&draft.title)
    .bind(&draft.body)
    .bind(&draft.audience)
    .bind(&draft.target_ids)
    .bind(draft.include_future_users)
    .fetch_optional(conn)
    .await
    .map_err(pg::Error::from)?;
    match row {
        Some((false, _)) => Err(Problem::Conflict),
        Some((true, result)) => Ok(Some(result)),
        None => Ok(None),
    }
}

// Pairs with the shared lock in deliver_site_messages_on_signup. Take it
// before resolving the current audience so registration cannot fall between
// that snapshot and publication. Registrations may still run in parallel.
async fn lock_publication(conn: &mut PgConnection) -> Result<(), Problem> {
    sqlx::query("SELECT pg_advisory_xact_lock(6064872074)")
        .execute(conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(())
}

async fn deliver(
    conn: &mut PgConnection,
    actor: Uuid,
    key: Uuid,
    input: &Confirmation,
) -> Result<Value, Problem> {
    // A client may retry after losing the response. Do not resolve an
    // already-confirmed audience again, even after a recall or group change.
    if let Some(result) = previous(conn, actor, key, input).await? {
        return Ok(result);
    }
    let draft = &input.draft;
    if draft.include_future_users {
        lock_publication(conn).await?;
    }
    let users = draft.recipients(conn, actor).await?;
    if draft.snapshot(actor, &users) != input.snapshot {
        return Err(changed());
    }
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO site_messages(sender_id,idempotency_key,snapshot,title,body,audience,target_ids,recipient_count,
                                   future_users_at_send,include_future_users)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9)
         ON CONFLICT (sender_id,idempotency_key) DO NOTHING RETURNING message_id",
    )
    .bind(actor).bind(key).bind(&input.snapshot).bind(&draft.title).bind(&draft.body)
    .bind(&draft.audience).bind(&draft.target_ids).bind(users.len() as i64).bind(draft.include_future_users)
    .fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    let Some(id) = id else {
        return previous(conn, actor, key, input)
            .await?
            .ok_or(Problem::Conflict);
    };
    sqlx::query(
        "INSERT INTO site_message_recipients(message_id,user_id) SELECT $1,unnest($2::uuid[])",
    )
    .bind(id)
    .bind(&users)
    .execute(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    let receipt = json!({"message_id":id,"recipient_count":users.len()});
    store::audit(
        conn,
        None,
        Some(actor),
        "site_message_sent",
        json!({"message_id":id,"recipient_count":users.len(),"include_future_users":draft.include_future_users}),
    )
    .await?;
    Ok(receipt)
}

async fn history(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<After>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let page = query.map_err(|_| Problem::Invalid)?.0;
    let rows = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'message_id',m.message_id,'title',m.title,'body',m.body,'audience',m.audience,
            'targets',CASE m.audience
               WHEN 'groups' THEN ARRAY(SELECT name FROM access_groups WHERE group_id=ANY(m.target_ids) ORDER BY name)
               WHEN 'users' THEN ARRAY(SELECT coalesce(u.username,'已注销账号')
                                      FROM unnest(m.target_ids) t(id) LEFT JOIN users u
                                      ON u.user_id=t.id AND u.erased_at IS NULL ORDER BY 1)
               ELSE ARRAY[]::text[] END,
            'sender',s.username,'created_at',m.created_at,'recalled_at',m.recalled_at,
            'include_future_users',m.include_future_users AND m.recalled_at IS NULL,
            'future_users_revision',m.future_users_revision,
            'recipient_count',receipts.total,'new_user_count',receipts.total-m.recipient_count,
            'read_count',receipts.reads)
         FROM site_messages m JOIN users s ON m.sender_id=s.user_id
         CROSS JOIN LATERAL (
            SELECT count(*) AS total, count(r.read_at) AS reads
            FROM site_message_recipients r WHERE r.message_id=m.message_id
         ) receipts
         WHERE m.removed_at IS NULL AND ($1::uuid IS NULL OR (m.created_at,m.message_id) <
           (SELECT created_at,message_id FROM site_messages WHERE message_id=$1))
         ORDER BY m.created_at DESC,m.message_id DESC LIMIT 50",
    )
    .bind(page.after).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliverySetting {
    revision: i64,
    enabled: bool,
}

async fn future_users(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let message = id(path)?;
    let headers = request.headers().clone();
    let setting = typed_input::<DeliverySetting>(request).await?;
    if setting.revision < 1 {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    set_future_users(&mut tx, actor.user_id, message, setting).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_future_users(
    conn: &mut PgConnection,
    actor: Uuid,
    message: Uuid,
    setting: DeliverySetting,
) -> Result<(), Problem> {
    if setting.enabled {
        lock_publication(conn).await?;
    }
    let (eligible, enabled, revision): (bool, bool, i64) = sqlx::query_as(
        "SELECT audience='all' AND recalled_at IS NULL,include_future_users,future_users_revision
         FROM site_messages WHERE message_id=$1 AND removed_at IS NULL FOR UPDATE",
    )
    .bind(message)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if !eligible {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "MESSAGE_FUTURE_USERS_UNAVAILABLE",
            "只有未撤回的全站消息可以设置新用户接收。",
        ));
    }
    if enabled == setting.enabled {
        return Ok(());
    }
    if revision != setting.revision {
        return Err(Problem::Revision(revision));
    }
    sqlx::query(
        "UPDATE site_messages SET include_future_users=$2,future_users_revision=future_users_revision+1
         WHERE message_id=$1",
    )
    .bind(message)
    .bind(setting.enabled)
    .execute(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    store::audit(
        conn,
        None,
        Some(actor),
        "site_message_future_users_changed",
        json!({"message_id":message, "enabled":setting.enabled}),
    )
    .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveQuery {
    #[serde(default)]
    recall: bool,
}

enum Action {
    Recall,
    Remove { recall: bool },
}

async fn recall(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    change_message(api, headers, id(path)?, Action::Recall).await
}

async fn remove_history(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RemoveQuery>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let Query(opts) = query.map_err(|_| Problem::Invalid)?;
    change_message(
        api,
        headers,
        id(path)?,
        Action::Remove {
            recall: opts.recall,
        },
    )
    .await
}

async fn change_message(
    api: Api,
    headers: HeaderMap,
    message: Uuid,
    action: Action,
) -> Result<StatusCode, Problem> {
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    apply_change(&mut tx, actor.user_id, message, action).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn apply_change(
    conn: &mut PgConnection,
    actor: Uuid,
    message: Uuid,
    action: Action,
) -> Result<(), Problem> {
    let (active, removed): (bool, bool) = sqlx::query_as(
        "SELECT recalled_at IS NULL, removed_at IS NOT NULL
         FROM site_messages WHERE message_id=$1 FOR UPDATE",
    )
    .bind(message)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    // Retries, including concurrent requests from other administrators,
    // cannot repeat an audit entry or change a previous recall.
    if removed {
        return Ok(());
    }
    if active {
        if matches!(action, Action::Remove { recall: false }) {
            return Err(Problem::Domain(
                StatusCode::CONFLICT,
                "MESSAGE_NOT_RECALLED",
                "消息尚未撤回，请确认撤回并删除。",
            ));
        }
        sqlx::query("UPDATE site_messages SET recalled_at=clock_timestamp(), recalled_by=$2, include_future_users=false WHERE message_id=$1")
            .bind(message).bind(actor).execute(&mut *conn).await.map_err(pg::Error::from)?;
        store::audit(
            conn,
            None,
            Some(actor),
            "site_message_recalled",
            json!({"message_id":message}),
        )
        .await?;
    }
    if matches!(action, Action::Remove { .. }) {
        // The removal trigger clears the title, text and target list. Keep
        // dismissed cursors so that paging from a stale inbox still works.
        sqlx::query("UPDATE site_messages SET removed_at=clock_timestamp() WHERE message_id=$1")
            .bind(message)
            .execute(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        sqlx::query(
            "UPDATE site_message_recipients SET dismissed=true, read_at=NULL
                     WHERE message_id=$1 AND (NOT dismissed OR read_at IS NOT NULL)",
        )
        .bind(message)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
        store::audit(
            conn,
            None,
            Some(actor),
            "site_message_history_removed",
            json!({"message_id":message}),
        )
        .await?;
    } else if active {
        // Recall alone preserves the read count for the sender.
        sqlx::query("UPDATE site_message_recipients SET dismissed=true WHERE message_id=$1 AND NOT dismissed")
            .bind(message).execute(&mut *conn).await.map_err(pg::Error::from)?;
    }
    Ok(())
}

async fn detail(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let message = id(path)?;
    let (mut conn, actor, _) = api.authenticate(&headers, false, false).await?;
    let row = sqlx::query_scalar(
        "SELECT jsonb_build_object('message_id',message_id,'title',title,'body',body,'created_at',created_at)
         FROM site_messages JOIN site_message_recipients USING (message_id)
         WHERE message_id=$1 AND user_id=$2 AND NOT dismissed AND recalled_at IS NULL",
    )
    .bind(message).bind(actor.user_id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    Ok(Json(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Draft {
        Draft {
            title: " 书库更新 ".into(),
            body: " 第一行\n第二行 🌱 ".into(),
            audience: "groups".into(),
            target_ids: vec![Uuid::from_u128(2), Uuid::from_u128(1)],
            include_future_users: false,
        }
    }

    #[test]
    fn future_delivery_is_explicit_and_bound_to_the_preview() {
        let mut draft: Draft = serde_json::from_value(json!({
            "title":"公告","body":"欢迎","audience":"all","target_ids":[]
        }))
        .unwrap();
        assert!(!draft.include_future_users);
        let actor = Uuid::new_v4();
        let scope = draft.snapshot(actor, &[actor]);
        draft.include_future_users = true;
        draft.normalize().unwrap();
        assert_ne!(draft.snapshot(actor, &[actor]), scope);
        for audience in ["groups", "users"] {
            draft.audience = audience.into();
            draft.target_ids = vec![Uuid::new_v4()];
            assert!(draft.normalize().is_err());
        }
    }

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
    async fn new_accounts_only_receive_active_opted_in_messages_once() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        let actor = Uuid::new_v4();
        let before = Uuid::new_v4();
        let after = Uuid::new_v4();
        let skipped = Uuid::new_v4();
        let last = Uuid::new_v4();
        let insert = "INSERT INTO users(user_id,username,password_hash,is_operator)
                      VALUES($1,$1::uuid::text,'$argon2id$fixture',$2)";
        sqlx::query(insert)
            .bind(actor)
            .bind(true)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(insert)
            .bind(before)
            .bind(false)
            .execute(&mut *tx)
            .await
            .unwrap();
        let mut draft = Draft {
            audience: "all".into(),
            target_ids: vec![],
            include_future_users: true,
            ..sample()
        };
        draft.normalize().unwrap();
        let audience = draft.recipients(&mut tx, actor).await.unwrap();
        let input = Confirmation {
            snapshot: draft.snapshot(actor, &audience),
            draft,
        };
        let key = Uuid::new_v4();
        let receipt = deliver(&mut tx, actor, key, &input).await.unwrap();
        let id = Uuid::parse_str(receipt["message_id"].as_str().unwrap()).unwrap();
        sqlx::query(insert)
            .bind(after)
            .bind(false)
            .execute(&mut *tx)
            .await
            .unwrap();
        let fresh: bool = sqlx::query_scalar(
            "SELECT read_at IS NULL AND NOT dismissed FROM account_inbox
                                               WHERE user_id=$1 AND notification_id=$2",
        )
        .bind(after)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert!(fresh);
        let setting = |revision, enabled| DeliverySetting { revision, enabled };
        set_future_users(&mut tx, actor, id, setting(1, false))
            .await
            .unwrap();
        sqlx::query(insert)
            .bind(skipped)
            .bind(false)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert!(matches!(
            set_future_users(&mut tx, actor, id, setting(1, true)).await,
            Err(Problem::Revision(2))
        ));
        assert_eq!(deliver(&mut tx, actor, key, &input).await.unwrap(), receipt);
        set_future_users(&mut tx, actor, id, setting(2, true))
            .await
            .unwrap();
        sqlx::query("UPDATE users SET disabled_at=NULL WHERE user_id=$1")
            .bind(skipped)
            .execute(&mut *tx)
            .await
            .unwrap();
        let counts: (i64,i64) = sqlx::query_as(
            "SELECT count(*),count(*) FILTER (WHERE user_id=$2) FROM site_message_recipients WHERE message_id=$1"
        ).bind(id).bind(skipped).fetch_one(&mut *tx).await.unwrap();
        assert_eq!(counts, (audience.len() as i64 + 1, 0));
        apply_change(&mut tx, actor, id, Action::Recall)
            .await
            .unwrap();
        assert!(
            set_future_users(&mut tx, actor, id, setting(3, true))
                .await
                .is_err()
        );
        sqlx::query(insert)
            .bind(last)
            .bind(false)
            .execute(&mut *tx)
            .await
            .unwrap();
        let any: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM site_message_recipients WHERE message_id=$1 AND (user_id=$2 OR NOT dismissed))"
        ).bind(id).bind(last).fetch_one(&mut *tx).await.unwrap();
        assert!(!any);
        tx.rollback().await.unwrap();
    }

    #[test]
    fn each_audience_requires_unambiguous_targets() {
        let mut draft = sample();
        draft.normalize().unwrap();
        assert_eq!(draft.title, "书库更新");
        assert_eq!(draft.body, "第一行\n第二行 🌱");
        assert_eq!(draft.target_ids[0], Uuid::from_u128(1));
        draft.audience = "all".into();
        assert!(draft.normalize().is_err());
        draft.target_ids.clear();
        draft.normalize().unwrap();
        draft.audience = "users".into();
        assert!(draft.normalize().is_err());
        draft.target_ids = vec![Uuid::nil()];
        assert!(draft.normalize().is_err());
        draft.target_ids = vec![Uuid::new_v4(); 2];
        assert!(draft.normalize().is_err());
        draft.target_ids.pop();
        draft.normalize().unwrap();
        draft.audience = "other".into();
        assert!(draft.normalize().is_err());
    }

    #[test]
    fn validate_text_before_preview_or_send() {
        for title in [" ".into(), "a\nb".into(), "a\0b".into(), "长".repeat(101)] {
            assert!(Draft { title, ..sample() }.normalize().is_err());
        }
        for body in [" ".into(), "a\0b".into(), "长".repeat(4001)] {
            assert!(Draft { body, ..sample() }.normalize().is_err());
        }
        Draft {
            title: "新".repeat(100),
            body: "书".repeat(4000),
            ..sample()
        }
        .normalize()
        .unwrap();
    }

    #[test]
    fn confirmation_binds_sender_content_and_exact_audience() {
        let mut draft = sample();
        let actor = Uuid::new_v4();
        let users = [Uuid::new_v4(), Uuid::new_v4()];
        draft.normalize().unwrap();
        let scope = draft.snapshot(actor, &users);
        assert_ne!(scope, draft.snapshot(Uuid::new_v4(), &users));
        assert_ne!(scope, draft.snapshot(actor, &[users[0], Uuid::new_v4()]));
        draft.target_ids.reverse();
        draft.normalize().unwrap();
        assert_eq!(scope, draft.snapshot(actor, &users));
        draft.body.push('。');
        assert_ne!(scope, draft.snapshot(actor, &users));
        draft.body.pop();
        draft.audience = "users".into();
        assert_ne!(scope, draft.snapshot(actor, &users));
    }

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
    async fn delivery_is_exact_replay_safe_and_account_scoped() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        let actor = Uuid::new_v4();
        let reader = Uuid::new_v4();
        let other = Uuid::new_v4();
        let disabled = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users(user_id,username,password_hash,is_operator,disabled_at)
             SELECT id,id::text,'$argon2id$fixture',id=$2,CASE WHEN id=$3 THEN now() END
             FROM unnest($1::uuid[]) t(id)",
        )
        .bind([actor, reader, other, disabled].as_slice())
        .bind(actor)
        .bind(disabled)
        .execute(&mut *tx)
        .await
        .unwrap();
        let mut draft = Draft {
            audience: "users".into(),
            target_ids: vec![disabled],
            ..sample()
        };
        assert!(draft.recipients(&mut tx, actor).await.is_err());
        draft.target_ids = vec![reader];
        draft.normalize().unwrap();
        let recipients = draft.recipients(&mut tx, actor).await.unwrap();
        assert_eq!(recipients, [reader]);
        let mut input = Confirmation {
            snapshot: draft.snapshot(actor, &recipients),
            draft,
        };
        let key = Uuid::new_v4();
        let sent = deliver(&mut tx, actor, key, &input).await.unwrap();
        assert_eq!(deliver(&mut tx, actor, key, &input).await.unwrap(), sent);
        input.draft.body.push('!');
        assert!(deliver(&mut tx, actor, key, &input).await.is_err());
        assert!(
            deliver(&mut tx, actor, Uuid::new_v4(), &input)
                .await
                .is_err()
        );
        let message = Uuid::parse_str(sent["message_id"].as_str().unwrap()).unwrap();
        let visible: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM account_inbox WHERE notification_id=$1 AND NOT dismissed",
        )
        .bind(message)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(visible, [reader]);
        sqlx::query("UPDATE site_message_recipients SET read_at=now() WHERE message_id=$1")
            .bind(message)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT erase_reader_account($1)")
            .bind(reader)
            .execute(&mut *tx)
            .await
            .unwrap();
        let counts: (i64,i64,bool) = sqlx::query_as(
            "SELECT count(r.user_id),count(r.read_at),bool_and(m.target_ids[1] IS NULL)
             FROM site_messages m JOIN site_message_recipients r USING(message_id) WHERE message_id=$1"
        ).bind(message).fetch_one(&mut *tx).await.unwrap();
        assert_eq!(counts, (0, 1, true));
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
    async fn removing_history_clears_content_and_prevents_replay() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        let actor = Uuid::new_v4();
        let reader = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users(user_id,username,password_hash,is_operator)
             SELECT id,id::text,'$argon2id$fixture',id=$2 FROM unnest($1::uuid[]) t(id)",
        )
        .bind([actor, reader].as_slice())
        .bind(actor)
        .execute(&mut *tx)
        .await
        .unwrap();
        let mut draft = Draft {
            audience: "users".into(),
            target_ids: vec![reader],
            ..sample()
        };
        draft.normalize().unwrap();
        let input = Confirmation {
            snapshot: draft.snapshot(actor, &[reader]),
            draft,
        };
        for combined in [false, true] {
            let key = Uuid::new_v4();
            let sent = deliver(&mut tx, actor, key, &input).await.unwrap();
            let id = Uuid::parse_str(sent["message_id"].as_str().unwrap()).unwrap();
            assert!(matches!(
                apply_change(&mut tx, actor, id, Action::Remove { recall: false }).await,
                Err(Problem::Domain(
                    StatusCode::CONFLICT,
                    "MESSAGE_NOT_RECALLED",
                    _
                ))
            ));
            let visible: bool = sqlx::query_scalar(
                "SELECT NOT dismissed FROM account_inbox WHERE notification_id=$1 AND user_id=$2",
            )
            .bind(id)
            .bind(reader)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            assert!(visible);
            if !combined {
                apply_change(&mut tx, actor, id, Action::Recall)
                    .await
                    .unwrap();
                let title: String = sqlx::query_scalar(
                    "SELECT title FROM site_messages WHERE message_id=$1 AND removed_at IS NULL",
                )
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
                assert_eq!(title, input.draft.title);
            }
            for _ in 0..2 {
                apply_change(&mut tx, actor, id, Action::Remove { recall: combined })
                    .await
                    .unwrap();
            }
            let cleared: bool = sqlx::query_scalar(
                "SELECT recalled_at IS NOT NULL AND removed_at IS NOT NULL AND title IS NULL
                   AND body IS NULL AND target_ids IS NULL AND dismissed AND read_at IS NULL
                 FROM site_messages JOIN site_message_recipients USING(message_id)
                 WHERE message_id=$1 AND user_id=$2",
            )
            .bind(id)
            .bind(reader)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            assert!(cleared);
            assert!(matches!(
                deliver(&mut tx, actor, key, &input).await,
                Err(Problem::Conflict)
            ));
            let events: Vec<String> = sqlx::query_scalar(
                "SELECT action FROM account_events WHERE actor=$1 AND details->>'message_id'=$2 ORDER BY event_id"
            ).bind(actor).bind(id.to_string()).fetch_all(&mut *tx).await.unwrap();
            assert_eq!(
                events,
                [
                    "site_message_sent",
                    "site_message_recalled",
                    "site_message_history_removed"
                ]
            );
        }
        tx.rollback().await.unwrap();
    }
}
