use super::*;
use crate::http::listening::batches;
use sqlx::Connection;

#[test]
fn ticket_is_stable_only_for_that_login_and_target() {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[1; 32]);
    let family = Uuid::new_v4();
    let target = Uuid::new_v4();
    let token = ticket(&key, family, target);
    assert_eq!(token, ticket(&key, family, target));
    assert_ne!(token, ticket(&key, Uuid::new_v4(), target));
    assert_ne!(token, ticket(&key, family, Uuid::new_v4()));
    assert_ne!(session_key(token), token);
    assert_ne!(target, token);
}

async fn shared_logins(conn: &mut PgConnection) -> (Principal, Principal, Start) {
    sqlx::raw_sql(
        "UPDATE site_rules SET maintenance=false;
         UPDATE access_group_limits SET playback_limit=2
           WHERE group_id=(SELECT group_id FROM access_groups WHERE is_default);",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let (user, device, family, item, version, track): (Uuid, Uuid, Uuid, Uuid, Uuid, Uuid) =
        sqlx::query_as(
            "WITH reader AS (
                INSERT INTO users(username,password_hash) VALUES(gen_random_uuid()::text,'$argon2id$test') RETURNING user_id
             ), device AS (
                INSERT INTO devices(user_id,name,plugin_id)
                SELECT user_id,'ABS','audiobookshelf' FROM reader RETURNING device_id
             ), login AS (
                INSERT INTO credential_families(device_id,transport,expires_at)
                SELECT device_id,'bearer',now()+interval '1 day' FROM device RETURNING family_id
             ), library AS (
                INSERT INTO libraries(name) VALUES(gen_random_uuid()::text) RETURNING library_id
             ), rights AS (
                INSERT INTO library_grants(user_id,library_id,can_read,can_play)
                SELECT user_id,library_id,true,true FROM reader,library
             ), book AS (
                INSERT INTO catalog_items(library_id,title,title_key,search_fields,metadata,availability)
                SELECT library_id,'book','book','{}','{}','available' FROM library RETURNING item_id
             ), edition AS (
                INSERT INTO media_versions(item_id,signature,duration_ms)
                SELECT item_id,sha256(uuid_send(gen_random_uuid())),60000 FROM book RETURNING version_id
             ), audio AS (
                INSERT INTO media_contents(sha256,size_bytes)
                VALUES(sha256(uuid_send(gen_random_uuid())),100) RETURNING sha256,size_bytes
             ), track AS (
                INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,stream_index,sha256,size_bytes)
                SELECT version_id,1,0,60000,0,sha256,size_bytes FROM edition,audio RETURNING track_id
             )
             SELECT user_id,device_id,family_id,item_id,version_id,track_id FROM reader,device,login,book,edition,track",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_items SET version_id=$2 WHERE item_id=$1")
        .bind(item)
        .bind(version)
        .execute(&mut *conn)
        .await
        .unwrap();
    let login = |family_id| Principal {
        user_id: user,
        device_id: device,
        family_id,
        is_operator: false,
        membership_expires_at: None,
    };
    let p = login(family);
    let other = login(
        sqlx::query_scalar(
            "INSERT INTO credential_families(device_id,transport,expires_at)
             VALUES($1,'bearer',now()+interval '1 day') RETURNING family_id",
        )
        .bind(device)
        .fetch_one(&mut *conn)
        .await
        .unwrap(),
    );
    let start = Start {
        item,
        revision: 0,
        position: store::Position {
            media_version_id: version,
            track_id: track,
            track_ms: 0,
            book_ms: 0,
        },
        direct: true,
    };
    (p, other, start)
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn resume_after_sync_replaces_only_the_current_login_at_quota() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut db = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let (p, other, mut start) = shared_logins(&mut tx).await;
    let item = start.item;
    let position = |ms| store::Position {
        track_ms: ms,
        book_ms: ms,
        ..start.position
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[2; 32]);
    let options = |owner| {
        let target = Uuid::new_v4();
        store::SessionOptions {
            session_id: session_key(ticket(&key, owner, target)),
            channel: Channel::Audiobookshelf.name(),
            target,
            mode: "direct",
            hls: false,
            mp4: false,
            formats: None,
        }
    };
    let first = store::create_session(&mut tx, &p, item, 0, position(0), options(p.family_id))
        .await
        .unwrap();
    let second = store::create_session(
        &mut tx,
        &other,
        item,
        0,
        position(0),
        options(other.family_id),
    )
    .await
    .unwrap();
    assert!(matches!(
        pg::accounts::playback_admission(&mut tx, p.user_id).await,
        Err(pg::Error::Quota("active_playback", 2, _))
    ));

    // The player sent /me/progress before its first /sync.
    store::set_progress(&mut tx, p.user_id, item, 1, Some(position(5000)))
        .await
        .unwrap();
    let cursor = store::lock_branch_progress(&mut tx, first.session_id)
        .await
        .unwrap();
    let receipt = batches::record_report(&mut tx, &p, &first, &cursor, position(5000), Some(5000))
        .await
        .unwrap();
    assert_eq!(receipt["outcome"], "applied");
    assert_eq!(receipt["next_base_revision"], 1);
    let cursor = store::lock_branch_progress(&mut tx, first.session_id)
        .await
        .unwrap();
    assert_eq!((cursor.base_revision, cursor.next_sequence), (1, 2));
    assert!(cursor.conflict_id.is_none());
    let cursor = store::lock_branch_progress(&mut tx, second.session_id)
        .await
        .unwrap();
    let divergent = batches::record_report(
        &mut tx,
        &other,
        &second,
        &cursor,
        position(6000),
        Some(5000),
    )
    .await
    .unwrap();
    assert_eq!(divergent["outcome"], "conflict_pending");

    start.revision = 1;
    start.position = position(5000);
    // A migrated play can have more than one owner. Even at the limit
    // one login must not retire a ticket that another login still owns.
    let mut legacy = tx.begin().await.unwrap();
    sqlx::query("INSERT INTO abs_playback_logins(session_id,family_id) VALUES($1,$2)")
        .bind(first.session_id)
        .bind(other.family_id)
        .execute(&mut *legacy)
        .await
        .unwrap();
    assert!(matches!(
        start.admit(&mut legacy, &p, &key).await,
        Err(pg::Error::Quota("active_playback", 2, _))
    ));
    legacy.rollback().await.unwrap();

    assert!(start.admit(&mut tx, &p, &key).await.unwrap().is_none());
    let old = playback::load(&mut tx, &p, first.session_id, false)
        .await
        .unwrap();
    assert_eq!(old.state, "closed");
    assert!(old.target_id.is_none() && old.target_position.is_none());
    let unchanged = playback::load(&mut tx, &other, second.session_id, false)
        .await
        .unwrap();
    assert_eq!(unchanged.state, "active");
    let next = store::create_session(&mut tx, &p, item, 1, start.position, options(p.family_id))
        .await
        .unwrap();
    assert_eq!(
        start.admit(&mut tx, &p, &key).await.unwrap().unwrap().1,
        next.session_id
    );
    let third = Principal {
        family_id: Uuid::new_v4(),
        ..p
    };
    assert!(matches!(
        start.admit(&mut tx, &third, &key).await,
        Err(pg::Error::Quota("active_playback", 2, _))
    ));
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable PostgreSQL database"]
async fn retries_only_match_the_unchanged_pending_start_of_the_same_login() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut db = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    sqlx::raw_sql(
        "CREATE TEMP TABLE site_rules(maintenance boolean);
         INSERT INTO site_rules VALUES(false);
         CREATE TEMP TABLE playback_sessions(
             session_id uuid, user_id uuid, device_id uuid, item_id uuid, version_id uuid,
             target_id uuid, initial_base_revision bigint, start_position jsonb,
             playback_mode text, media_channel text, closed boolean,
             active_until timestamptz, sync_deadline_at timestamptz);
         CREATE TEMP TABLE abs_playback_logins(session_id uuid, family_id uuid);
         CREATE TEMP TABLE playback_branch_progress(
             session_id uuid, next_sequence bigint, conflict_id uuid, branch_mode text);",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let p = Principal {
        user_id: Uuid::new_v4(),
        device_id: Uuid::new_v4(),
        family_id: Uuid::new_v4(),
        is_operator: false,
        membership_expires_at: None,
    };
    let start = Start {
        item: Uuid::new_v4(),
        revision: 2,
        position: store::Position {
            media_version_id: Uuid::new_v4(),
            track_id: Uuid::new_v4(),
            track_ms: 7000,
            book_ms: 7000,
        },
        direct: true,
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[2; 32]);
    let target = Uuid::new_v4();
    let token = ticket(&key, p.family_id, target);
    let id = session_key(token);
    sqlx::query(
        "INSERT INTO playback_sessions VALUES
         ($1,$2,$3,$4,$5,$6,$7,$8,'direct','audiobookshelf',false,
         now()+interval '2 hours',now()+interval '30 days')",
    )
    .bind(id)
    .bind(p.user_id)
    .bind(p.device_id)
    .bind(start.item)
    .bind(start.position.media_version_id)
    .bind(target)
    .bind(start.revision)
    .bind(Json(start.position))
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO abs_playback_logins VALUES($1,$2)")
        .bind(id)
        .bind(p.family_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO playback_branch_progress VALUES($1,1,NULL,'progress')")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        start.pending(&mut tx, &p, &key).await.unwrap(),
        Some((token, id))
    );
    for change in [
        "UPDATE abs_playback_logins SET family_id=gen_random_uuid()",
        "UPDATE playback_sessions SET user_id=gen_random_uuid()",
        "UPDATE playback_sessions SET device_id=gen_random_uuid()",
        "UPDATE playback_sessions SET item_id=gen_random_uuid()",
        "UPDATE playback_sessions SET version_id=gen_random_uuid()",
        "UPDATE playback_sessions SET media_channel='web'",
        "UPDATE playback_sessions SET playback_mode='transcode'",
        "UPDATE playback_sessions SET target_id=gen_random_uuid()",
        "UPDATE playback_sessions SET initial_base_revision=3",
        "UPDATE playback_sessions SET start_position='{}'",
        "UPDATE playback_sessions SET closed=true",
        "UPDATE playback_sessions SET active_until=now()",
        "UPDATE playback_sessions SET sync_deadline_at=now()",
        "UPDATE playback_branch_progress SET next_sequence=2",
        "UPDATE playback_branch_progress SET conflict_id=gen_random_uuid()",
        "UPDATE playback_branch_progress SET branch_mode='history_only'",
        "UPDATE site_rules SET maintenance=true",
    ] {
        let mut sub = tx.begin().await.unwrap();
        sqlx::query(change).execute(&mut *sub).await.unwrap();
        assert!(
            start.pending(&mut sub, &p, &key).await.unwrap().is_none(),
            "{change}"
        );
        sub.rollback().await.unwrap();
    }
    tx.rollback().await.unwrap();
}
