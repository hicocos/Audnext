//! Qimao separates contributors with the same pen name by publishing
//! catalog. Follow an exact byline, keep that catalog, and read only the
//! portrait on its public author page. Search thumbnails are book jackets.
use super::*;
use sha2::{Digest, Sha256};

const HOST: &str = "www.qimao.com";
const CDN: &str = "cdn.qimao.com";

pub(super) fn photo(url: &Url) -> bool {
    if url.host_str() != Some(CDN) || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    let Some((folder, file)) = url
        .path()
        .strip_prefix("/bookimg/zww/upload/avatar/")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    let Some((key, ext)) = file.rsplit_once('.') else {
        return false;
    };
    !folder.is_empty()
        && folder.len() <= 3
        && folder.bytes().all(|c| c.is_ascii_digit())
        && number(key).is_some()
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

#[derive(Debug, PartialEq)]
struct Author {
    name: String,
    catalog: u64,
}

impl Author {
    fn parse(value: &str) -> Option<Self> {
        let url = link(value, &[HOST]).ok()?;
        let (encoded, suffix) = url
            .path()
            .strip_prefix("/zuozhe/")?
            .trim_end_matches('/')
            .rsplit_once('_')?;
        if encoded.contains(['/', '&', '=']) {
            return None;
        }
        // Decode one path component, not the rest of a pasted share link.
        let encoded = encoded.replace('+', "%2B");
        let (name, _) = url::form_urlencoded::parse(encoded.as_bytes()).next()?;
        if name.contains(['\\', '\u{fffd}', '%']) || name.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            name: person_name(name.trim()).ok()?.to_owned(),
            catalog: number(suffix)?,
        })
    }

    fn url(&self) -> Result<String, Problem> {
        let mut url = Url::parse("https://www.qimao.com/zuozhe/").map_err(|_| UNAVAILABLE)?;
        url.path_segments_mut()
            .map_err(|_| INVALID)?
            .pop_if_empty()
            .push(&format!("{}_{}", self.name, self.catalog))
            .push("");
        Ok(url.into())
    }
}

fn byline(value: &Value, query: &str, works: &Works) -> Result<Option<(Author, String)>, Problem> {
    let rows = value["data"]["search_list"].as_array().ok_or(UNAVAILABLE)?;
    let mut best: Option<(Author, String)> = None;
    let mut local = false;
    let mut ambiguous = false;
    for row in rows {
        let Some(name) =
            field(&row["author"]).filter(|n| people::same_name(n, query, Role::Author))
        else {
            continue;
        };
        let Some(person) = field(&row["author_url"]).and_then(Author::parse) else {
            continue;
        };
        if person.name != name || id(&row["book_id"]).is_none() {
            continue;
        }
        let Some(title) = field(&row["title"]) else {
            continue;
        };
        let matched = works.contains(title);
        if best.is_none() || (matched && !local) {
            best = Some((person, title.to_owned()));
            local = matched;
            ambiguous = false;
        } else if matched == local && best.as_ref().is_some_and(|(p, _)| p != &person) {
            ambiguous = true;
        }
    }
    Ok(if ambiguous { None } else { best })
}

