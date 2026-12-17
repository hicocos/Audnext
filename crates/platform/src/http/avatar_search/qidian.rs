//! Yuewen's public mobile catalog and Xiaoxiang publish the same central
//! book IDs. Match only actual search results, never recommendations or
//! title hits. Book jackets and reader profile pictures are not portraits.
use super::*;

const ORIGINAL: &str = "ccstatic-1252317822.file.myqcloud.com";
const FACE: &str = "facepic.qidian.com";
const LEGACY: &str = "images.xxsy.net";

#[derive(Debug, PartialEq)]
enum Target<'a> {
    Name(&'a str),
    Author(u64),
    Book(u64),
    CentralBook(u64),
    LegacyAuthor(u64),
    Writer(u64),
}

fn target(query: &str) -> Result<Target<'_>, Problem> {
    if !query.contains('/') {
        let name = person_name(query)?;
        if matches!(name, "." | "..") {
            return Err(INVALID);
        }
        return Ok(Target::Name(name));
    }
    let url = link(
        query,
        &[
            "www.qidian.com",
            "m.qidian.com",
            "book.qidian.com",
            "book.qq.com",
            "www.xxsy.net",
            "m.xxsy.net",
        ],
    )?;
    let path = url.path().trim_end_matches('/');
    let (kind, value) = path
        .strip_prefix('/')
        .and_then(|s| s.split_once('/'))
        .ok_or(INVALID)?;
    let numeric = |v: &str| number(v).ok_or(INVALID);
    match (url.host_str(), kind) {
        (Some("book.qq.com"), "book-writer") => Ok(Target::Writer(numeric(value)?)),
        (Some("m.qidian.com" | "www.qidian.com"), "author") => Ok(Target::Author(numeric(value)?)),
        (Some("m.qidian.com" | "www.qidian.com"), "book") | (Some("book.qidian.com"), "info") => {
            Ok(Target::Book(numeric(value)?))
        }
        (Some("www.xxsy.net" | "m.xxsy.net"), "book") => Ok(Target::CentralBook(numeric(value)?)),
        (Some("www.xxsy.net" | "m.xxsy.net"), "authorcenter") => Ok(Target::LegacyAuthor(numeric(
            value.strip_suffix(".html").ok_or(INVALID)?,
        )?)),
        _ => Err(INVALID),
    }
}

// Limit scoped previews to the exact path shapes used for dedicated
// author pictures. No URL from a link, page redirect or arbitrary user
// field is forwarded to the image client.
pub(super) fn photo(url: &Url) -> bool {
    if url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    match url.host_str() {
        Some(ORIGINAL) => {
            let Some((date, file)) = url
                .path()
                .strip_prefix("/portraitimg/")
                .and_then(|s| s.split_once('/'))
            else {
                return false;
            };
            let Some((name, ext)) = file.rsplit_once('.') else {
                return false;
            };
            date.len() == 10
                && date.bytes().enumerate().all(|(i, c)| {
                    if matches!(i, 4 | 7) {
                        c == b'-'
                    } else {
                        c.is_ascii_digit()
                    }
                })
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                && matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "jpg" | "jpeg" | "png" | "webp"
                )
        }
        Some(FACE) => url
            .path()
            .strip_prefix("/qd_face/349573/a")
            .and_then(|s| s.strip_suffix("/0"))
            .and_then(number)
            .is_some(),
        Some(LEGACY) => url
            .path()
            .trim_start_matches('/')
            .strip_prefix("authorface/ywcustom/")
            .and_then(|s| s.strip_suffix(".jpg"))
            .and_then(number)
            .is_some(),
        _ => false,
    }
}

fn portrait(src: &str, host: &str) -> Option<String> {
    let url = image(src, &[host])?;
    photo(&Url::parse(&url).ok()?).then_some(url)
}

