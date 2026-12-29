//! Runs entirely in an outer transaction against a disposable migrated DB.
use super::*;
use commands::Input;
use pg::identity;
use sqlx::{Connection, PgConnection};

async fn input(
    conn: &mut PgConnection,
    key: &Key,
    who: Binding,
    menu: &menu::Menu,
    input: Input<'_>,
) -> Value {
    let mut buttons = Buttons {
        relay: false,
        key,
        binding: who,
        revision: 3,
        scope: None,
    };
    let result = buttons
        .respond(conn, "https://reader.example.org", input, menu)
        .await
        .unwrap();
    for row in result["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
    {
        for button in row.as_array().unwrap() {
            if let Some(data) = button["callback_data"].as_str() {
                assert!(data.len() <= 64, "callback too long: {data}");
            }
        }
    }
    result
}

fn button<'a>(card: &'a Value, label: &str) -> &'a str {
    card["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|button| button["text"].as_str().unwrap().contains(label))
        .and_then(|button| button["callback_data"].as_str())
        .unwrap_or_else(|| panic!("button {label} missing: {card}"))
}

fn shows(card: Value, label: &str) {
    assert!(
        card["text"].as_str().unwrap().contains(label),
        "expected {label}: {card}"
    );
}

async fn database() -> PgConnection {
    let url =
        std::fs::read_to_string(std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap()).unwrap();
    PgConnection::connect(url.trim()).await.unwrap()
}

async fn bind(conn: &mut PgConnection, who: Binding, user: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO telegram_registrations(bot_id,chat_id,user_id,stage,registered_at,expires_at)
         VALUES($1,$2,$3,'complete',now(),now()+interval '1 day') RETURNING flow_id",
    )
    .bind(who.bot)
    .bind(who.chat)
    .bind(user)
    .fetch_one(conn)
    .await
    .unwrap()
}

