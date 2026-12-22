//! Exercise the same quota and validity checks used by the browser and
//! Telegram. All fixtures, including successful redemptions, are rolled back.
use super::super::invites::{self, Issue, JoinError};
use super::*;
use ring::hmac;
use sqlx::Connection;

fn settings(value: serde_json::Value) -> Issue {
    serde_json::from_value(value).unwrap()
}

#[test]
fn operation_purpose_and_limits_are_checked_before_issuing() {
    let valid = |input| settings(input).valid();
    assert!(valid(
        json!({"kind":"renewal","quantity":3,"membership_days":null,"max_uses":10,"per_user_limit":3})
    ));
    for input in [
        json!({"quantity":1,"kind":"other"}),
        json!({"quantity":1,"kind":"renewal","max_uses":10001}),
        json!({"quantity":1,"kind":"renewal","max_uses":1,"per_user_limit":2}),
        json!({"quantity":1,"kind":"renewal","per_user_limit":0}),
        json!({"quantity":1,"kind":"renewal","group_id":Uuid::new_v4(),"group_revision":1}),
        json!({"quantity":1,"kind":"invite","max_uses":3,"designated_username":"reader"}),
        json!({"quantity":2,"kind":"invite","designated_username":"reader"}),
        json!({"quantity":1,"kind":"invite","max_uses":2,"per_user_limit":2}),
    ] {
        assert!(!valid(input))
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[8; 32]);
    let id = Uuid::new_v4();
    let code = identity::renewal_code(&key, id);
    let other = identity::invitation_code(&key, id);
    assert_ne!(code[2..], other);
    assert!(identity::short_invitation_digest(&code).is_none());
    assert!(identity::renewal_digest(&other).is_none());
    assert_ne!(
        identity::renewal_digest(&code),
        identity::short_invitation_digest(&code[2..])
    );
    assert_eq!(
        identity::renewal_digest("R-2345ABCDEFGH"),
        identity::renewal_digest(" r-2345-ABCD-Efgh ")
    );
    assert!(identity::renewal_digest("R-0000-1234-EFGH").is_none());
}

