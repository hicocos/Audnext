use super::*;

#[test]
fn large_batches_allow_only_role_grants_and_service_days() {
    assert!(serde_json::from_value::<Issue>(json!({"quantity": 1})).is_err());
    let mut input = json!({"kind":"invite","quantity": 100_000});
    let valid = |v: &serde_json::Value| {
        serde_json::from_value::<Issue>(v.clone()).is_ok_and(|value| value.valid())
    };
    assert!(valid(&input));
    input["group_id"] = json!(Uuid::new_v4());
    assert!(!valid(&input));
    input["group_revision"] = json!(1);
    input["membership_days"] = json!(1);
    assert!(valid(&input));
    for key in ["hours", "expires_at", "library_id", "can_download", "uses"] {
        let mut legacy = input.clone();
        legacy[key] = json!(null);
        assert!(!valid(&legacy), "{key}");
    }
    input["membership_days"] = json!(0);
    assert!(!valid(&input));
    input["membership_days"] = json!(null);
    assert!(valid(&input));
    input["quantity"] = json!(0);
    assert!(!valid(&input));
}

// Run inside an outer transaction. The real join and email operations use
// savepoints, so even the successful registration leaves no account or mail.
#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn invited_email_signup_can_retry_after_a_case_insensitive_name_collision() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut conn = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    sqlx::raw_sql(
        "UPDATE site_rules SET registration='invite',maintenance=false;
         UPDATE smtp_settings SET enabled=true,auth=false,host='mail.example.invalid',
             from_address='sender@example.invalid',registration_email_required=true;
         INSERT INTO mail_templates(kind,subject,body) VALUES('signup','Test','{{code}}')
             ON CONFLICT(kind) DO UPDATE SET body=excluded.body;
         UPDATE access_group_limits SET playback_limit=3
             WHERE group_id=(SELECT group_id FROM access_groups WHERE is_default);",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let id = Uuid::new_v4();
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[0x42; 32]);
    let hash = "$argon2id$test";
    let name = format!("Reader-{id}");
    let actor = identity::create_user(&mut tx, &name, hash, true)
        .await
        .unwrap();
    let input = || Issue {
        quantity: PAGE + 1,
        note: String::new(),
        group_id: None,
        group_revision: None,
        membership_days: Some(30),
        kind: "invite".into(),
        max_uses: 1,
        per_user_limit: 1,
        designated_username: None,
        target_user_id: None,
        redeem_until: None,
    };
    for _ in 0..2 {
        let start = issue(&mut tx, actor, id, input(), &key).await.unwrap();
        assert_eq!(start.generated, PAGE);
        assert_eq!(start.quantity, PAGE + 1);
    }
    for _ in 0..2 {
        let next = resume(&mut tx, actor, id, PAGE, &key).await.unwrap();
        assert_eq!(next.generated, PAGE + 1);
    }
    let invite_id: Uuid = sqlx::query_scalar(
        "SELECT invite_id FROM invitations WHERE batch_id=$1 AND position=$2
         AND legacy_until IS NULL AND library_id IS NULL AND max_uses=1",
    )
    .bind(id)
    .bind(PAGE + 1)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let digest = identity::digest(&identity::invitation_code(&key, invite_id));
    let address = format!("{id}@example.invalid");
    let (_, mail) = verification::prepare(&mut tx, &address, Some(&digest), &key)
        .await
        .unwrap();
    let email = || verification::Email {
        address: Some(&address),
        code: Some(&mail.plain),
        key: &key,
    };
    let available = format!("Other-{id}");
    // An administrator can narrow the filter between issuing and redeeming
    // a valid code. Neither the invitation nor the code should be consumed.
    sqlx::query(
        r#"UPDATE smtp_settings SET email_filter='{"enabled":true,"mode":"blocklist","keywords":"@example.invalid"}'"#,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(matches!(
        verification::prepare(&mut tx, &address, Some(&digest), &key).await,
        Err(JoinError::Store(Error::EmailRestricted))
    ));
    assert!(matches!(
        join(&mut tx, &available, hash, Some(&digest), email(), None).await,
        Err(JoinError::Store(Error::EmailRestricted))
    ));
    sqlx::query(
        r#"UPDATE smtp_settings SET email_filter=jsonb_set(email_filter,'{mode}','"allowlist"')"#,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(matches!(
        join(&mut tx, &available, hash, None, email(), None).await,
        Err(JoinError::Required)
    ));
    assert!(matches!(
        join(
            &mut tx,
            &name.to_lowercase(),
            hash,
            Some(&digest),
            email(),
            None
        )
        .await,
        Err(JoinError::NameTaken)
    ));
    validate(&mut tx, &digest).await.unwrap();
    let reader = join(&mut tx, &available, hash, Some(&digest), email(), None)
        .await
        .unwrap();
    assert!(matches!(
        validate(&mut tx, &digest).await,
        Err(JoinError::Used)
    ));
    assert!(matches!(
        verification::verify(&mut tx, &email()).await,
        Err(JoinError::EmailInvalid)
    ));
    let bound: (String, i32, bool) = sqlx::query_as(
        "SELECT e.email, l.playback_limit,
                u.membership_expires_at BETWEEN transaction_timestamp() + interval '30 days'
                                            AND clock_timestamp() + interval '30 days'
           FROM users u JOIN reader_email e USING(user_id)
           JOIN access_group_members m USING(user_id) JOIN access_groups g USING(group_id)
           CROSS JOIN LATERAL account_limits(u.user_id) l
          WHERE u.user_id=$1 AND g.is_default AND e.binding_id IS NOT NULL",
    )
    .bind(reader)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(bound, (address, 3, true));
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn explicit_invites_allow_limits_and_downloads_but_not_library_administration() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut conn = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    sqlx::raw_sql(
        "UPDATE site_rules SET registration='invite',maintenance=false;
         UPDATE telegram_settings SET enabled=false,running=false;
         UPDATE smtp_settings SET registration_email_required=false;",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let id = Uuid::new_v4();
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[0x63; 32]);
    let hash = "$argon2id$test";
    let actor = identity::create_user(&mut tx, &format!("Operator-{id}"), hash, true)
        .await
        .unwrap();
    let name = format!("VIP-{id}");
    let (group, revision): (Uuid, i64) =
        sqlx::query_as("INSERT INTO access_groups(name) VALUES($1) RETURNING group_id,revision")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    sqlx::query("UPDATE access_group_limits SET device_limit=6 WHERE group_id=$1")
        .bind(group)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(matches!(
        groups::require_reader_group(&mut tx, group, Enrollment::RegistrationDefault).await,
        Err(Error::Forbidden)
    ));
    let input: Issue = serde_json::from_value(json!({
        "kind":"invite","quantity":PAGE+1,"group_id":group,"group_revision":revision
    }))
    .unwrap();
    issue(&mut tx, actor, id, input, &key).await.unwrap();
    let next = resume(&mut tx, actor, id, PAGE, &key).await.unwrap();
    assert_eq!(next.generated, PAGE + 1);
    let code: Uuid =
        sqlx::query_scalar("SELECT invite_id FROM invitations WHERE batch_id=$1 AND position=$2")
            .bind(id)
            .bind(PAGE + 1)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let digest = identity::digest(&identity::invitation_code(&key, code));
    let email = verification::Email {
        address: None,
        code: None,
        key: &key,
    };
    let user = join(
        &mut tx,
        &format!("Reader-{id}"),
        hash,
        Some(&digest),
        email,
        None,
    )
    .await
    .unwrap();
    let assigned: (Vec<Uuid>, i32, bool) = sqlx::query_as(
        "SELECT ARRAY(SELECT group_id FROM access_group_members WHERE user_id=$1),device_limit,
                EXISTS(SELECT FROM library_grants WHERE user_id=$1) FROM account_limits($1)",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(assigned, (vec![group], 6, false));

    let library = sqlx::query_scalar("INSERT INTO libraries(name) VALUES($1) RETURNING library_id")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let latest = groups::group(&mut tx, group).await.unwrap()["revision"]
        .as_i64()
        .unwrap();
    groups::save(
        &mut tx,
        actor,
        Some((group, latest)),
        &name,
        "",
        &[groups::Rights {
            library_id: library,
            read: true,
            play: true,
            download: true,
            edit: false,
            manage: false,
            publish: false,
        }],
        None,
    )
    .await
    .unwrap();
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM invite_state WHERE batch_id=$1 AND status='active'",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
    groups::require_reader_group(&mut tx, group, Enrollment::Invitation { revision: None })
        .await
        .unwrap();
    assert!(matches!(
        groups::require_reader_group(&mut tx, group, Enrollment::RegistrationDefault).await,
        Err(Error::Forbidden)
    ));
    let current = groups::group(&mut tx, group).await.unwrap()["revision"]
        .as_i64()
        .unwrap();
    let batch = Uuid::new_v4();
    let input = serde_json::from_value(json!({
        "kind":"invite","quantity":1,"group_id":group,"group_revision":current
    }))
    .unwrap();
    issue(&mut tx, actor, batch, input, &key).await.unwrap();
    let new_id: Uuid = sqlx::query_scalar("SELECT invite_id FROM invitations WHERE batch_id=$1")
        .bind(batch)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let code = identity::digest(&identity::invitation_code(&key, new_id));
    let invited = join(
        &mut tx,
        &format!("Vip-{batch}"),
        hash,
        Some(&code),
        verification::Email {
            address: None,
            code: None,
            key: &key,
        },
        None,
    )
    .await
    .unwrap();
    let can_download: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM library_downloaders WHERE library_id=$1 AND user_id=$2)",
    )
    .bind(library)
    .bind(invited)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(can_download);
    sqlx::query("UPDATE access_group_rights SET can_edit=true WHERE group_id=$1")
        .bind(group)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(matches!(
        groups::require_reader_group(&mut tx, group, Enrollment::Invitation { revision: None })
            .await,
        Err(Error::Forbidden)
    ));
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable migrated PostgreSQL database"]
async fn group_editor_saves_atomically_and_default_grants_include_listening() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut conn = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let name = Uuid::new_v4().to_string();
    let actor = identity::create_user(&mut tx, &name, "$argon2id$test", true)
        .await
        .unwrap();
    let default = groups::default_group(&mut tx).await.unwrap();
    let before = groups::group(&mut tx, default).await.unwrap();
    let original = before["revision"].as_i64().unwrap();
    let library = sqlx::query_scalar("INSERT INTO libraries(name) VALUES($1) RETURNING library_id")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let mut assigned = groups::Rights {
        library_id: library,
        read: true,
        play: false,
        download: false,
        edit: false,
        manage: false,
        publish: false,
    };
    assert!(matches!(
        groups::save(
            &mut tx,
            actor,
            Some((default, original)),
            &name,
            "",
            std::slice::from_ref(&assigned),
            None
        )
        .await,
        Err(Error::Forbidden)
    ));
    assigned.play = true;
    let mut limits: groups::Limits = serde_json::from_value(before["limits"].clone()).unwrap();
    limits.device_limit = 11;
    let updated = groups::save(
        &mut tx,
        actor,
        Some((default, original)),
        &name,
        "",
        std::slice::from_ref(&assigned),
        Some(limits),
    )
    .await
    .unwrap();
    assert_eq!(updated["limits"]["device_limit"], 11);
    assert_eq!(updated["grants"][0]["play"], true);
    let revision = updated["revision"].as_i64().unwrap();
    let stale = serde_json::from_value(before["limits"].clone()).unwrap();
    let mut pending = tx.begin().await.unwrap();
    assert!(matches!(
        groups::save(
            &mut pending,
            actor,
            Some((default, revision)),
            &name,
            "stale",
            &[],
            Some(stale)
        )
        .await,
        Err(Error::Revision(_))
    ));
    pending.rollback().await.unwrap();
    assert_eq!(groups::group(&mut tx, default).await.unwrap(), updated);
    tx.rollback().await.unwrap();
}
