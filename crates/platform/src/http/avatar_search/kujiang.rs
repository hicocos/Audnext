//! The homepage has a small, explicitly credited author section. Its
//! portraits are larger than the inline author photo on a book page.
use super::*;

const INDEX: &str = "https://www.kujiang.com/index";
const HOST: &str = "bs.kjcdn.com";
static AUTHORS: Featured<(String, String)> = Featured::new(INDEX, authors);

pub(super) fn photo(url: &Url) -> bool {
    if url.host_str() != Some(HOST) || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    let Some(file) = url
        .path()
        .strip_prefix("/i/pubrs/8c/8c/")
        .or_else(|| url.path().strip_prefix("/i/pubrs/2s/2s/"))
    else {
        return false;
    };
    let Some((name, ext)) = file.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphanumeric())
        && !matches!(name, "default" | "avatar")
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

fn portrait(raw: &str) -> Option<String> {
    let url = image(raw, &[HOST])?;
    photo(&Url::parse(&url).ok()?).then_some(url)
}

fn authors(page: &str) -> Rows<(String, String)> {
    page.split(r#"class="author-item">"#)
        .skip(1)
        .filter_map(|block| {
            let panel = between(block, r#"class="top">"#, r#"class="bottom">"#)?;
            let name = between(panel, r#"<span class="author-name">"#, "</span>")?;
            let work = between(panel, r#"<span class="works">"#, "</span>")?;
            if [name, work].iter().any(|s| {
                s.is_empty() || s.len() > 512 || s.contains('<') || s.chars().any(char::is_control)
            }) {
                return None;
            }
            let url = portrait(between(panel, r#"<img src=""#, "\"")?)?;
            Some((name.to_owned(), (work.to_owned(), url)))
        })
        .collect()
}

fn from_book(page: &str, source_url: String) -> Result<Option<Candidate>, Problem> {
    let (name, title) = book_credit(page)?;
    let Some(tag) = between(page, r#"<img class="author_cover""#, ">") else {
        return Ok(None);
    };
    if between(tag, r#"alt=""#, "\"") != Some(name.as_str()) {
        return Ok(None);
    }
    let Some(image_url) = between(tag, r#"src=""#, "\"").and_then(portrait) else {
        return Ok(None);
    };
    Ok(Some(Candidate {
        name,
        detail: format!("《{title}》"),
        image_url,
        source_url,
        credit_url: None,
        preview_id: None,
    }))
}

pub(super) async fn lookup(query: &str) -> Result<Vec<Candidate>, Problem> {
    let row = if query.contains('/') {
        let url = link(query, &["www.kujiang.com", "m.kujiang.com"])?;
        let id = url
            .path()
            .trim_end_matches('/')
            .strip_prefix("/book/")
            .and_then(number)
            .ok_or(INVALID)?;
        let page = format!("https://www.kujiang.com/book/{id}");
        from_book(&html(&page).await?, page)?
    } else {
        AUTHORS
            .find(person_name(query)?)
            .await?
            .map(|(name, (detail, image_url))| Candidate {
                name,
                detail,
                image_url,
                source_url: INDEX.to_owned(),
                preview_id: None,
                credit_url: None,
            })
    };
    Ok(row.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_credited_portraits_from_book_covers_and_browsing_history() {
        let card = r#"<div class="author-item"><div class="top">
            <img src="https://bs.kjcdn.com/i/pubrs/8c/8c/a7.jpg">
            <span class="author-name">白鹿</span><span class="works">代表作 《烟雨》</span>
            </div><div class="bottom">author</div></div>"#;
        assert_eq!(authors(card)[0].0, "白鹿");
        assert!(authors(&card.replace("pubrs", "pubwmrs")).is_empty());
        assert!(authors(&card.replace("kjcdn.com", "kjcdn.com.invalid")).is_empty());
        let book = r#"<meta property="og:novel:author" content="白鹿"/><meta property="og:novel:book_name" content="烟雨"/><img class="author_cover" src="https://bs.kjcdn.com/i/pubrs/2s/2s/blue22.png" alt="白鹿"/>"#;
        assert_eq!(
            from_book(book, String::new()).unwrap().unwrap().detail,
            "《烟雨》"
        );
        for other in [
            book.replace("author_cover", "book_cover"),
            book.replace("alt=\"白鹿\"", "alt=\"青山\""),
            book.replace("blue22.png", "default.png"),
            book.replace("2s/2s", "8x/9x"),
        ] {
            assert!(from_book(&other, String::new()).unwrap().is_none());
        }
    }
}
