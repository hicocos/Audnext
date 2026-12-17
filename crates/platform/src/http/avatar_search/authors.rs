use super::*;
use serde_json::Deserializer;

pub(super) async fn wikipedia(query: &str, role: Role) -> Result<Vec<Candidate>, Problem> {
    let data = json(
        "https://zh.wikipedia.org/w/api.php",
        &[
            ("action", "query"),
            ("format", "json"),
            ("formatversion", "2"),
            ("prop", "pageimages|pageterms"),
            ("pilicense", "free"),
            ("titles", query),
            ("redirects", "1"),
            ("piprop", "thumbnail|name"),
            ("pithumbsize", "480"),
            ("wbptterms", "description"),
        ],
    )
    .await?;
    wiki_pages(&data, query, role)
}

fn wiki_pages(data: &Value, query: &str, role: Role) -> Result<Vec<Candidate>, Problem> {
    let pages = data["query"]["pages"].as_array().ok_or(UNAVAILABLE)?;
    Ok(pages
        .iter()
        .filter(|page| page["ns"] == 0)
        .filter_map(|page| {
            // A title can redirect to a historic event, a novel, or another
            // person entirely. Only trust exact names with matching occupations.
            let name = field(&page["title"])?;
            let description = field(&page["terms"]["description"][0])?;
            if !people::same_name(query, name, role) || !people::matches_job(description, role) {
                return None;
            }
            let file = field(&page["pageimage"])?;
            let mut credit = Url::parse("https://commons.wikimedia.org/wiki/").ok()?;
            credit
                .path_segments_mut()
                .ok()?
                .pop_if_empty()
                .push(&format!("File:{file}"));
            Some(Candidate {
                name: name.to_owned(),
                detail: description.to_owned(),
                image_url: image(
                    page["thumbnail"]["source"].as_str()?,
                    &["upload.wikimedia.org", "thumb.wikimedia.org"],
                )?,
                source_url: format!("https://zh.wikipedia.org/?curid={}", id(&page["pageid"])?),
                preview_id: None,
                credit_url: Some(credit.into()),
            })
        })
        .collect())
}

pub(super) async fn open_library(query: &str) -> Result<Vec<Candidate>, Problem> {
    let data = library_metadata(
        "https://openlibrary.org/search/authors.json",
        &[
            ("q", query),
            ("limit", "5"),
            ("fields", "key,name,top_work,alternate_names"),
        ],
    )
    .await?;
    let mut items = Vec::new();
    let mut failed = false;
    for candidate in open_authors(&data, query)? {
        // The search index lists authors without photos too. Fetch only
        // matching public records. An unavailable record must not throw
        // away a confirmed photo from another author with the same name.
        match library_metadata(&format!("{}.json", candidate.source_url), &[]).await {
            Ok(doc) if has_photo(&doc, &candidate.source_url) => items.push(candidate),
            Ok(_) => {}
            Err(_) => failed = true,
        }
    }
    if failed && items.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(items)
}

// Pace requests from concurrent searches to the identified-client rate.
// No names, result histories or URLs are held in this shared state.
static LIBRARY_REQUEST: tokio::sync::Mutex<Option<Instant>> = tokio::sync::Mutex::const_new(None);

async fn library_metadata(url: &str, params: &[(&str, &str)]) -> Result<Value, Problem> {
    let mut previous = LIBRARY_REQUEST.lock().await;
    if let Some(instant) = *previous {
        tokio::time::sleep(Duration::from_millis(350).saturating_sub(instant.elapsed())).await;
    }
    *previous = Some(Instant::now());
    drop(previous);
    json(url, params).await
}

fn has_photo(doc: &Value, url: &str) -> bool {
    field(&doc["key"]).is_some_and(|key| url.strip_prefix("https://openlibrary.org") == Some(key))
        && doc["photos"]
            .as_array()
            .is_some_and(|photos| photos.iter().any(|photo| id(photo).is_some()))
}