fn page_data(html: &str, expected: &str) -> Result<Value, Problem> {
    let script = between(
        html,
        r#"<script id="vite-plugin-ssr_pageContext" type="application/json">"#,
        "</script>",
    )
    .ok_or(UNAVAILABLE)?;
    let mut doc: Value = serde_json::from_str(script).map_err(|_| UNAVAILABLE)?;
    let context = doc.get_mut("pageContext").ok_or(UNAVAILABLE)?;
    if field(&context["_pageId"]) != Some(expected) {
        return Err(UNAVAILABLE);
    }
    let data = context
        .pointer_mut("/pageProps/pageData")
        .filter(|d| d.is_object())
        .ok_or(UNAVAILABLE)?;
    Ok(data.take())
}

struct Work {
    name: String,
    title: String,
    central: Option<u64>,
    author: AuthorId,
    local: bool,
}

// The mobile site and the central catalog use distinct author ID spaces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthorId {
    Qidian(u64),
    Central(u64),
    Unlinked,
}

fn matches_name(name: &str, expected: &str) -> bool {
    people::same_name(name, expected, Role::Author)
}

fn search_result(html: &str, query: &str, works: &Works) -> Result<Option<Work>, Problem> {
    let data = page_data(html, "/pages/search/index")?;
    let list = &data["cardList"];
    // A publisher entry may have a central book ID but no linked author
    // account. Keep it for matching. Never jump to a different person
    // with the same name just because their profile has a picture.
    let mut matches = list
        .as_array()
        .ok_or(UNAVAILABLE)?
        .iter()
        .filter_map(|row| {
            let name = field(&row["author"])?;
            if !matches_name(query, name) {
                return None;
            }
            let title = field(&row["title"])?;
            let author = match id(&row["centerAuthorId"]) {
                Some(id) => AuthorId::Central(id),
                None => AuthorId::Unlinked,
            };
            let central = id(&row["cbid"]);
            if central.is_none() && author == AuthorId::Unlinked {
                return None;
            }
            Some(Work {
                name: name.to_owned(),
                title: title.to_owned(),
                central,
                author,
                local: works.contains(title),
            })
        });
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    let mut ambiguous = false;
    if first.local {
        return Ok(Some(first));
    }
    for item in matches {
        if item.local {
            return Ok(Some(item));
        }
        if item.author != first.author {
            ambiguous = true;
        }
    }
    Ok((!ambiguous).then_some(first))
}

fn candidate(name: &str, detail: String, image_url: String, source_url: String) -> Candidate {
    Candidate {
        name: name.to_owned(),
        detail,
        image_url,
        source_url,
        credit_url: None,
        preview_id: None,
    }
}

fn book_page(html: &str, key: u64, expected: Option<&Work>) -> Result<Option<Candidate>, Problem> {
    let data = page_data(html, "/pages/book/index")?;
    let name = field(&data["author"]).ok_or(UNAVAILABLE)?;
    let title = field(&data["title"]).ok_or(UNAVAILABLE)?;
    if id(&data["cbid"]) != Some(key) {
        return Err(UNAVAILABLE);
    }
    if let Some(work) = expected {
        if !matches_name(name, &work.name) || work.central != Some(key) || work.title != title {
            return Ok(None);
        }
        if let AuthorId::Central(author_id) = work.author
            && id(&data["authorId"]) != Some(author_id)
        {
            return Ok(None);
        }
    }
    let Some(url) = field(&data["authorAvatar"]).and_then(|src| original(src, expected)) else {
        return Ok(None);
    };
    Ok(Some(candidate(
        name,
        if expected.is_some_and(|w| w.local) {
            format!("书名匹配 · 《{title}》")
        } else {
            format!("潇湘书院 · 《{title}》")
        },
        url,
        format!("https://www.xxsy.net/book/{key}"),
    )))
}