async fn setup(conn: &mut PgConnection, menu: &menu::Menu) -> (Binding, Uuid, Uuid) {
    let actor = identity::create_user(
        conn,
        &format!("Operator-{}", Uuid::new_v4()),
        "$argon2id$test",
        true,
    )
    .await
    .unwrap();
    let reader = identity::create_user(
        conn,
        &format!("Reader-{}", Uuid::new_v4()),
        "$argon2id$test",
        false,
    )
    .await
    .unwrap();
    let who = Binding {
        owner: actor,
        ..binding()
    };
    sqlx::raw_sql(
        "UPDATE site_rules SET registration='invite',maintenance=false,points_enabled=true,checkin_points=5;
         UPDATE telegram_settings SET enabled=false,running=false;
         DELETE FROM telegram_registrations;"
    ).execute(&mut *conn).await.unwrap();
    sqlx::query("UPDATE users SET membership_expires_at=now()+interval '90 days',points_balance=1000 WHERE user_id=$1")
        .bind(reader).execute(&mut *conn).await.unwrap();
    sqlx::query("UPDATE telegram_settings SET revision=3,owner_id=$1,bot_id=$2,chat_id=$2,username='example_bot',
          enabled_at=now(),running=true,token_ciphertext=$3,menu=$4")
        .bind(actor).bind(who.bot).bind([1u8;64].as_slice()).bind(json!(menu)).execute(&mut *conn).await.unwrap();
    (who, reader, actor)
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn lines_button_replies_with_the_configured_names_urls_and_spacing() {
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[42; 32]).unwrap();
    let mut config = json!(menu::Menu::default());
    let button_config = config["buttons"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    button_config["enabled"] = json!(true);
    button_config["urls"] = json!([
        "https://a.example.org/",
        "https://cf.example.org/",
        "https://a.example.org/abs"
    ]);
    button_config["url_prefixes"] = json!(["直连线路：\n", "CF线路：\n", "ABS兼容线路：\n"]);
    let menu: menu::Menu = serde_json::from_value(config).unwrap();
    assert!(menu.valid());
    let (who, user, _) = setup(&mut tx, &menu).await;
    let guest = input(&mut tx, &key, who, &menu, Input::Start).await;
    assert!(!guest.to_string().contains("线路"));
    bind(&mut tx, who, user).await;
    let home = input(&mut tx, &key, who, &menu, Input::Start).await;
    let click = Input::Callback(button(&home, "线路"));
    let reply = input(&mut tx, &key, who, &menu, click).await;
    assert_eq!(
        reply["text"],
        "直连线路：\nhttps://a.example.org/\nCF线路：\nhttps://cf.example.org/\nABS兼容线路：\nhttps://a.example.org/abs"
    );
    assert_eq!(
        reply["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let disabled = menu::Menu::default();
    let stale = input(&mut tx, &key, who, &disabled, click).await;
    assert!(!stale.to_string().contains("a.example.org"));
    assert!(
        !input(&mut tx, &key, who, &disabled, Input::Start)
            .await
            .to_string()
            .contains("线路")
    );
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn private_flows_survive_reentry_and_use_shared_tickets() {
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[11; 32]).unwrap();
    let mut menu = menu::Menu::default();
    menu.services.ticket_admin = true;
    let (who, user, admin) = setup(&mut tx, &menu).await;
    let operator = Binding {
        chat: who.chat + 1,
        ..who
    };
    let flow = bind(&mut tx, operator, admin).await;
    assert!(
        pg::telegram::registration(&mut tx, None, None, false)
            .await
            .unwrap()
            .is_none()
    );
    let code = format!("TG-{}", identity::token().unwrap());
    sqlx::query("INSERT INTO telegram_pair_codes(user_id,bot_id,token_hash) VALUES($1,$2,$3)")
        .bind(user)
        .bind(who.bot)
        .bind(identity::digest(&code).as_slice())
        .execute(&mut *tx)
        .await
        .unwrap();
    macro_rules! ask {
        ($who:expr,$value:expr) => {
            input(&mut tx, &key, $who, &menu, $value).await
        };
    }
    shows(ask!(who, Input::Pair(&code)), "绑定成功");
    shows(
        ask!(
            Binding {
                chat: who.chat + 2,
                ..who
            },
            Input::Pair(&code)
        ),
        "绑定码无效",
    );
    shows(ask!(who, Input::Command("search", "")), "作者");
    shows(ask!(who, Input::Text("不存在的作品")), "暂无匹配");
    shows(ask!(who, Input::Command("recent", "")), "暂无可继续");
    shows(ask!(who, Input::Command("library", "")), "暂无可收听");
    shows(ask!(who, Input::Command("request", "")), "求有声书");
    shows(
        ask!(who, Input::Text("作品名称：山海经\n作者：甲")),
        "已提交",
    );
    shows(ask!(who, Input::Command("request", "山海经")), "已经有");
    shows(ask!(who, Input::Command("request", "第二本")), "已提交");
    shows(ask!(who, Input::Command("request", "第三本")), "已提交");
    shows(ask!(who, Input::Command("request", "第四本")), "最多同时");
    shows(ask!(operator, Input::Command("admin", "")), "核对授权");
    sqlx::query("INSERT INTO telegram_operators(flow_id) VALUES($1)")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    let list = ask!(operator, Input::Command("queue", ""));
    let ticket = ask!(operator, Input::Callback(button(&list, "山海经")));
    let accept = button(&ticket, "接受请求");
    shows(ask!(who, Input::Callback(accept)), "失效");
    shows(ask!(operator, Input::Callback(accept)), "已接受");
    shows(ask!(operator, Input::Callback(accept)), "已更新");
    let ticket = ask!(operator, Input::Callback(button(&list, "山海经")));
    shows(
        ask!(operator, Input::Callback(button(&ticket, "回复工单"))),
        "回复",
    );
    shows(ask!(operator, Input::Text("查找中，请留意消息")), "已回复");
    let list = ask!(who, Input::Command("tickets", ""));
    shows(
        ask!(who, Input::Callback(button(&list, "山海经"))),
        "查找中",
    );
    let notices: i64 =
        sqlx::query_scalar("SELECT count(*) FROM feedback_notifications WHERE user_id=$1")
            .bind(user)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(notices, 2);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn points_security_and_renewal_confirmations_are_single_use() {
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[22; 32]).unwrap();
    let mut menu = menu::Menu::default();
    menu.services.vouchers = true;
    menu.services.auto_renew = true;
    menu.services.password_reset = true;
    menu.services.leaderboard = true;
    let (who, user, actor) = setup(&mut tx, &menu).await;
    let flow = bind(&mut tx, who, user).await;
    macro_rules! ask {
        ($value:expr) => {
            input(&mut tx, &key, who, &menu, $value).await
        };
    }
    shows(ask!(Input::Command("checkin", "")), "签到成功");
    shows(ask!(Input::Command("checkin", "")), "今日已签到");
    shows(ask!(Input::Command("points", "")), "1005");
    let board = ask!(Input::Command("board", ""));
    let board = ask!(Input::Callback(button(&board, "自愿加入")));
    assert!(!board.to_string().contains("Reader-"));
    shows(
        ask!(Input::Callback(button(&board, "退出排行榜"))),
        "已退出",
    );
    let reset = ask!(Input::Command("reset", ""));
    let yes = button(&reset, "生成一次性链接");
    let link = ask!(Input::Callback(yes));
    assert!(
        link["reply_markup"]["inline_keyboard"][0][0]["url"]
            .as_str()
            .unwrap()
            .contains("#tg-reset=")
    );
    shows(ask!(Input::Callback(yes)), "已使用");
    let voucher = operations::issue(&mut tx, actor, 14, 3, &key.invites)
        .await
        .ok()
        .unwrap();
    let code = voucher["code"].as_str().unwrap();
    let quote = ask!(Input::Command("voucher", code));
    let confirm = button(&quote, "确认续期");
    shows(ask!(Input::Callback(confirm)), "续期成功");
    shows(ask!(Input::Callback(confirm)), "已使用");
    shows(ask!(Input::Command("voucher", code)), "已使用");
    let home = ask!(Input::Start);
    let rewards = ask!(Input::Callback(button(&home, "积分与邀请")));
    let quote = ask!(Input::Callback(button(&rewards, "到期自动续期")));
    let confirm = button(&quote, "同意并开启");
    shows(ask!(Input::Callback(confirm)), "已开启");
    shows(ask!(Input::Callback(confirm)), "失效");
    sqlx::query(
        "UPDATE users SET membership_expires_at=now()-interval '5 minutes' WHERE user_id=$1",
    )
    .bind(user)
    .execute(&mut *tx)
    .await
    .unwrap();
    let price = pg::accounts::membership::policy(&mut tx)
        .await
        .unwrap()
        .price(30);
    // Changing the price must never silently raise the agreed ceiling.
    sqlx::query("UPDATE site_rules SET points_per_day=points_per_day+5")
        .execute(&mut *tx)
        .await
        .unwrap();
    delivery::renewals::renew_one(&mut tx, user, flow)
        .await
        .unwrap();
    let still_expired: (i64, bool) = sqlx::query_as(
        "SELECT points_balance,membership_expires_at<=now() FROM users WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(still_expired, (1005, true));
    sqlx::query("UPDATE site_rules SET points_per_day=points_per_day-5")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE telegram_registrations SET auto_renew_after=NULL WHERE flow_id=$1")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    for _ in 0..2 {
        delivery::renewals::renew_one(&mut tx, user, flow)
            .await
            .unwrap();
    }
    let data: (i64, bool) = sqlx::query_as(
        "SELECT points_balance,membership_expires_at>now() FROM users WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(data, (1005 - price, true));
    // Revocation on another client also cancels a pending private quote.
    shows(ask!(Input::Command("auto_off", "")), "已关闭");
    let quote = ask!(Input::Command("auto", ""));
    let stale = button(&quote, "同意并开启");
    pg::telegram::Preference::AutoRenew(None)
        .apply(&mut tx, user, flow)
        .await
        .unwrap();
    shows(ask!(Input::Callback(stale)), "失效");
    sqlx::query("DELETE FROM telegram_registrations WHERE flow_id=$1")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account_tokens WHERE user_id=$1 AND purpose='password'",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(left, 0);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn referral_registration_and_broadcast_opt_out() {
    use pg::accounts::invites::{join, verification::Email};
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[33; 32]).unwrap();
    let mut menu = menu::Menu::default();
    menu.services.referrals = true;
    menu.services.announcements = true;
    let (who, user, actor) = setup(&mut tx, &menu).await;
    let friend = Binding {
        chat: who.chat + 1,
        ..who
    };
    bind(&mut tx, who, user).await;
    macro_rules! ask {
        ($who:expr,$value:expr) => {
            input(&mut tx, &key, $who, &menu, $value).await
        };
    }
    let invite = ask!(who, Input::Command("referral", ""));
    assert_eq!(ask!(who, Input::Command("referral", "")), invite);
    let code = invite["reply_markup"]["inline_keyboard"][0][0]["copy_text"]["text"]
        .as_str()
        .unwrap();
    let link = invite["reply_markup"]["inline_keyboard"][1][0]["copy_text"]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        link,
        format!("https://t.me/example_bot?start=invite_{code}")
    );
    let deep = format!("/start {}", link.split_once("?start=").unwrap().1);
    let parsed = commands::parse(&deep, "example_bot").unwrap();
    assert_eq!(parsed, Input::Invitation(code));
    shows(ask!(friend, parsed), "30 天");
    let name = format!("New-{}", Uuid::new_v4());
    let password = ask!(friend, Input::Text(&name));
    let url = password["reply_markup"]["inline_keyboard"][0][0]["web_app"]["url"]
        .as_str()
        .unwrap();
    let proof = pg::telegram::Proof::Ticket {
        hash: identity::digest(url.split_once("#tg-register=").unwrap().1),
        peer: Some(friend.chat),
    };
    let email = || Email {
        address: None,
        code: None,
        key: &key.invites,
    };
    join(&mut tx, &name, "$argon2id$test", None, email(), Some(proof))
        .await
        .unwrap();
    assert!(
        join(&mut tx, &name, "$argon2id$test", None, email(), Some(proof))
            .await
            .is_err()
    );
    shows(ask!(who, Input::Command("points", "")), "1050");
    let initial = operations::preview(&mut tx, actor, 3, "active", "测试公告")
        .await
        .ok()
        .unwrap();
    assert_eq!(initial["recipients"], 2);
    shows(
        ask!(friend, commands::parse("退订通知", "example_bot").unwrap()),
        "未订阅",
    );
    let home = ask!(who, Input::Start);
    let settings = ask!(who, Input::Callback(button(&home, "账号与通知")));
    let news = ask!(who, Input::Callback(button(&settings, "站点通知")));
    let off = ask!(who, Input::Callback(button(&news, "退订通知")));
    shows(
        ask!(who, Input::Callback(button(&off, "订阅站点通知"))),
        "已订阅",
    );
    let next = operations::preview(&mut tx, actor, 3, "active", "测试公告")
        .await
        .ok()
        .unwrap();
    assert_eq!(next["recipients"], 1);
    let id = Uuid::parse_str(next["broadcast_id"].as_str().unwrap()).unwrap();
    assert!(operations::confirm(&mut tx, actor, 3, id, 2).await.is_err());
    // A different reader cannot silently replace the recipient,
    // even if the total, timing, operator and configuration still match.
    sqlx::query("UPDATE telegram_registrations SET announcements=NOT announcements WHERE bot_id=$1 AND user_id IS NOT NULL")
        .bind(who.bot).execute(&mut *tx).await.unwrap();
    assert!(operations::confirm(&mut tx, actor, 3, id, 1).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM telegram_outbox WHERE broadcast_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE telegram_registrations SET announcements=NOT announcements WHERE bot_id=$1 AND user_id IS NOT NULL")
        .bind(who.bot).execute(&mut *tx).await.unwrap();
    assert!(operations::confirm(&mut tx, actor, 3, id, 1).await.is_ok());
    assert!(operations::confirm(&mut tx, actor, 3, id, 1).await.is_err());
    shows(
        ask!(who, commands::parse("退订通知", "example_bot").unwrap()),
        "未订阅",
    );
    let state: String =
        sqlx::query_scalar("SELECT state FROM telegram_outbox WHERE broadcast_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(state, "skipped");
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn new_reader_scope_and_group_grace_require_fresh_proof() {
    use community::{Check, Observation};
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let (who, user, _) = setup(&mut tx, &menu::Menu::default()).await;
    let policy = json!({"channel":null,"group":{"enabled":true,"chat_id":-1000000123i64,"title":"Test group","label":"加入","url":"https://t.me/TestGroup"},
        "notify":true,"prompt":"请加入","grace_hours":72,"delete_after_days":null});
    sqlx::query("UPDATE telegram_settings SET enabled=true,new_users_only=true,community=$1")
        .bind(policy)
        .execute(&mut *tx)
        .await
        .unwrap();
    let settings = Settings::read(&mut tx).await.unwrap();
    assert!(!pg::telegram::required(&mut tx, user).await.unwrap());
    let flow = bind(&mut tx, who, user).await;
    let missing = Check {
        missing: community::GROUP,
        ..Check::default()
    };
    let unknown = Check {
        unknown: community::GROUP,
        ..Check::default()
    };
    macro_rules! check {
        ($result:expr) => {
            community::apply(
                &mut tx,
                &settings,
                who.chat,
                Observation::Interaction($result),
            )
            .await
            .unwrap()
        };
    }
    macro_rules! allowed {
        () => {
            sqlx::query_scalar::<_, bool>("SELECT telegram_access_allowed($1)")
                .bind(user)
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        };
    }
    assert!(check!(missing).flow.is_none());
    assert!(allowed!());
    sqlx::query("INSERT INTO telegram_required_users(user_id) VALUES($1)")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(pg::telegram::required(&mut tx, user).await.unwrap());
    check!(Check::default());
    let departed = check!(missing);
    assert!(departed.suspended && departed.grace_until.is_some());
    assert!(allowed!());
    assert_eq!(check!(missing).grace_until, departed.grace_until);
    assert_eq!(check!(unknown).grace_until, departed.grace_until);
    assert!(check!(Check::default()).grace_until.is_none());
    assert!(allowed!());
    check!(missing);
    sqlx::query("UPDATE telegram_registrations SET community_grace_until=now()-interval '1 minute' WHERE flow_id=$1")
        .bind(flow).execute(&mut *tx).await.unwrap();
    check!(unknown);
    assert!(allowed!());
    assert!(check!(missing).suspended);
    assert!(!allowed!());
    sqlx::query("UPDATE users SET disabled_at=now() WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(check!(Check::default()).flow.is_none());
    assert!(!allowed!());
    sqlx::query("UPDATE users SET disabled_at=NULL WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(check!(Check::default()).restored);
    assert!(allowed!());
    sqlx::query("DELETE FROM telegram_registrations WHERE flow_id=$1")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(!allowed!());
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn reminders_default_to_single_and_deduplicate_each_selected_day() {
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let mut menu = menu::Menu::default();
    menu.services.reminder_days = vec![7, 3, 1, 0];
    menu.hour = 0;
    menu.end_hour = 24;
    let (who, user, _) = setup(&mut tx, &menu).await;
    let flow = bind(&mut tx, who, user).await;
    let lease = Uuid::new_v4();
    sqlx::query("UPDATE telegram_settings SET poller=$1,lease_until=now()+interval '2 minutes'")
        .bind(lease)
        .execute(&mut *tx)
        .await
        .unwrap();
    macro_rules! queue {
        () => {
            delivery::reminders::enqueue(&mut tx, who.bot, lease, 3, &menu)
                .await
                .unwrap()
        };
    }
    macro_rules! expiry{($hours:expr)=>{sqlx::query("UPDATE users SET membership_expires_at=now()+make_interval(hours=>$2) WHERE user_id=$1").bind(user).bind($hours).execute(&mut *tx).await.unwrap()}}
    expiry!(60);
    assert_eq!(queue!(), 1);
    assert_eq!(queue!(), 0);
    let lead: i32 = sqlx::query_scalar("SELECT reminder_day FROM telegram_outbox WHERE flow_id=$1")
        .bind(flow)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(lead, -1);
    expiry!(156);
    assert_eq!(queue!(), 0);
    pg::telegram::Preference::Expiry {
        enabled: true,
        series: true,
    }
    .apply(&mut tx, user, flow)
    .await
    .unwrap();
    assert_eq!(queue!(), 1);
    assert_eq!(queue!(), 0);
    expiry!(100);
    assert_eq!(queue!(), 0);
    expiry!(-1);
    assert_eq!(queue!(), 1);
    pg::telegram::Preference::Expiry {
        enabled: false,
        series: false,
    }
    .apply(&mut tx, user, flow)
    .await
    .unwrap();
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM telegram_outbox WHERE flow_id=$1 AND state='queued'",
    )
    .bind(flow)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(pending, 0);
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn login_checks_the_existing_account_before_looking_up_a_code() {
    use pg::telegram::check_login_binding;

    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let (who, user, _) = setup(&mut tx, &menu::Menu::default()).await;
    assert!(matches!(
        check_login_binding(&mut tx, who.bot, user, false).await,
        Err(pg::Error::TelegramRequired)
    ));
    check_login_binding(&mut tx, who.bot, user, true)
        .await
        .unwrap();
    let flow = bind(&mut tx, who, user).await;
    check_login_binding(&mut tx, who.bot, user, false)
        .await
        .unwrap();
    assert!(matches!(
        check_login_binding(&mut tx, who.bot, user, true).await,
        Err(pg::Error::TelegramBound)
    ));
    sqlx::query("UPDATE telegram_registrations SET community_missing=2,community_frozen_at=now() WHERE flow_id=$1")
        .bind(flow).execute(&mut *tx).await.unwrap();
    for supplied in [false, true] {
        assert!(matches!(
            check_login_binding(&mut tx, who.bot, user, supplied).await,
            Err(pg::Error::TelegramCommunity)
        ));
    }
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn binding_and_role_changes_retire_private_credentials() {
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[81; 32]).unwrap();
    let mut menu = menu::Menu::default();
    menu.services.password_reset = true;
    menu.services.ticket_admin = true;
    let (who, user, admin) = setup(&mut tx, &menu).await;
    macro_rules! ask {
        ($who:expr,$value:expr) => {
            input(&mut tx, &key, $who, &menu, $value).await
        };
    }
    let stale = format!("TG-{}", identity::token().unwrap());
    sqlx::query("INSERT INTO telegram_pair_codes(user_id,bot_id,token_hash) VALUES($1,$2,$3)")
        .bind(user)
        .bind(who.bot)
        .bind(identity::digest(&stale).as_slice())
        .execute(&mut *tx)
        .await
        .unwrap();
    let bind_code = ask!(who, Input::Bind);
    let link = &bind_code["reply_markup"]["inline_keyboard"][0][1];
    assert_eq!(link["url"], "https://reader.example.org/app/#tg-bind");
    assert_eq!(link["text"], "前往绑定页");
    assert!(bind_code["text"].as_str().unwrap().contains("无需退出"));
    let code = bind_code["reply_markup"]["inline_keyboard"][0][0]["copy_text"]["text"]
        .as_str()
        .unwrap();
    let proof = pg::telegram::Proof::Code(handoff::code_digest(code).unwrap());
    let draft = pg::telegram::find(&mut tx, who.bot, proof, true)
        .await
        .unwrap();
    assert!(
        pg::telegram::bind_login(&mut tx, Some(who.bot), user, Some(proof))
            .await
            .unwrap()
    );
    assert!(matches!(
        pg::telegram::bind_login(&mut tx, Some(who.bot), user, Some(proof)).await,
        Err(pg::Error::TelegramBound)
    ));
    assert!(matches!(
        pg::telegram::find(&mut tx, who.bot, proof, true).await,
        Err(pg::Error::TelegramExpired)
    ));
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM telegram_pair_codes WHERE user_id=$1)"
        )
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
    );
    let reset = ask!(who, Input::Command("reset", ""));
    let confirm = button(&reset, "生成一次性链接");
    shows(ask!(who, Input::Callback(confirm)), "限用一次");
    sqlx::query("UPDATE users SET is_operator=true WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM account_tokens WHERE telegram_flow=$1")
            .bind(draft.flow_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(count, 0);
    shows(ask!(who, Input::Command("admin", "")), "请先绑定");
    sqlx::query("UPDATE users SET is_operator=false WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap();
    shows(ask!(who, Input::Pair(&stale)), "绑定码无效");
    bind(&mut tx, who, user).await;
    shows(ask!(who, Input::Callback(confirm)), "失效");
    let support = Binding {
        chat: who.chat + 1,
        ..who
    };
    let grant = bind(&mut tx, support, admin).await;
    sqlx::query("INSERT INTO telegram_operators(flow_id) VALUES($1)")
        .bind(grant)
        .execute(&mut *tx)
        .await
        .unwrap();
    let card = ask!(support, Input::Command("admin", ""));
    let queue = button(&card, "查看工单");
    sqlx::query("UPDATE users SET is_operator=false WHERE user_id=$1")
        .bind(admin)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM telegram_operators WHERE flow_id=$1)"
        )
        .bind(grant)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
    );
    shows(ask!(support, Input::Callback(queue)), "失效");
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn notification_defaults_and_independent_withdrawal_survive_rebinding() {
    use pg::telegram::Preference;
    let mut conn = database().await;
    let mut tx = conn.begin().await.unwrap();
    let key = Key::new(&[91; 32]).unwrap();
    let menu = menu::Menu::default();
    assert!(menu.services.announcements);
    let (who, user, admin) = setup(&mut tx, &menu).await;
    let operator = Binding {
        chat: who.chat + 1,
        ..who
    };
    let operator_flow = bind(&mut tx, operator, admin).await;
    let mut flow = bind(&mut tx, who, user).await;
    macro_rules! prefs {
        ($id:expr) => {
            sqlx::query_as::<_, (bool, bool, bool, bool, bool)>(
                "SELECT expiry_opt_in,announcements,expiry_series,leaderboard,auto_renew_limit IS NOT NULL
                 FROM telegram_registrations WHERE flow_id=$1"
            ).bind($id).fetch_one(&mut *tx).await.unwrap()
        };
    }
    assert_eq!(prefs!(operator_flow), (false, false, false, false, false));
    assert_eq!(prefs!(flow), (true, true, false, false, false));
    let off = commands::parse("退订通知", "example_bot").unwrap();
    shows(input(&mut tx, &key, who, &menu, off).await, "未订阅");
    assert_eq!(prefs!(flow), (true, false, false, false, false));
    sqlx::query("DELETE FROM telegram_registrations WHERE flow_id=$1")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    let code = input(&mut tx, &key, who, &menu, Input::Bind).await;
    let raw = code["reply_markup"]["inline_keyboard"][0][0]["copy_text"]["text"]
        .as_str()
        .unwrap();
    let proof = pg::telegram::Proof::Code(handoff::code_digest(raw).unwrap());
    let draft = pg::telegram::find(&mut tx, who.bot, proof, true)
        .await
        .unwrap();
    assert_eq!(prefs!(draft.flow_id), (false, false, false, false, false));
    pg::telegram::finish(&mut tx, &draft, user, false)
        .await
        .unwrap();
    flow = draft.flow_id;
    assert_eq!(prefs!(flow), (true, false, false, false, false));
    Preference::Announcements(true)
        .apply(&mut tx, user, flow)
        .await
        .unwrap();
    shows(
        input(&mut tx, &key, who, &menu, Input::Command("unsubscribe", "")).await,
        "退订",
    );
    assert_eq!(prefs!(flow), (false, true, false, false, false));
    sqlx::query("DELETE FROM telegram_registrations WHERE flow_id=$1")
        .bind(flow)
        .execute(&mut *tx)
        .await
        .unwrap();
    flow = bind(&mut tx, who, user).await;
    assert_eq!(prefs!(flow), (false, true, false, false, false));
    Preference::Expiry {
        enabled: true,
        series: false,
    }
    .apply(&mut tx, user, flow)
    .await
    .unwrap();
    assert_eq!(prefs!(flow), (true, true, false, false, false));
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM telegram_notification_opt_outs WHERE user_id=$1)"
        )
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
    );
    tx.rollback().await.unwrap();
}