fn open_authors(data: &Value, query: &str) -> Result<Vec<Candidate>, Problem> {
    let docs = data["docs"].as_array().ok_or(UNAVAILABLE)?;
    Ok(docs
        .iter()
        .filter_map(|doc| {
            let key = field(&doc["key"])?;
            number(key.strip_prefix("OL")?.strip_suffix('A')?)?;
            let name = field(&doc["name"])?;
            if !people::same_name(query, name, Role::Author)
                && !doc["alternate_names"].as_array().is_some_and(|aliases| {
                    aliases
                        .iter()
                        .filter_map(field)
                        .any(|s| people::same_name(query, s, Role::Author))
                })
            {
                return None;
            }
            Some(Candidate {
                name: name.to_owned(),
                detail: {
                    let credit = field(&doc["top_work"])
                        .map_or_else(|| "作者资料".to_owned(), |work| format!("《{work}》"));
                    if people::same_name(query, name, Role::Author) {
                        credit
                    } else {
                        format!("别名匹配「{query}」 · {credit}")
                    }
                },
                image_url: format!(
                    "https://covers.openlibrary.org/a/olid/{key}-M.jpg?default=false"
                ),
                source_url: format!("https://openlibrary.org/authors/{key}"),
                preview_id: None,
                credit_url: None,
            })
        })
        .collect())
}

// Both profiles contain server-rendered data with non-JSON expressions in
// unrelated fields. Decode only the JSON string at the start of a field.
// Never run scripts or interpret frontend markup as executable code.
fn quoted(text: &str) -> Option<String> {
    String::deserialize(&mut Deserializer::from_str(text)).ok()
}

fn fanqie_target(query: &str) -> Result<(String, bool), Problem> {
    let url;
    let value = if query.contains('/') {
        url = link(query, &["fanqienovel.com", "www.fanqienovel.com"])?;
        let path = url.path().trim_end_matches('/');
        if let Some(book) = path.strip_prefix("/page/") {
            number(book).ok_or(INVALID)?;
            return Ok((format!("https://fanqienovel.com/page/{book}"), true));
        }
        path.strip_prefix("/author-page/").ok_or(INVALID)?
    } else {
        query
    };
    // Some publisher-managed profiles have a negative numeric ID.
    // Normal user IDs can carry a second, numeric component.
    if let Some(rest) = value.strip_prefix('-') {
        number(rest).ok_or(INVALID)?;
    } else if let Some((key, suffix)) = value.split_once('-') {
        number(key).ok_or(INVALID)?;
        number(suffix).ok_or(INVALID)?;
    } else {
        number(value).ok_or(INVALID)?;
    }
    Ok((
        format!("https://fanqienovel.com/author-page/{value}"),
        false,
    ))
}

pub(super) async fn fanqie(query: &str) -> Result<Vec<Candidate>, Problem> {
    let (url, book) = fanqie_target(query)?;
    fanqie_page(&html(&url).await?, url, book)
}

