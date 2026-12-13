//! Exercise the real aggregate with a fixed clock, isolated from account data.
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

async fn report(db: &mut PgConnection, personal: bool, days: i32, tz: &str) -> Option<Value> {
    let sql = include_str!("../queries/overview_listening.sql").replace(
        "statement_timestamp()",
        "timestamptz '2026-03-08 16:00:00+00'",
    );
    let query = |known: bool| {
        sqlx::query_scalar::<_, Value>(&sql)
            .bind(1_i32)
            .bind(tz)
            .bind(days)
            .bind(personal)
            .bind(known)
    };
    let result = query(false).fetch_optional(&mut *db).await.unwrap();
    if result.is_some() {
        assert_eq!(query(true).fetch_optional(db).await.unwrap(), result);
    }
    result
}

#[tokio::test]
#[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable PostgreSQL database"]
async fn listening_respects_visibility_local_time_and_distinct_counts() {
    let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
    let url = std::fs::read_to_string(path).unwrap();
    let mut db = PgConnection::connect(url.trim()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    // Noon in New York on the first day of daylight saving. The previous
    // comparison therefore ends at 17:00 UTC, rather than 16:00 UTC.
    sqlx::raw_sql(
        "SET LOCAL TIME ZONE 'UTC';
         CREATE TEMP TABLE catalog_items(item_id int, library_id int, title text, hidden bool);
         CREATE TEMP TABLE library_grants(library_id int, user_id int, can_read bool, can_manage bool);
         CREATE TEMP TABLE playback_events(user_id int, item_id int, committed_at timestamptz, listened_ms int, entry jsonb);
         INSERT INTO catalog_items VALUES (1,1,'公开',false), (2,1,'隐藏',true), (3,2,'只读',false), (4,3,'其他书库',false);
         INSERT INTO library_grants VALUES(1,1,true,true), (2,1,true,false), (3,2,true,true);
         INSERT INTO playback_events VALUES
            (1,1,'2026-03-07 17:00',1000,'{}'),
            (1,1,'2026-03-07 17:01',5000,'{}'),
            (1,1,'2026-03-08 05:00',2000,'{}'),
            (1,1,'2026-03-08 08:00',7000,'{}'),
            (2,1,'2026-03-08 09:00',9000,'{}'),
            (1,2,'2026-03-08 14:00',4000,'{}'),
            (1,3,'2026-03-08 15:00',3000,'{}'),
            (1,4,'2026-03-08 15:00',6000,'{}'),
            (1,1,'2026-03-08 15:00',NULL,NULL),
            (1,1,'2026-03-08 16:01',8000,'{}');",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let zone = "America/New_York";
    let me = report(&mut tx, true, 1, zone).await.unwrap();
    assert_eq!(me["start_date"], "2026-03-08");
    assert_eq!(me["previous_as_of"], "2026-03-07T17:00:00+00:00");
    assert_eq!(
        me["previous"],
        json!({"listeners":1,"books":1,"listened_ms":1000})
    );
    assert_eq!(
        me["totals"],
        json!({"listeners":1,"books":2,"listened_ms":12000})
    );
    assert_eq!(me["series"].as_array().unwrap().len(), 13);
    assert_eq!(me["previous_series"].as_array().unwrap().len(), 13);
    assert_eq!(me["previous_series"][12]["label"], "12:00");
    assert_eq!(me["previous_series"][12]["listened_ms"], 1000);
    assert_eq!(me["previous_series"][11]["listeners"], 0);
    assert_eq!(me["series"][0]["listened_ms"], 2000);
    assert_eq!(me["series"][2]["listened_ms"], 0);
    assert_eq!(me["series"][4]["listened_ms"], 7000);
    assert_eq!(me["top"][0]["title"], "公开");
    assert_eq!(me["top"][1]["title"], "只读");
    let admin = report(&mut tx, false, 1, zone).await.unwrap();
    assert_eq!(
        admin["totals"],
        json!({"listeners":2,"books":2,"listened_ms":22000})
    );
    assert_eq!(admin["top"][0]["listeners"], 2);
    assert_eq!(admin["top"][1]["title"], "隐藏");
    let week = report(&mut tx, true, 7, zone).await.unwrap();
    assert_eq!(week["series"].as_array().unwrap().len(), 7);
    assert_eq!(week["previous_series"].as_array().unwrap().len(), 7);
    assert_eq!(week["previous_series"][0]["label"], "02/23");
    assert_eq!(week["previous_series"][6]["label"], "03/01");
    assert_eq!(week["series"][5]["listened_ms"], 6000);
    assert_eq!(week["totals"]["listened_ms"], 18000);
    assert_eq!(week["previous"]["listened_ms"], 0);
    sqlx::query("DELETE FROM library_grants WHERE user_id = 1")
        .execute(&mut *tx)
        .await
        .unwrap();
    let empty = report(&mut tx, true, 30, "Asia/Shanghai").await.unwrap();
    assert_eq!(empty["series"].as_array().unwrap().len(), 30);
    assert_eq!(empty["previous_series"].as_array().unwrap().len(), 30);
    assert_eq!(empty["previous"], empty["totals"]);
    assert_eq!(
        empty["totals"],
        json!({"listeners":0,"books":0,"listened_ms":0})
    );
    assert_eq!(empty["top"], json!([]));
    assert!(report(&mut tx, false, 1, "Invalid/Zone").await.is_none());
    tx.rollback().await.unwrap();
}