fn portrait(page: &str, author: &Author) -> Result<Option<String>, Problem> {
    // The same header gains a "table" class on syndicated writer pages.
    // Scope the portrait to this one author block in either layout.
    let profile = between(
        page,
        r#"class="author-info-content "#,
        r#"class="author-name""#,
    )
    .ok_or(UNAVAILABLE)?;
    let label = between(page, r#"class="author-name""#, "</div>")
        .and_then(|s| between(s, r#"<span class="txt""#, "</span>"))
        .and_then(|s| s.split_once('>'))
        .map(|(_, name)| name.trim())
        .ok_or(UNAVAILABLE)?;
    if quick_xml::escape::unescape(label).map_err(|_| UNAVAILABLE)? != author.name
        || !page.contains(&format!(r#"sourceId:"{}",authorDetail:"#, author.catalog))
    {
        return Ok(None);
    }
    let Some(raw) = between(profile, r#"class="qm-circle-image-inner""#, "</div>")
        .and_then(|s| between(s, r#"<img src=""#, "\""))
    else {
        return Ok(None);
    };
    let Some(url) = image(raw, &[CDN]) else {
        return Ok(None);
    };
    Ok(photo(&Url::parse(&url).map_err(|_| UNAVAILABLE)?).then_some(url))
}

// A legacy numeric .jpg link can return a shared PNG logo even for a
// valid writer. The identifier alone does not tell us whether the writer
// uploaded a picture. Compare the published image bytes, not the byline,
// image dimensions, or the colors of a user's custom illustration.
// Current upload keys contain at least 13 timestamp digits. A shorter
// number only triggers verification. It is never itself a reason to drop an image.
fn legacy_photo(url: &Url) -> bool {
    photo(url)
        && url
            .path()
            .rsplit('/')
            .next()
            .and_then(|file| file.strip_suffix(".jpg"))
            .is_some_and(|id| id.len() < 13)
}

fn shared_logo(bytes: &[u8]) -> bool {
    const SHA256: &str = "35905d559e5923dce68986b5dc74aa72574736b252543e903d80a0d677a4c625";
    format!("{:x}", Sha256::digest(bytes)) == SHA256
}

async fn custom_portrait(source: Option<String>) -> Result<Option<String>, Problem> {
    let Some(value) = source else { return Ok(None) };
    let url = Url::parse(&value).map_err(|_| UNAVAILABLE)?;
    if legacy_photo(&url) {
        let response = public_get(url.as_str(), &[]).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if response.status() != StatusCode::OK {
            return Err(UNAVAILABLE);
        }
        // Compare only assets with the exact byte length, even when the
        // origin omits Content-Length. Stop reading other images early.
        const LOGO_LEN: usize = 28_838;
        if response
            .content_length()
            .is_some_and(|n| n != LOGO_LEN as u64)
        {
            return Ok(Some(value));
        }
        let mut bytes = Vec::with_capacity(LOGO_LEN);
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
            if bytes.len() + chunk.len() > LOGO_LEN {
                return Ok(Some(value));
            }
            bytes.extend_from_slice(&chunk);
        }
        if shared_logo(&bytes) {
            return Ok(None);
        }
    }
    Ok(Some(value))
}

pub(super) async fn lookup(
    query: &str,
    works: &Works,
    matched_title: &mut Option<String>,
) -> Result<Vec<Candidate>, Problem> {
    let (author, title) = if query.contains('/') {
        (Author::parse(query).ok_or(INVALID)?, None)
    } else {
        let name = person_name(query)?;
        let data = json(
            "https://www.qimao.com/qimaoapi/api/search/result",
            &[("keyword", name), ("page", "1")],
        )
        .await?;
        let Some((author, title)) = byline(&data, name, works)? else {
            return Ok(Vec::new());
        };
        (author, Some(title))
    };
    let source_url = author.url()?;
    let raw = portrait(&html(&source_url).await?, &author)?;
    let Some(image_url) = custom_portrait(raw).await? else {
        *matched_title = title.filter(|s| works.contains(s));
        return Ok(Vec::new());
    };
    Ok(vec![Candidate {
        name: author.name,
        detail: title
            .as_deref()
            .map_or_else(|| "七猫作家主页".to_owned(), |title| works.label(title)),
        source_url,
        image_url,
        preview_id: None,
        credit_url: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rebuild_only_an_individual_author_link() {
        let input = "http://www.qimao.com/zuozhe/%E4%BA%91%E8%88%9F_14/?share=1#ref";
        let author = Author::parse(input).unwrap();
        assert_eq!(author.name, "云舟");
        assert_eq!(
            author.url().unwrap(),
            "https://www.qimao.com/zuozhe/%E4%BA%91%E8%88%9F_14/"
        );
        for invalid in [
            "https://www.qimao.com/zuozhe/A%2FB_14/",
            "https://www.qimao.com/zuozhe/A%3fb_14/",
            "https://www.qimao.com/zuozhe/A%252fb_14/",
            "https://www.qimao.com/zuozhe/A%0Db_14/",
            "https://www.qimao.com/zuozhe/A_14/test_14",
            "https://www.qimao.com/zuozhe/A_0/",
            "https://www.qimao.com/shuku/999/",
            "https://www.qimao.com.invalid/zuozhe/A_14/",
        ] {
            assert!(Author::parse(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn exact_byline_and_catalog_prefer_a_known_work() {
        let row = |name: &str, title: &str, suffix: u32| {
            json!({
                "author":name,"title":title,"book_id":"73",
                "author_url":format!("https://www.qimao.com/zuozhe/{name}_{suffix}/")
            })
        };
        let input = json!({"data":{"search_list":[row("云舟客","云舟",14),row("云舟","别的书",243),row("云舟","晚风起",14)],"do_you_like_list":[row("陌生人","晚风起",14)]}});
        assert!(byline(&input, "云舟", &Works::default()).unwrap().is_none());
        let known = Works::new(vec!["晚风起【完结】".into()]);
        let (author, title) = byline(&input, "云舟", &known).unwrap().unwrap();
        assert_eq!(author.catalog, 14);
        assert_eq!(title, "晚风起");
        assert!(byline(&input, "陌生人", &known).unwrap().is_none());
        assert!(byline(&json!({"data":{}}), "云舟", &known).is_err());
    }

    #[test]
    fn verify_legacy_image_content_without_excluding_custom_avatars() {
        let link = |p: &str| {
            Url::parse(&format!(
                "https://cdn.qimao.com/bookimg/zww/upload/avatar/4/{p}"
            ))
            .unwrap()
        };
        assert!(legacy_photo(&link("12345.jpg")));
        assert!(legacy_photo(&link("901.jpg")));
        assert!(!legacy_photo(&link("12345.jpg?other=example")));
        assert!(!legacy_photo(&link("1600759013222592.jpg")));
        assert!(!legacy_photo(&link("1600759013222592.png")));
        assert!(!shared_logo(&vec![42; 28838]));
    }

    #[test]
    fn author_badge_and_jacket_cannot_substitute_for_a_portrait() {
        let raw = "https://cdn.qimao.com/bookimg/zww/upload/avatar/0/1722222222222222.png";
        let page = format!(
            r#"<div class="author-info-content clearfix"><div class="qm-circle-image-inner"><a><img src="{raw}"></a></div>
           <div class="author-name"><span class="txt">云舟</span></div><img src="{raw}"></div>
           <script>sourceId:"14",authorDetail:{{}}</script>"#
        );
        let author = Author {
            name: "云舟".into(),
            catalog: 14,
        };
        assert_eq!(portrait(&page, &author).unwrap().as_deref(), Some(raw));
        let syndicated = page.replace("content clearfix", "content clearfix table");
        assert_eq!(
            portrait(&syndicated, &author).unwrap().as_deref(),
            Some(raw)
        );
        let default = syndicated.replacen(
            raw,
            "https://cdn-front.qimao.com/zuozhe/web/img/default-photo.8dfc8a34.png",
            1,
        );
        assert!(portrait(&default, &author).unwrap().is_none());
        for changed in ["云舟客", "别名"] {
            assert!(
                portrait(&page.replace("云舟", changed), &author)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            portrait(&page.replace("\"14\"", "\"42\""), &author)
                .unwrap()
                .is_none()
        );
        for wrong in [
            "https://cdn-front.qimao.com/zuozhe/web/img/default-photo.8dfc8a34.png",
            "https://cdn.qimao.com/bookimg/public/images/cover/0/123.png",
            "https://cdn.qimao.com/bookimg/zww/upload/avatar/2/default.png",
            "https://cdn.qimao.com/bookimg/zww/upload/avatar/2/123.png?other=1",
            "https://cdn.qimao.com.invalid/bookimg/zww/upload/avatar/1/123.jpg",
        ] {
            assert!(
                portrait(&page.replacen(raw, wrong, 1), &author)
                    .unwrap()
                    .is_none(),
                "{wrong}"
            );
        }
    }
}