fn fanqie_page(page: &str, source_url: String, book: bool) -> Result<Vec<Candidate>, Problem> {
    let (name, src, detail) = if book {
        let (_, person) = page
            .split_once(r#""page":{"hasFetch":true,"author":"#)
            .ok_or(UNAVAILABLE)?;
        let name = quoted(person).ok_or(UNAVAILABLE)?;
        let (before, rest) = person.split_once(r#","avatarUri":"#).ok_or(UNAVAILABLE)?;
        let src = quoted(rest).ok_or(UNAVAILABLE)?;
        let detail = before
            .split_once(r#","bookName":"#)
            .and_then(|(_, value)| quoted(value))
            .map_or_else(
                || "作品页作者".to_owned(),
                |title| format!("《{title}》作者"),
            );
        (name, src, detail)
    } else {
        let (_, info) = page
            .split_once(r#""author":{"userInfo":"#)
            .ok_or(UNAVAILABLE)?;
        // Stay inside userInfo. A missing photo is legitimate and must not
        // pick up the next writer's image from recommendations.
        let (name, src) = if let Ok(value) = Value::deserialize(&mut Deserializer::from_str(info)) {
            let name = field(&value["username"]).ok_or(UNAVAILABLE)?;
            let Some(src) = value["avatar"].as_str() else {
                return Ok(Vec::new());
            };
            (name.to_owned(), src.to_owned())
        } else {
            // Older pages can include JavaScript undefined in later fields.
            let profile = info.split_once('}').ok_or(UNAVAILABLE)?.0;
            let name = profile
                .split_once(r#""username":"#)
                .and_then(|(_, s)| quoted(s))
                .ok_or(UNAVAILABLE)?;
            let Some(src) = profile
                .split_once(r#""avatar":"#)
                .and_then(|(_, s)| quoted(s))
            else {
                return Ok(Vec::new());
            };
            (name, src)
        };
        (name, src, "作家主页".into())
    };
    if name.trim().is_empty() || src.is_empty() || src.contains("/novel-static/") {
        return Ok(Vec::new());
    }
    let hosts = [
        "p3-reading-sign.fqnovelpic.com",
        "p6-reading-sign.fqnovelpic.com",
        "p9-reading-sign.fqnovelpic.com",
        "p3-novel.byteimg.com",
        "p6-novel.byteimg.com",
        "p9-novel.byteimg.com",
    ];
    Ok(vec![Candidate {
        name,
        detail,
        image_url: image(&src, &hosts).ok_or(UNAVAILABLE)?,
        source_url,
        preview_id: None,
        credit_url: None,
    }])
}

pub(super) async fn zongheng(query: &str, works: &Works) -> Result<Vec<Candidate>, Problem> {
    let (uid, work) = if query.contains('/') {
        let url = link(query, &["home.zongheng.com"])?;
        let value = url
            .path()
            .trim_end_matches('/')
            .strip_prefix("/people/")
            .ok_or(INVALID)?;
        (number(value).ok_or(INVALID)?, None)
    } else if let Some(uid) = number(query) {
        (uid, None)
    } else {
        let data = json(
            "https://search.zongheng.com/search/book",
            &[
                ("keyword", person_name(query)?),
                ("pageNo", "1"),
                ("pageNum", "20"),
            ],
        )
        .await?;
        let Some(found) = author_match(&data, query, works)? else {
            return Ok(Vec::new());
        };
        found
    };
    let url = format!("https://home.zongheng.com/people/{uid}");
    let by_name = !query.contains('/') && number(query).is_none();
    let mut items = zongheng_page(&html(&url).await?, url, work.clone())?;
    if by_name {
        items.retain(|item| people::same_name(&item.name, query, Role::Author));
    }
    if let (Some(item), Some(title)) = (items.first_mut(), work) {
        item.detail = works.label(&title);
    }
    Ok(items)
}

fn author_match(
    data: &Value,
    query: &str,
    works: &Works,
) -> Result<Option<(u64, Option<String>)>, Problem> {
    if data["code"] != 0 {
        return Err(UNAVAILABLE);
    }
    let Some(books) = data["data"]["datas"]["list"].as_array() else {
        // An empty search may omit datas and provide unrelated
        // recommendations. Accept that response only for this keyword.
        let recommendations_only = data["data"]["datas"].is_null()
            && data["data"]["keyword"] == query
            && data["data"]["recDataList"].is_array();
        return if data["data"]["datas"]["total"] == 0 || recommendations_only {
            Ok(None)
        } else {
            Err(UNAVAILABLE)
        };
    };
    // The endpoint also searches titles and descriptions. Only follow the
    // exact byline, preferring a title known in this library.
    Ok(books
        .iter()
        .filter_map(|book| {
            let name = field(&book["authorName"])?
                .replace(r#"<font color="RED">"#, "")
                .replace("</font>", "");
            if name.trim().to_lowercase() != query.to_lowercase() {
                return None;
            }
            Some((
                id(&book["authorId"])?,
                field(&book["name"])
                    .filter(|s| !s.contains('<'))
                    .map(str::to_owned),
            ))
        })
        .min_by_key(|(_, title)| !title.as_deref().is_some_and(|title| works.contains(title))))
}

pub(super) fn zongheng_photo(url: &Url) -> bool {
    url.host_str() == Some("static.zongheng.com")
        && url.path().starts_with("/userimage/")
        && !url.path().split('/').any(|s| {
            s.eq_ignore_ascii_case("default")
                || s.split_once('.')
                    .is_some_and(|(k, _)| k.eq_ignore_ascii_case("default"))
        })
}

fn zongheng_page(
    page: &str,
    source_url: String,
    work: Option<String>,
) -> Result<Vec<Candidate>, Problem> {
    let (_, author) = page
        .split_once(r#"class="uname"><h4>"#)
        .ok_or(UNAVAILABLE)?;
    let (name, _) = author.split_once("</h4>").ok_or(UNAVAILABLE)?;
    let name = quick_xml::escape::unescape(name).map_err(|_| UNAVAILABLE)?;
    let Some(src) = page
        .split("image:")
        .skip(1)
        .filter_map(quoted)
        .find(|img| img.contains("/userimage/"))
    else {
        return Ok(Vec::new());
    };
    let image_url = image(&src, &["static.zongheng.com"]).ok_or(UNAVAILABLE)?;
    if !zongheng_photo(&Url::parse(&image_url).map_err(|_| UNAVAILABLE)?) {
        return Ok(Vec::new());
    }
    Ok(vec![Candidate {
        name: name.into_owned(),
        detail: work.map_or_else(|| "作家主页".to_owned(), |book| format!("《{book}》")),
        image_url,
        source_url,
        preview_id: None,
        credit_url: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reference_sites_preserve_attribution_and_exclude_foreign_targets() {
        let data = json!({"query":{"pages":[{"ns":0,"title":"山月","terms":{"description":["网络作家"]},"pageid":3,"pageimage":"A B.jpg",
            "thumbnail":{"source":"https://upload.wikimedia.org/thumb/path.jpg"}},
            {"ns":0,"title":"Missing","missing":true},{"ns":0,"title":"Fake","pageid":7,
             "pageimage":"Fake.jpg","thumbnail":{"source":"https://invalid.test/img"}}]}});
        let items = wiki_pages(&data, "山月", Role::Author).unwrap();
        assert!(
            wiki_pages(&data, "山月", Role::Narrator)
                .unwrap()
                .is_empty()
        );
        let mut bad = data.clone();
        bad["query"]["pages"][0]["title"] = json!("褒姒");
        bad["query"]["pages"][0]["terms"]["description"] = json!(["周幽王王后"]);
        assert!(
            wiki_pages(&bad, "烽火戏诸侯", Role::Author)
                .unwrap()
                .is_empty()
        );
        assert!(wiki_pages(&bad, "褒姒", Role::Author).unwrap().is_empty());
        assert!(wiki_pages(&data, "海风", Role::Author).unwrap().is_empty());
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].credit_url.as_deref(),
            Some("https://commons.wikimedia.org/wiki/File:A%20B.jpg")
        );
        let data = json!({"docs":[{"key":"OL32A","name":"海风","top_work":"山川"},
            {"key":"OL3/invalidA","name":"海风"},{"key":"OL33A","name":"Sea Breeze","alternate_names":["海风"]},{"key":"OL34A","name":"其他作家"}]});
        let items = open_authors(&data, "海风").unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].image_url.ends_with("/OL32A-M.jpg?default=false"));
        assert!(items[0].detail.contains("山川"));
        assert!(items[1].detail.contains("别名匹配"));
        let source = &items[0].source_url;
        assert!(!has_photo(&json!({"key":"/authors/OL32A"}), source));
        assert!(!has_photo(
            &json!({"key":"/authors/OL32A","photos":[-1,0]}),
            source
        ));
        assert!(!has_photo(
            &json!({"key":"/authors/OL33A","photos":[123]}),
            source
        ));
        assert!(has_photo(
            &json!({"key":"/authors/OL32A","photos":[123]}),
            source
        ));
        assert!(open_authors(&json!({"error":"oops"}), "x").is_err());
    }

    #[test]
    fn writer_credit_not_a_keyword_match_in_the_title() {
        let data = json!({"code":0,"data":{"datas":{"list":[
            {"name":"山月","authorId":1,"authorName":"春风"},
            {"name":"潮汐","authorId":2,"authorName":"<font color=\"RED\">山月</font>"}
        ]}}});
        assert_eq!(
            author_match(&data, "山月", &Works::default()).unwrap(),
            Some((2, Some("潮汐".to_owned())))
        );
        assert_eq!(
            author_match(&data, "潮汐", &Works::default()).unwrap(),
            None
        );
        let empty = json!({"code":0,"data":{"keyword":"山月","recDataList":[{"authorId":1,"authorName":"山月"}]}});
        assert_eq!(
            author_match(&empty, "山月", &Works::default()).unwrap(),
            None
        );
        assert!(author_match(&empty, "其他人", &Works::default()).is_err());
        assert!(author_match(&json!({"code":0,"data":{}}), "山月", &Works::default()).is_err());
        let page = r#"<div class="uname"><h4>山月</h4></div> image:"https:\u002F\u002Fstatic.zongheng.com\u002Fuserimage\u002Fhead.jpeg",isAuthor:c"#;
        let items = zongheng_page(page, "home".into(), None).unwrap();
        assert_eq!(
            items[0].image_url,
            "https://static.zongheng.com/userimage/head.jpeg"
        );
    }

    #[test]
    fn zongheng_shared_icon_is_not_a_writer_photo() {
        for picture in [
            "default/image_120_120.gif",
            "DEFAULT/avatar.png",
            "default.jpg",
        ] {
            let html = format!(
                r#"<div class="uname"><h4>山月</h4></div> image:"https://static.zongheng.com/userimage/{picture}",isAuthor:c"#
            );
            assert!(
                zongheng_page(&html, "home".into(), None)
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn fanqie_profile_and_book_pages_only_read_author_images() {
        assert_eq!(
            fanqie_target("https://fanqienovel.com/author-page/10-23?ref=x").unwrap(),
            ("https://fanqienovel.com/author-page/10-23".into(), false)
        );
        for bad in ["10-23-99", "--91", "-1-9", "-0", "34--34"] {
            assert!(fanqie_target(bad).is_err());
        }
        assert_eq!(
            fanqie_target("https://fanqienovel.com/author-page/-9700")
                .unwrap()
                .0,
            "https://fanqienovel.com/author-page/-9700"
        );
        let default = r#""author":{"userInfo":{"description":"没有头像","username":"山月","author_id":"9700"},"another":{"avatar":"https://p3-novel.byteimg.com/other.jpg"}}"#;
        assert!(
            fanqie_page(default, "profile".into(), false)
                .unwrap()
                .is_empty()
        );
        let page = r#""author":{"userInfo":{"username":"山月","name":"xx","avatar":"https:\u002F\u002Fp3-reading-sign.fqnovelpic.com\u002Fx?sign=abc%2Fdef","other":undefined}}"#;
        let items = fanqie_page(page, "user".into(), false).unwrap();
        assert!(items[0].image_url.ends_with("?sign=abc%2Fdef"));
        let page = r#""page":{"hasFetch":true,"author":"山月","bookName":"溪流","cover":"wrong","avatarUri":"https://p3-reading-sign.fqnovelpic.com/right.jpg"}"#;
        let items = fanqie_page(page, "book".into(), true).unwrap();
        assert_eq!(items[0].detail, "《溪流》作者");
        assert!(items[0].image_url.ends_with("/right.jpg"));
        assert!(
            fanqie_page(
                &page.replace("right.jpg", "novel-static/default"),
                "book".into(),
                true
            )
            .unwrap()
            .is_empty()
        );
    }
}
