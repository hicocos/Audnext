use super::*;
use serde_json::json;

#[test]
fn catalog_http_compatibility_is_isolated_from_images_and_other_sites() {
    assert!(!std::ptr::eq(
        get_client("https://www.qimao.com/zuozhe/x_14/"),
        &HTTP
    ));
    for url in [
        "https://www.qimao.com.invalid/zuozhe/x_14/",
        "https://cdn.qimao.com/bookimg/zww/upload/avatar/10/12.jpg",
        "https://www.xxsy.net/book/42",
        "https://www.qimao.com@other.invalid/",
        "http://www.qimao.com/",
    ] {
        assert!(std::ptr::eq(get_client(url), &HTTP));
    }
}

#[tokio::test]
async fn retry_only_when_no_response_arrived() {
    use std::cell::Cell;
    for (stall, status) in [
        (true, 200),
        (false, 302),
        (false, 403),
        (false, 429),
        (false, 503),
    ] {
        let attempts = Cell::new(0);
        let result = send_with_retry(Duration::from_millis(5), || async {
            attempts.set(attempts.get() + 1);
            if stall && attempts.get() == 1 {
                std::future::pending::<()>().await;
            }
            Ok(axum::http::Response::builder()
                .status(status)
                .body(String::new())
                .unwrap()
                .into())
        })
        .await;
        assert_eq!(result.ok().unwrap().status().as_u16(), status);
        assert_eq!(attempts.get(), if stall { 2 } else { 1 });
    }
}

#[test]
fn only_known_image_hosts_and_individual_names_are_accepted() {
    let hosts = ["media.example.org"];
    assert_eq!(
        image("//media.example.org/image?a=1%2F2&b=3#x", &hosts).unwrap(),
        "https://media.example.org/image?a=1%2F2&b=3"
    );
    assert_eq!(
        image("http://media.example.org/a", &hosts).unwrap(),
        "https://media.example.org/a"
    );
    for url in [
        "",
        "//media.example.org",
        "https://other.example.org/p",
        "https://media.example.org.example.net/p",
        "data:image/png;base64,AA==",
        "https://media.example.org@127.0.0.1/a",
        "https://me:pw@media.example.org/p",
        "https://media.example.org:8000/p",
        "https://media.example.org\\@others.test/p",
        "https://media.example.org/p\n",
    ] {
        assert!(image(url, &hosts).is_none(), "{url}");
    }
    assert!(serde_json::from_value::<Query>(json!({"source":"other","query":"x"})).is_err());
    assert!(
        serde_json::from_value::<Query>(
            json!({"source":"ximalaya","query":"x","url":"https://example.net"})
        )
        .is_err()
    );
    for name in [
        "甲|乙",
        "https://other.test",
        "x?name",
        "abc#section",
        "mail@example.org",
    ] {
        assert!(person_name(name).is_err())
    }
}

#[tokio::test]
async fn bad_pastes_and_unsupported_pages_never_start_a_request() {
    for (source, query, page) in [
        (Source::Ximalaya, " \t ", 1),
        (Source::OpenLibrary, "A\nB", 1),
        (Source::Ximalaya, "77", 2),
        (Source::Wikipedia, "A", 2),
        (Source::Fanqie, "https://localhost/author-page/123", 1),
        (Source::Zongheng, "https://other.invalid/people/123", 1),
        (Source::Lanren, "https://www.lrts.me/user/23/more", 1),
        (Source::Ximalaya, "https://example.org/album/123", 1),
        (Source::Qingting, "https://www.qtfm.cn/channels/12", 1),
        (Source::Weibo, "https://weibo.com.invalid/u/123", 1),
        (Source::Ximalaya, "x", 0),
        (Source::Qidian, "https://www.qidian.com/chapter/1/2", 1),
        (Source::Heiyan, "https://www.heiyan.com/book/0", 1),
        (
            Source::Kujiang,
            "https://www.kujiang.com/book/42/private",
            1,
        ),
        (Source::Kujiang, "作家", 2),
    ] {
        assert!(matches!(
            lookup(
                Query {
                    source,
                    query: query.into(),
                    page: Some(page)
                },
                Role::Author,
                &Works::default(),
            )
            .await,
            Err(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "INVALID_AVATAR_QUERY",
                _
            ))
        ));
    }
}

#[test]
fn a_catalog_title_may_include_audio_edition_labels() {
    let titles = Works::new(vec![
        "【完结】古城旧事丨多人有声剧".to_owned(),
        "蓝色 ABC".to_owned(),
        "光".to_owned(),
    ]);
    assert!(titles.contains("古城旧事"));
    assert!(titles.contains("蓝色Ａｂｃ"));
    assert!(titles.contains("光"));
    assert!(!titles.contains("古城"));
    assert!(!titles.contains("蓝色天幕"));
    assert!(!titles.contains("——"));
}

#[tokio::test]
async fn a_catalog_refusal_pauses_that_site_only_and_does_not_mask_not_found() {
    let mut last = None;
    let response = |status| {
        axum::http::Response::builder()
            .status(status)
            .body(String::new())
            .unwrap()
            .into()
    };
    for code in [403, 429] {
        let result = with_cooloff(&mut last, async { accepted(response(code)) }).await;
        assert!(matches!(
            result,
            Err(Problem::Domain(_, "AVATAR_SOURCE_PAUSED", _))
        ));
        let blocked =
            with_cooloff::<()>(&mut last, async { panic!("no lookup during pause") }).await;
        assert!(blocked.is_err());
        last = Some(Instant::now() - COOL_OFF);
        let missing = with_cooloff(&mut last, async { accepted(response(404)) }).await;
        assert_eq!(missing.ok().unwrap().status(), StatusCode::NOT_FOUND);
    }
    let a = catalog_access("https://m.qidian.com/author/42/").unwrap();
    let b = catalog_access("https://www.xxsy.net/search/name").unwrap();
    assert!(!std::ptr::eq(a, b));
    assert!(std::ptr::eq(
        b,
        catalog_access("https://www.xxsy.net/book/42").unwrap()
    ));
    assert!(catalog_access("https://facepic.qidian.com/qd_face/349573/a12/0").is_none());
    assert!(catalog_access("https://www.qimao.com.invalid/").is_none());
}