async fn fixture(conn: &mut PgConnection) -> (Uuid, Uuid, Uuid) {
    sqlx::raw_sql(
        "UPDATE telegram_settings SET enabled=false,running=false;
       UPDATE site_rules SET maintenance=false,points_enabled=false,registration='invite'",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let mut ids = vec![];
    for role in [true, false, false] {
        let name = format!("Code-{}", Uuid::new_v4());
        ids.push(
            identity::create_user(conn, &name, "$argon2id$test", role)
                .await
                .unwrap(),
        );
    }
    sqlx::query("UPDATE users SET membership_expires_at=clock_timestamp()+interval '1 day' WHERE user_id=ANY($1)")
      .bind(&ids[1..]).execute(conn).await.unwrap();
    (ids[0], ids[1], ids[2])
}
async fn issue(conn: &mut PgConnection, admin: Uuid, terms: serde_json::Value) -> (Uuid, String) {
    let batch = Uuid::new_v4();
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[92; 32]);
    for _ in 0..2 {
        invites::issue(conn, admin, batch, settings(terms.clone()), &key)
            .await
            .unwrap();
    }
    let id = sqlx::query_scalar("SELECT voucher_id FROM renewal_codes WHERE batch_id=$1")
        .bind(batch)
        .fetch_one(conn)
        .await
        .unwrap();
    (id, identity::renewal_code(&key, id))
}
async fn connect() -> PgConnection {
    let url =
        std::fs::read_to_string(std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap()).unwrap();
    PgConnection::connect(url.trim()).await.unwrap()
}
#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn quota_is_shared_across_channels_and_receipts_are_idempotent() {
    let mut conn = connect().await;
    let mut tx = conn.begin().await.unwrap();
    let (actor, reader, second) = fixture(&mut tx).await;
    let (id, code) = issue(
        &mut tx,
        actor,
        json!({"kind":"renewal","quantity":1,"max_uses":3,"per_user_limit":2,"membership_days":30}),
    )
    .await;
    let flow: Uuid = sqlx::query_scalar(
        "INSERT INTO telegram_registrations(bot_id,chat_id,stage,user_id,registered_at,expires_at)
        VALUES(223344,887766,'complete',$1,now(),now()) RETURNING flow_id",
    )
    .bind(reader)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let web = Channel::Website;
    let chat = Channel::Telegram(flow);
    let first = preview(&mut tx, reader, None, web, &code).await.unwrap();
    let other_channel = preview(&mut tx, reader, None, chat, &code).await.unwrap();
    assert!(matches!(
        confirm(&mut tx, second, None, web, first.preview_id, None).await,
        Err(Failure::Stale)
    ));
    let receipt = confirm(&mut tx, reader, None, web, first.preview_id, None)
        .await
        .unwrap();
    assert_eq!(
        receipt.membership_expires_at,
        Some(first.previous_expiry + Duration::days(30))
    );
    let replay = confirm(&mut tx, reader, None, web, first.preview_id, None)
        .await
        .unwrap();
    assert_eq!(receipt.redeemed_at, replay.redeemed_at);
    assert!(matches!(
        confirm(&mut tx, reader, None, chat, other_channel.preview_id, None).await,
        Err(Failure::Stale)
    ));
    let second_quote = preview(&mut tx, reader, None, chat, &code).await.unwrap();
    confirm(&mut tx, reader, None, chat, second_quote.preview_id, None)
        .await
        .unwrap();
    assert!(matches!(
        preview(&mut tx, reader, None, web, &code).await,
        Err(Failure::Limit)
    ));
    let q = preview(&mut tx, second, None, web, &code).await.unwrap();
    confirm(&mut tx, second, None, web, q.preview_id, None)
        .await
        .unwrap();
    let count:(i32,String,i64)=sqlx::query_as("SELECT uses,status,(SELECT count(*) FROM renewal_redemptions WHERE voucher_id=$1) FROM membership_codes WHERE code_id=$1")
       .bind(id).fetch_one(&mut *tx).await.unwrap();
    assert_eq!(count, (3, "used".into(), 3));
    let events: (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE action='renewal_code_redeemed' AND subject=actor),
                count(*) FILTER (WHERE action='membership_extended_by_administrator')
         FROM account_events WHERE subject=ANY($1)",
    )
    .bind([reader, second])
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(events, (3, 0));
    assert!(matches!(
        preview(&mut tx, second, None, web, &code).await,
        Err(Failure::Unavailable)
    ));
    assert!(matches!(
        invites::validate(&mut tx, &identity::renewal_digest(&code).unwrap()).await,
        Err(JoinError::Invalid)
    ));
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn stale_expired_and_wrong_reader_attempts_do_not_spend_a_code() {
    let mut conn = connect().await;
    let mut tx = conn.begin().await.unwrap();
    let (actor, reader, second) = fixture(&mut tx).await;
    let name: String = sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
        .bind(reader)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let (id, code) = issue(
        &mut tx,
        actor,
        json!({"kind":"renewal","quantity":1,"designated_username":name,"membership_days":null}),
    )
    .await;
    let web = Channel::Website;
    assert!(matches!(
        preview(&mut tx, second, None, web, &code).await,
        Err(Failure::Unavailable)
    ));
    assert!(matches!(
        preview(&mut tx, reader, Some("incorrect"), web, &code).await,
        Err(Failure::Store(Error::Credentials))
    ));
    let first = preview(&mut tx, reader, None, web, &code).await.unwrap();
    let current = preview(&mut tx, reader, None, web, &code).await.unwrap();
    assert!(matches!(
        confirm(&mut tx, reader, None, web, first.preview_id, None).await,
        Err(Failure::Stale)
    ));
    sqlx::query("UPDATE renewal_previews SET valid_until=clock_timestamp() WHERE user_id=$1")
        .bind(reader)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(matches!(
        confirm(&mut tx, reader, None, web, current.preview_id, None).await,
        Err(Failure::Stale)
    ));
    let q = preview(&mut tx, reader, None, web, &code).await.unwrap();
    sqlx::query("UPDATE renewal_codes SET revision=revision+2 WHERE voucher_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(matches!(
        confirm(&mut tx, reader, None, web, q.preview_id, None).await,
        Err(Failure::Stale)
    ));
    sqlx::query(
        "UPDATE users SET membership_expires_at=now()-interval '169 hours' WHERE user_id=$1",
    )
    .bind(reader)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(matches!(
        preview(&mut tx, reader, None, web, &code).await,
        Err(Failure::Store(Error::Credentials))
    ));
    sqlx::query("UPDATE users SET membership_expires_at=now()-interval '1 hour' WHERE user_id=$1")
        .bind(reader)
        .execute(&mut *tx)
        .await
        .unwrap();
    let q = preview(&mut tx, reader, None, web, &code).await.unwrap();
    assert!(q.days.is_none() && q.membership_expires_at.is_none());
    for _ in 0..2 {
        assert!(
            confirm(&mut tx, reader, None, web, q.preview_id, None)
                .await
                .unwrap()
                .membership_expires_at
                .is_none()
        );
    }
    assert!(matches!(
        preview(&mut tx, reader, None, web, &code).await,
        Err(Failure::Permanent)
    ));
    tx.rollback().await.unwrap();
}
