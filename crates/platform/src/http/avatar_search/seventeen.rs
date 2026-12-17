//! 17K's home page and public charts link to writers. Do not use book
//! titles as names or search a private account directory.
use super::*;

static AUTHORS: Featured<u64> = Featured::new("https://www.17k.com/", authors);

static SHELF: Featured<u64> = Featured::new(
    "https://www.17k.com/top/refactor/top100/10_bookshelf/10_bookshelf_top_100_pc.html",
    authors,
);
static COMPLETED: Featured<u64> = Featured::new(
    "https://www.17k.com/top/refactor/top100/13_completedbookclick/13_completedbookclick_top_100_pc.html",
    authors,
);
static RECOMMENDED: Featured<u64> = Featured::new(
    "https://www.17k.com/top/refactor/top100/14_recommend/14_recommend_top_100_pc.html",
    authors,
);

fn authors(html: &str) -> Vec<(String, u64)> {
    html.split(r#"href="//user.17k.com/see/www/"#)
        .skip(1)
        .filter_map(|s| {
            let (raw, tail) = s.split_once('"')?;
            let raw = raw
                .strip_prefix("?userId=")
                .or_else(|| raw.strip_suffix(".html"))?;
            let (_, label) = tail.split_once('>')?;
            let name = label.split_once("</a>")?.0.trim();
            if name.is_empty() || name.len() > 512 || name.contains('<') {
                return None;
            }
            Some((name.to_owned(), number(raw)?))
        })
        .collect()
}

fn user_id(query: &str) -> Result<u64, Problem> {
    if let Some(uid) = number(query) {
        return Ok(uid);
    }
    let url = link(query, &["user.17k.com"])?;
    let path = url.path().trim_end_matches('/');
    if path == "/see/www" {
        return url
            .query_pairs()
            .find(|(k, _)| k == "userId")
            .and_then(|(_, n)| number(&n))
            .ok_or(INVALID);
    }
    let part = path
        .strip_prefix("/see/h5/")
        .or_else(|| path.strip_prefix("/see/www/"))
        .and_then(|s| s.strip_suffix(".html"))
        .ok_or(INVALID)?;
    number(part).ok_or(INVALID)
}

async fn by_name(name: &str) -> Result<Option<(String, u64)>, Problem> {
    // A cold or temporarily unavailable chart must not mask an available
    // profile from another list. All four lists are shared for an hour.
    let find = async |index: &Featured<u64>| {
        timeout(Duration::from_secs(5), index.find(name))
            .await
            .unwrap_or(Err(SOURCE_TIMEOUT))
    };
    let (home, shelf, completed, recommended) = tokio::join!(
        find(&AUTHORS),
        find(&SHELF),
        find(&COMPLETED),
        find(&RECOMMENDED)
    );
    let mut empty = Ok(None);
    for result in [home, shelf, completed, recommended] {
        match result {
            Ok(Some(hit)) => return Ok(Some(hit)),
            Ok(None) => {}
            Err(problem) => empty = Err(problem),
        }
    }
    empty
}

pub(super) async fn lookup(query: &str) -> Result<Vec<Candidate>, Problem> {
    let (uid, expected) = if query.contains('/') || number(query).is_some() {
        (user_id(query)?, None)
    } else {
        let Some((name, uid)) = by_name(person_name(query)?).await? else {
            return Ok(Vec::new());
        };
        (uid, Some(name))
    };
    let page = format!("https://user.17k.com/see/h5/{uid}.html");
    profile(&html(&page).await?, uid, expected.as_deref(), page)
}

fn profile(
    text: &str,
    uid: u64,
    expected: Option<&str>,
    page: String,
) -> Result<Vec<Candidate>, Problem> {
    let Some((_, icon)) = text.split_once(r#"<img class="icon" src=""#) else {
        return Ok(Vec::new());
    };
    let (src, tail) = icon.split_once('"').ok_or(UNAVAILABLE)?;
    let name = tail
        .split_once(r#"alt=""#)
        .and_then(|(_, t)| t.split_once('"'))
        .map(|(s, _)| s.trim())
        .ok_or(UNAVAILABLE)?;
    if name.is_empty()
        || name.len() > 512
        || expected.is_some_and(|n| !name.eq_ignore_ascii_case(n))
    {
        return Ok(Vec::new());
    }
    let mut url = Url::parse(&image(src, &["cdn.static.17k.com"]).ok_or(UNAVAILABLE)?)
        .map_err(|_| UNAVAILABLE)?;
    let Some((path, file)) = url.path().rsplit_once('/') else {
        return Ok(Vec::new());
    };
    if !path.starts_with("/user/avatar/")
        || !(file == format!("{uid}.jpg-88x88") || file == format!("{uid}.jpg"))
    {
        return Ok(Vec::new());
    }
    // Use the full profile image, retaining the cache revision.
    url.set_path(&format!("{path}/{uid}.jpg"));
    Ok(vec![Candidate {
        name: name.to_owned(),
        detail: "作家主页头像".into(),
        image_url: url.into(),
        source_url: page,
        credit_url: None,
        preview_id: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_accept_both_public_author_links_only() {
        let roster = authors(
            r#"<a href="//user.17k.com/see/www/78.html" title="山海">山海</a>
            <a href="//user.17k.com/see/www/?userId=19">江河</a>
            <a href="//user.17k.com/see/www/8.html/book">别人的书</a>
            <a href="//user.17k.com/see/www/17.html"><b>热榜</b></a>"#,
        );
        assert_eq!(roster, vec![("山海".into(), 78), ("江河".into(), 19)]);
    }

    #[test]
    fn only_accept_the_right_profile_image() {
        assert_eq!(
            authors(r#"<a href="//user.17k.com/see/www/?userId=17">海风</a>"#),
            [("海风".into(), 17)]
        );
        assert_eq!(
            user_id("https://user.17k.com/see/www/?userId=17&tracking=a").unwrap(),
            17
        );
        assert_eq!(user_id("https://user.17k.com/see/h5/17.html").unwrap(), 17);
        assert!(user_id("https://user.17k.com/other/17.html").is_err());
        let html = r#"<img class="icon" src="https://cdn.static.17k.com/user/avatar/aa/17.jpg-88x88?v=9" alt="海风">"#;
        let result = profile(html, 17, Some("海风"), "url".into()).unwrap();
        assert_eq!(
            result[0].image_url,
            "https://cdn.static.17k.com/user/avatar/aa/17.jpg?v=9"
        );
        assert!(profile(html, 18, None, "url".into()).unwrap().is_empty());
        assert!(
            profile(html, 17, Some("山月"), "url".into())
                .unwrap()
                .is_empty()
        );
    }
}
