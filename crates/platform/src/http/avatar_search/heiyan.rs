//! Black Rock's public search also indexes descriptions and keywords.
//! Follow only a credited author's work, and verify both byline and ID
//! again on the book page. The search result's icon is a jacket.
use super::*;

pub(super) fn photo(url: &Url) -> bool {
    url.host_str() == Some("b-new.heiyanimg.com")
        && url
            .path()
            .strip_prefix("/people/")
            .and_then(|s| s.strip_suffix(".jpg@!ul"))
            .and_then(number)
            .is_some()
        && url
            .query()
            .is_none_or(|s| !s.is_empty() && s.len() <= 20 && s.bytes().all(|c| c.is_ascii_digit()))
        && url.fragment().is_none()
}

#[derive(Debug)]
struct Hit {
    book: u64,
    author: u64,
    name: String,
    title: String,
}

fn find(data: &Value, query: &str, works: &Works) -> Result<Option<Hit>, Problem> {
    if data["success"] != true || data["code"] != 1 {
        return Err(UNAVAILABLE);
    }
    let mut hits = data["data"]["content"]
        .as_array()
        .ok_or(UNAVAILABLE)?
        .iter()
        .filter_map(|entry| {
            let name = field(&entry["authorname"])?;
            if !people::same_name(name, query, Role::Author) {
                return None;
            }
            Some(Hit {
                book: id(&entry["id"])?,
                author: id(&entry["authorid"])?,
                name: name.to_owned(),
                title: field(&entry["name"])?.to_owned(),
            })
        });
    let Some(first) = hits.next() else {
        return Ok(None);
    };
    if works.contains(&first.title) {
        return Ok(Some(first));
    }
    let mut ambiguous = false;
    for row in hits {
        if works.contains(&row.title) {
            return Ok(Some(row));
        }
        ambiguous |= first.author != row.author;
    }
    Ok((!ambiguous).then_some(first))
}

fn profile(
    html: &str,
    source_url: String,
    expected: Option<Hit>,
    works: &Works,
) -> Result<Option<Candidate>, Problem> {
    let (name, title) = book_credit(html)?;
    let block = between(html, r#"class="author-zone column-2">"#, "</div>").ok_or(UNAVAILABLE)?;
    let uid = between(block, r#"href="https://www.heiyan.com/people/"#, "\"")
        .and_then(number)
        .ok_or(UNAVAILABLE)?;
    if let Some(hit) = expected
        && (hit.author != uid
            || !people::same_name(&hit.name, &name, Role::Author)
            || hit.title != title)
    {
        return Ok(None);
    }
    let Some(image_url) =
        between(block, r#"orgSrc=""#, "\"").and_then(|s| image(s, &["b-new.heiyanimg.com"]))
    else {
        return Ok(None);
    };
    let url = Url::parse(&image_url).map_err(|_| UNAVAILABLE)?;
    if !photo(&url)
        || url.path() != format!("/people/{uid}.jpg@!ul")
        || !between(block, r#"alt=""#, "\"")
            .is_some_and(|label| people::same_name(label, &name, Role::Author))
    {
        return Ok(None);
    }
    Ok(Some(Candidate {
        name,
        source_url,
        detail: works.label(&title),
        image_url,
        preview_id: None,
        credit_url: None,
    }))
}

pub(super) async fn lookup(query: &str, works: &Works) -> Result<Vec<Candidate>, Problem> {
    let (book, expected) = if query.contains('/') {
        let url = link(query, &["www.heiyan.com", "m.heiyan.com", "w2.heiyan.com"])?;
        let key = url
            .path()
            .trim_end_matches('/')
            .strip_prefix("/book/")
            .and_then(number)
            .ok_or(INVALID)?;
        (key, None)
    } else {
        let data = json(
            "https://search.heiyan.com/web/search",
            &[
                ("queryString", person_name(query)?),
                ("highlight", "false"),
                ("page", "1"),
            ],
        )
        .await?;
        let Some(hit) = find(&data, query, works)? else {
            return Ok(Vec::new());
        };
        (hit.book, Some(hit))
    };
    let url = format!("https://www.heiyan.com/book/{book}");
    Ok(profile(&html(&url).await?, url, expected, works)?
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn verify_book_author_and_avatar_share_an_id() {
        let input = json!({"success":true,"code":1,"data":{"content":[
            {"id":11,"name":"小雨","authorname":"别人","authorid":13},
            {"id":12,"name":"山水田园","authorname":"小雨","authorid":15},
            {"id":14,"name":"长街灯火","authorname":"小雨","authorid":41}
        ]}});
        assert!(find(&input, "小雨", &Works::default()).unwrap().is_none());
        let works = Works::new(vec!["长街灯火丨多人剧".into()]);
        let hit = || find(&input, "小雨", &works).unwrap();
        assert_eq!(hit().unwrap().book, 14);
        let doc = r#"<meta property="og:novel:author" content=" 小雨"/><meta property="og:novel:book_name" content="长街灯火"/><div class="author-zone column-2"><div class="left"><a href="https://www.heiyan.com/people/41" target="_blank"><img src="https://example.com/default.gif" orgSrc="https://b-new.heiyanimg.com/people/41.jpg@!ul?2" alt="小雨"/></a></div></div>"#;
        let item = profile(doc, "https://www.heiyan.com/book/14".into(), hit(), &works)
            .unwrap()
            .unwrap();
        assert_eq!(item.name, "小雨");
        assert_eq!(item.detail, "书名匹配 · 《长街灯火》");
        for bad in [
            doc.replace("41.jpg", "42.jpg"),
            doc.replace("长街灯火", "其它书"),
            doc.replace("小雨", "大雨"),
            doc.replace("heiyanimg.com", "heiyanimg.com.invalid"),
            doc.replace("/people/41.jpg", "/book/41.jpg"),
        ] {
            assert!(
                profile(&bad, String::new(), hit(), &works)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(find(&json!({"success":false}), "小雨", &works).is_err());
    }
}
