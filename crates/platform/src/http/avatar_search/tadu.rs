//! Resolve the public featured-book list to a writer profile. Only the
//! dedicated author photo is eligible. Never use the book cover.
use super::*;

#[derive(Debug, PartialEq)]
enum Target<'a> {
    Name(&'a str),
    Author(u64),
    Book(u64),
}

fn target(query: &str) -> Result<Target<'_>, Problem> {
    if !query.contains('/') {
        return Ok(Target::Name(person_name(query)?));
    }
    let url = link(query, &["m.tadu.com", "www.tadu.com"])?;
    let path = url.path().trim_end_matches('/');
    if let Some(value) = path.strip_prefix("/space/author/") {
        return number(value).map(Target::Author).ok_or(INVALID);
    }
    let value = path.strip_prefix("/book/").ok_or(INVALID)?;
    number(value).map(Target::Book).ok_or(INVALID)
}

static INDEX: Featured<u64> = Featured::new("https://www.tadu.com/", featured);

fn featured(text: &str) -> Rows<u64> {
    text.split(r#"<a href="/book/"#)
        .skip(1)
        .filter_map(|item| {
            let (raw, rest) = item.split_once('"')?;
            let body = rest.split_once("</a>")?.0;
            let name = between(body, r#"<div class="author">"#, "</div>")?;
            if name.len() > 512 || name.contains('<') {
                return None;
            }
            Some((
                quick_xml::escape::unescape(name).ok()?.to_lowercase(),
                number(raw)?,
            ))
        })
        .collect()
}

fn credit(text: &str) -> Result<(u64, &str), Problem> {
    let (uid, name) = between(
        text,
        r#"<div class="bookauthor"><a href="/space/author/"#,
        "</a>",
    )
    .and_then(|v| v.split_once(r#"">"#))
    .ok_or(UNAVAILABLE)?;
    Ok((number(uid).ok_or(UNAVAILABLE)?, name.trim()))
}

fn portrait(text: &str, uid: u64, expected: Option<&str>) -> Result<Vec<Candidate>, Problem> {
    let profile = between(text, r#"class="home_Avatar""#, "</section>").ok_or(UNAVAILABLE)?;
    let name = between(profile, "<p>", "</p>").ok_or(UNAVAILABLE)?;
    if name.is_empty()
        || name.contains('<')
        || name.len() > 512
        || expected.is_some_and(|v| !name.eq_ignore_ascii_case(v))
    {
        return Ok(Vec::new());
    }
    let Some(src) = between(profile, r#"data-src=""#, "\"") else {
        return Ok(Vec::new());
    };
    if !src.contains("/photo/") {
        return Ok(Vec::new());
    }
    let url = image(
        src,
        &[
            "media1.tadu.com",
            "media2.tadu.com",
            "media3.tadu.com",
            "media4.tadu.com",
            "media5.tadu.com",
            "media6.tadu.com",
            "media7.tadu.com",
            "media8.tadu.com",
            "media9.tadu.com",
        ],
    )
    .ok_or(UNAVAILABLE)?;
    Ok(vec![Candidate {
        name: quick_xml::escape::unescape(name)
            .map_err(|_| UNAVAILABLE)?
            .into_owned(),
        detail: "作家主页头像".into(),
        image_url: url,
        source_url: format!("https://m.tadu.com/space/author/{uid}"),
        credit_url: None,
        preview_id: None,
    }])
}

pub(super) async fn lookup(query: &str) -> Result<Vec<Candidate>, Problem> {
    let target = target(query)?;
    let (uid, expected) = if let Target::Author(uid) = target {
        (uid, None)
    } else {
        let book = match target {
            Target::Name(name) => {
                let Some((_, book)) = INDEX.find(name).await? else {
                    return Ok(Vec::new());
                };
                book
            }
            Target::Book(book) => book,
            Target::Author(_) => unreachable!(),
        };
        let data = html(&format!("https://m.tadu.com/book/{book}")).await?;
        let (uid, author) = credit(&data)?;
        if matches!(target,Target::Name(name) if !name.eq_ignore_ascii_case(author)) {
            return Ok(Vec::new());
        }
        (uid, Some(author.to_owned()))
    };
    let text = html(&format!("https://m.tadu.com/space/author/{uid}")).await?;
    portrait(&text, uid, expected.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_credits_and_profile_only() {
        let home =
            r#"<a href="/book/30">山月</a><a href="/book/31"><div class="author">山月</div></a>"#;
        assert_eq!(featured(home), vec![("山月".into(), 31)]);
        assert_eq!(
            target("https://www.tadu.com/book/31?tracking=off").unwrap(),
            Target::Book(31)
        );
        assert_eq!(
            target("https://m.tadu.com/space/author/71").unwrap(),
            Target::Author(71)
        );
        assert!(target("https://m.tadu.com/book/31/3").is_err());
        assert!(target("https://others.invalid/book/31").is_err());
        let book = r#"<div class="bookauthor"><a href="/space/author/71">山月</a></div>"#;
        assert_eq!(credit(book).unwrap(), (71, "山月"));
        let page = r#"<a class="home_Avatar"><img src="default" data-src="https://media3.tadu.com//photo/123/face.jpeg" /></a><p>山月</p></section><img data-src="https://media3.tadu.com/cover/book.png">"#;
        let result = portrait(page, 71, Some("山月")).unwrap();
        assert!(result[0].image_url.ends_with("face.jpeg"));
        assert!(portrait(page, 71, Some("其他")).unwrap().is_empty());
        assert!(
            portrait(&page.replace("/photo/", "/defaults/"), 71, None)
                .unwrap()
                .is_empty()
        );
        assert!(portrait(&page.replace("media3.tadu.com", "other.invalid"), 71, None).is_err());
    }
}