fn original(src: &str, work: Option<&Work>) -> Option<String> {
    if let Some(url) = portrait(src, ORIGINAL) {
        return Some(url);
    }
    let url = portrait(src, FACE)?;
    if let Some(Work {
        author: AuthorId::Qidian(key),
        ..
    }) = work
        && !url.ends_with(&format!("/a{key}/0"))
    {
        return None;
    }
    Some(url)
}

// The mobile thumbnail URL always returns an image, even when the writer
// uses the shared silhouette. Only use its numeric ID to locate the public
// original. QQ Reading explicitly distinguishes custom and default images.
fn author_page(
    html: &str,
    key: u64,
    work: Option<&Work>,
) -> Result<Option<(u64, String)>, Problem> {
    let data = page_data(html, "/src/pages/author/index")?;
    let author = &data["info"];
    if id(&author["cid"]) != Some(key) {
        return Err(UNAVAILABLE);
    }
    let name = field(&author["name"]).ok_or(UNAVAILABLE)?;
    if work.is_some_and(|w| !matches_name(name, &w.name)) {
        return Ok(None);
    }
    let Some(id) = field(&author["avatar"])
        .and_then(|s| s.strip_prefix("https://ccportrait.yuewen.com/apimg/349573/p_"))
        .and_then(|s| s.strip_suffix("/100"))
        .and_then(number)
    else {
        return Ok(None);
    };
    Ok(Some((id, name.to_owned())))
}

