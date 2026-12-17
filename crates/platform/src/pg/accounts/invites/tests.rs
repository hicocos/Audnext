use super::*;

#[test]
fn large_batches_allow_only_role_grants_and_service_days() {
    let mut input = json!({"quantity": 100_000});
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