fn writer(
    html: &str,
    key: u64,
    expected: Option<&str>,
    work: Option<&Work>,
) -> Result<Option<Candidate>, Problem> {
    let route = format!(r#"routePath:"\u002Fbook-writer\u002F{key}""#);
    if !html.contains(&route) {
        return Err(UNAVAILABLE);
    }
    let profile =
        between(html, r#"class="book-writer__intro""#, "</section>").ok_or(UNAVAILABLE)?;
    let raw = between(profile, r#"<img src=""#, "\"").ok_or(UNAVAILABLE)?;
    if raw.contains("/avatar-default.") || raw.ends_with("/photo_default.png") {
        return Ok(None);
    }
    let label = between(profile, r#"class="book-writer__intro-det__name""#, "</p>")
        .and_then(|s| s.split_once('>'))
        .map(|(_, s)| s.trim())
        .ok_or(UNAVAILABLE)?;
    let name = quick_xml::escape::unescape(label).map_err(|_| UNAVAILABLE)?;
    if name.is_empty()
        || name.len() > 512
        || name.contains('<')
        || name.chars().any(char::is_control)
        || expected.is_some_and(|n| !matches_name(&name, n))
    {
        return Ok(None);
    }
    let Some(url) = original(raw, work) else {
        return Ok(None);
    };
    let detail = work.map_or_else(|| "QQ 阅读 · 作者主页".to_owned(), |w| w.label("QQ 阅读"));
    Ok(Some(candidate(
        &name,
        detail,
        url,
        format!("https://book.qq.com/book-writer/{key}"),
    )))
}

impl Work {
    fn label(&self, source: &str) -> String {
        if self.local {
            format!("书名匹配 · 《{}》", self.title)
        } else {
            format!("{source} · 《{}》", self.title)
        }
    }
}

fn qidian_book(html: &str, key: u64) -> Result<Work, Problem> {
    let data = page_data(html, "/src/pages/bookDetail/index")?;
    let book = &data["bookInfo"];
    if id(&book["bookId"]) != Some(key) {
        return Err(UNAVAILABLE);
    }
    Ok(Work {
        name: field(&book["authorName"]).ok_or(UNAVAILABLE)?.to_owned(),
        title: field(&book["bookName"]).ok_or(UNAVAILABLE)?.to_owned(),
        central: id(&book["cbid"]),
        author: id(&book["authorId"])
            .map(AuthorId::Qidian)
            .unwrap_or(AuthorId::Unlinked),
        local: false,
    })
}

fn legacy_author(html: &str, key: u64) -> Result<Option<Candidate>, Problem> {
    let profile = between(html, r#"<dl class="avatar-head">"#, "</dl>").ok_or(UNAVAILABLE)?;
    let tag = between(profile, r#"<img class="avatar" "#, ">").ok_or(UNAVAILABLE)?;
    let name = between(tag, r#"alt=""#, "\"").ok_or(UNAVAILABLE)?;
    let Some(src) = between(tag, r#"src=""#, "\"").and_then(|s| portrait(s, LEGACY)) else {
        return Ok(None);
    };
    if name.is_empty()
        || name.chars().any(char::is_control)
        || name.len() > 512
        || !src.ends_with(&format!("/authorface/ywcustom/{key}.jpg"))
    {
        return Ok(None);
    }
    Ok(Some(candidate(
        name,
        "潇湘书院 · 作者主页".to_owned(),
        src,
        format!("https://www.xxsy.net/authorcenter/{key}.html"),
    )))
}

async fn document(url: &str) -> Result<Option<String>, Problem> {
    let response = public_get(url, &[]).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    String::from_utf8(body(response, 2 * 1024 * 1024).await?)
        .map(Some)
        .map_err(|_| UNAVAILABLE)
}

async fn get_writer(
    key: u64,
    expected: Option<&str>,
    work: Option<&Work>,
) -> Result<Option<Candidate>, Problem> {
    let Some(page) = document(&format!("https://book.qq.com/book-writer/{key}")).await? else {
        return Ok(None);
    };
    writer(&page, key, expected, work)
}

async fn get_author(key: u64, work: Option<&Work>) -> Result<Option<Candidate>, Problem> {
    let Some(page) = document(&format!("https://m.qidian.com/author/{key}/")).await? else {
        return Ok(None);
    };
    let Some((writer, name)) = author_page(&page, key, work)? else {
        return Ok(None);
    };
    get_writer(writer, Some(&name), work).await
}

async fn get_book(key: u64, work: Option<&Work>) -> Result<Option<Candidate>, Problem> {
    let Some(page) = document(&format!("https://www.xxsy.net/book/{key}")).await? else {
        return Ok(None);
    };
    book_page(&page, key, work)
}

async fn resolve(work: Work) -> Result<Option<Candidate>, Problem> {
    // A verified record with no custom portrait is conclusive. Only try
    // the associated writer page if the book record was not available.
    let mut miss = Ok(None);
    if let Some(key) = work.central {
        match document(&format!("https://www.xxsy.net/book/{key}")).await {
            Ok(Some(page)) => match book_page(&page, key, Some(&work)) {
                Ok(found) => return Ok(found),
                Err(e) => miss = Err(e),
            },
            Ok(None) => {}
            Err(e @ Problem::Domain(_, "AVATAR_SOURCE_PAUSED", _)) => return Err(e),
            Err(e) => miss = Err(e),
        }
    }
    let alternate = match work.author {
        AuthorId::Qidian(key) => get_author(key, Some(&work)).await?,
        AuthorId::Central(key) => get_writer(key, Some(&work.name), Some(&work)).await?,
        AuthorId::Unlinked => None,
    };
    if alternate.is_some() {
        Ok(alternate)
    } else {
        miss
    }
}

// The public catalog supplies both the byline and the central book ID.
// Only explicit author or book links use the Qidian mobile site. Do not
// send a name to its interactive search or retry a rejected search there.
fn search_url(name: &str) -> Result<Url, Problem> {
    let mut url = Url::parse("https://www.xxsy.net/search/").map_err(|_| UNAVAILABLE)?;
    url.path_segments_mut()
        .map_err(|_| INVALID)?
        .pop_if_empty()
        .push(name);
    Ok(url)
}

async fn by_name(name: &str, works: &Works) -> Result<Option<Work>, Problem> {
    let url = search_url(name)?;
    let Some(page) = document(url.as_str()).await? else {
        return Ok(None);
    };
    search_result(&page, name, works)
}

pub(super) async fn lookup(
    query: &str,
    works: &Works,
    matched_title: &mut Option<String>,
) -> Result<Vec<Candidate>, Problem> {
    let result = match target(query)? {
        Target::Name(name) => {
            let Some(work) = by_name(name, works).await? else {
                return Ok(Vec::new());
            };
            let title = work.local.then(|| work.title.clone());
            let item = resolve(work).await?;
            if item.is_none() {
                // Only a public title from the result can be displayed.
                // Never echo a private catalog title or count this as a hit.
                *matched_title = title;
            }
            item
        }
        Target::Writer(key) => get_writer(key, None, None).await?,
        Target::Author(key) => get_author(key, None).await?,
        Target::CentralBook(key) => get_book(key, None).await?,
        Target::Book(key) => {
            let document = html(&format!("https://m.qidian.com/book/{key}/")).await?;
            resolve(qidian_book(&document, key)?).await?
        }
        Target::LegacyAuthor(key) => {
            let document = html(&format!("https://www.xxsy.net/authorcenter/{key}.html")).await?;
            legacy_author(&document, key)?
        }
    };
    Ok(result.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(kind: &str, data: Value) -> String {
        let doc = json!({"pageContext":{"_pageId":kind,"pageProps":{"pageData":data}}});
        format!(
            r#"<script id="vite-plugin-ssr_pageContext" type="application/json">{doc}</script>"#
        )
    }

    #[test]
    fn credit_is_stricter_than_a_search_result_and_uses_only_local_titles() {
        let url = search_url("青灯").unwrap();
        assert_eq!(url.host_str(), Some("www.xxsy.net"));
        assert!(url.path().starts_with("/search/"));
        assert!(url.query().is_none());
        let search = page(
            "/pages/search/index",
            json!({"cardList":[
                {"title":"青灯","author":"他人","centerAuthorId":1,"cbid":"111"},
                {"title":"桥上的灯","author":"青灯","centerAuthorId":2,"cbid":"222"},
                {"title":"故乡的风","author":"青灯","centerAuthorId":0,"cbid":"333"}
            ]}),
        );
        assert!(
            search_result(&search, "青灯", &Works::default())
                .unwrap()
                .is_none()
        );
        let work = search_result(
            &search,
            "青灯",
            &Works::new(vec!["【完结】故乡的风丨有声剧".into()]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(work.central, Some(333));
        assert!(matches!(work.author, AuthorId::Unlinked) && work.local);
        assert!(
            search_result(&search, "另一位", &Works::default())
                .unwrap()
                .is_none()
        );
        assert!(
            search_result(&page("/nonmatching", json!({})), "青灯", &Works::default()).is_err()
        );
        let unrelated = page(
            "/pages/search/index",
            json!({"cardList":[],
            "ranks":[{"bookList":[{"title":"故乡的风","author":"青灯","centerAuthorId":"7","cbid":"333"}]}]}),
        );
        assert!(
            search_result(&unrelated, "青灯", &Works::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn book_checks_title_byline_and_ids_and_rejects_default_images() {
        let assigned = page(
            "/pages/search/index",
            json!({"cardList":[{"author":"明月","title":"小城记事","centerAuthorId":"61","cbid":"42"}]}),
        );
        let work = search_result(
            &assigned,
            "明月",
            &Works::new(vec!["小城记事（广播剧）".into()]),
        )
        .unwrap()
        .unwrap();
        let source =
            "https://ccstatic-1252317822.file.myqcloud.com/portraitimg/2022-11-22/38abC.jpg";
        let book = page(
            "/pages/book/index",
            json!({"author":"明月","title":"小城记事","authorId":"61","cbid":"42","authorAvatar":source}),
        );
        let item = book_page(&book, 42, Some(&work)).unwrap().unwrap();
        assert_eq!(item.image_url, source);
        assert_eq!(item.detail, "书名匹配 · 《小城记事》");
        assert!(book_page(&book, 43, Some(&work)).is_err());
        for changed in [
            book.replace("61","71"),
            book.replace("明月","小明月"),
            book.replace("小城记事","同名作品"),
            book.replace(source,"https://ccstatic-1252317822.file.myqcloud.com/writer/p1/contentv2/photo_default.png"),
            book.replace(source,"https://ccportrait.yuewen.com/apimg/349573/p_42/100"),
            book.replace("portraitimg","bookcover"),
            book.replace("myqcloud.com","myqcloud.com.example.org")
        ] {
            assert!(book_page(&changed,42,Some(&work)).unwrap().is_none());
        }
        for wrong in ["", "[]", "false", "null", r#"{"pageContext":null}"#] {
            let malformed = format!(
                r#"<script id="vite-plugin-ssr_pageContext" type="application/json">{wrong}</script>"#
            );
            assert!(book_page(&malformed, 42, None).is_err());
        }
    }

    #[test]
    fn mobile_avatar_is_never_itself_a_photo_and_writer_is_revalidated() {
        let doc = page(
            "/src/pages/author/index",
            json!({"info":{"cid":22,"name":"小雨","avatar":"https://ccportrait.yuewen.com/apimg/349573/p_55/100"}}),
        );
        assert_eq!(
            author_page(&doc, 22, None).unwrap(),
            Some((55, "小雨".into()))
        );
        assert!(author_page(&doc, 23, None).is_err());
        assert!(
            author_page(&doc.replace("yuewen.com", "yuewen.com.invalid"), 22, None)
                .unwrap()
                .is_none()
        );
        let qq = r#"<div class="book-writer__intro" data-v-01><img src="https://facepic.qidian.com/qd_face/349573/a22/0" alt class="book-writer__intro-avatar"><section><p class="book-writer__intro-det__name" data-v-01>小雨</p></section></div><script>routePath:"\u002Fbook-writer\u002F55"</script>"#;
        assert!(writer(qq, 55, Some("小雨"), None).unwrap().is_some());
        assert!(writer(qq, 56, None, None).is_err());
        let blank=qq.replace("https://facepic.qidian.com/qd_face/349573/a22/0","//qqreader-site-1252317822.file.myqcloud.com/qq-pc/static/img/avatar-default.abc.png").replace("intro-det__name","unavailable");
        assert!(writer(&blank, 55, None, None).unwrap().is_none());
        assert!(writer(qq, 55, Some("大雨"), None).unwrap().is_none());
        assert!(
            writer(&qq.replace("qd_face", "qd_book"), 55, None, None)
                .unwrap()
                .is_none()
        );
        let xx = r#"<dl class="avatar-head"><dt><img class="avatar" src="//images.xxsy.net//authorface/ywcustom/18.jpg" alt="小雨"></dt></dl>"#;
        assert!(legacy_author(xx, 18).unwrap().is_some());
        assert!(legacy_author(xx, 19).unwrap().is_none());
    }

    #[test]
    fn route_extracts_only_a_sanctioned_public_id() {
        for (value, expected) in [
            (
                "https://www.qidian.com/author/32/?share=1",
                Target::Author(32),
            ),
            ("https://m.qidian.com/book/53/", Target::Book(53)),
            ("https://book.qidian.com/info/57", Target::Book(57)),
            ("https://www.xxsy.net/book/55", Target::CentralBook(55)),
            (
                "https://www.xxsy.net/authorcenter/8.html",
                Target::LegacyAuthor(8),
            ),
            ("https://book.qq.com/book-writer/99", Target::Writer(99)),
        ] {
            assert_eq!(target(value).unwrap(), expected);
        }
        for invalid in [
            "..",
            "https://book.qq.com/book-writer/42/other",
            "https://www.qidian.com/author/-1",
            "https://www.qidian.com@unrelated.invalid/book/55",
            "https://m.xxsy.net/book/55%2Fx",
        ] {
            assert!(target(invalid).is_err());
        }
    }
}
