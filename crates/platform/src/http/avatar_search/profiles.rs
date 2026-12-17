//! Profiles selected by an explicit link or ID. Neither of these providers
//! receives automatic name searches. Only the profile's own icon qualifies.
use super::*;

fn official_image(src: &str, hosts: &[&str], check: fn(&Url) -> bool) -> Option<String> {
    // These HTML attributes may contain either raw query delimiters or
    // escaped ampersands. Do not rewrite signed query values.
    let src = src.replace("&amp;", "&");
    let image_url = image(&src, hosts)?;
    check(&Url::parse(&image_url).ok()?).then_some(image_url)
}

fn qingting_id(query: &str) -> Result<String, Problem> {
    let url;
    let value = if query.contains('/') {
        url = link(
            query,
            &[
                "www.qtfm.cn",
                "m.qtfm.cn",
                "www.qingting.fm",
                "m.qingting.fm",
            ],
        )?;
        url.path()
            .trim_end_matches('/')
            .strip_prefix("/podcasters/")
            .ok_or(INVALID)?
    } else {
        query
    };
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    Ok(value.to_ascii_lowercase())
}

pub(super) fn radio_photo(url: &Url) -> bool {
    let path = url.path();
    (path.starts_with("/device/")
        || path.starts_with("/cms/podcaster/")
        || path.contains("/partner_"))
        && !path.contains("default")
        && [".jpg", ".jpeg", ".png", ".webp"]
            .iter()
            .any(|ext| path.ends_with(ext))
}

pub(super) async fn qingting(query: &str) -> Result<Vec<Candidate>, Problem> {
    let uid = qingting_id(query)?;
    let page = html(&format!("https://m.qtfm.cn/podcasters/{uid}/")).await?;
    radio_profile(&page, &uid)
}

fn radio_profile(page: &str, uid: &str) -> Result<Vec<Candidate>, Problem> {
    let block = between(
        page,
        r#"class="avatar-wrapper">"#,
        &format!(r#"<a id="podcaster-{uid}""#),
    )
    .ok_or(UNAVAILABLE)?;
    let label = between(block, r#"<h1 class="nickname">"#, "</h1>").ok_or(UNAVAILABLE)?;
    let Some((name, src)) = portrait(block, label) else {
        return Ok(vec![]);
    };
    let Some(image_url) = official_image(src, &["pic.qtfm.cn"], radio_photo) else {
        return Ok(vec![]);
    };
    Ok(vec![Candidate {
        name,
        detail: "蜻蜓 FM 主播主页".into(),
        image_url,
        source_url: format!("https://www.qtfm.cn/podcasters/{uid}/"),
        preview_id: None,
        credit_url: None,
    }])
}

fn portrait<'a>(html: &'a str, label: &str) -> Option<(String, &'a str)> {
    let image = between(html, r#"<img class="avatar" "#, ">")?;
    if label.is_empty()
        || label.len() > 512
        || label.contains('<')
        || label.chars().any(char::is_control)
        || between(image, r#"alt=""#, r#"""#)? != label
    {
        return None;
    }
    let name = quick_xml::escape::unescape(label).ok()?.into_owned();
    let src = between(image, r#"src=""#, r#"""#)?;
    Some((name, src))
}

fn weibo_id(query: &str) -> Result<u64, Problem> {
    if let Some(uid) = number(query) {
        return Ok(uid);
    }
    let url = link(
        query,
        &["weibo.com", "www.weibo.com", "m.weibo.cn", "www.sina.cn"],
    )?;
    let prefix = if url.host_str() == Some("www.sina.cn") {
        "/media/"
    } else {
        "/u/"
    };
    number(
        url.path()
            .trim_end_matches('/')
            .strip_prefix(prefix)
            .ok_or(INVALID)?,
    )
    .ok_or(INVALID)
}

const SINA_IMAGES: &[&str] = &[
    "tva1.sinaimg.cn",
    "tva2.sinaimg.cn",
    "tva3.sinaimg.cn",
    "tva4.sinaimg.cn",
    "tvax1.sinaimg.cn",
    "tvax2.sinaimg.cn",
    "tvax3.sinaimg.cn",
    "tvax4.sinaimg.cn",
];

pub(super) fn sina_host(host: &str) -> bool {
    SINA_IMAGES.contains(&host)
}

pub(super) fn sina_photo(url: &Url) -> bool {
    let Some((crop, file)) = url
        .path()
        .strip_prefix("/crop.")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    crop.split('.').count() == 5
        && crop
            .split('.')
            .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        && file
            .strip_suffix(".jpg")
            .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub(super) async fn weibo(query: &str) -> Result<Vec<Candidate>, Problem> {
    let uid = weibo_id(query)?;
    let url = format!("https://www.sina.cn/media/{uid}");
    let page = html(&url).await?;
    sina_profile(&page, url)
}

fn sina_profile(page: &str, url: String) -> Result<Vec<Candidate>, Problem> {
    let name = between(page, r#"<span class="name">"#, "</span>").ok_or(UNAVAILABLE)?;
    if between(page, "<title>", "的微博_新浪新闻</title>") != Some(name) {
        return Ok(vec![]);
    }
    let block = between(page, r#"<div class="avatar-wrap">"#, "</div>").ok_or(UNAVAILABLE)?;
    let Some((name, src)) = portrait(block, name) else {
        return Ok(vec![]);
    };
    // Keep the size and signature from the public page unchanged.
    let Some(image_url) = official_image(src, SINA_IMAGES, sina_photo) else {
        return Ok(vec![]);
    };
    Ok(vec![Candidate {
        name,
        detail: "微博账号 · 新浪公开资料".into(),
        image_url,
        source_url: url,
        preview_id: None,
        credit_url: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_profiles_only() {
        let uid = "12345678123456781234567812345678";
        assert_eq!(
            qingting_id(&format!("https://www.qtfm.cn/podcasters/{uid}/?id=2")).unwrap(),
            uid
        );
        assert!(qingting_id("abc").is_err());
        assert!(
            qingting_id("https://m.qtfm.cn/articles/12345678123456781234567812345678").is_err()
        );
        let html = format!(
            r#"<div class="avatar-wrapper"><img class="avatar" src="https://pic.qtfm.cn/device/ab/c.jpg" alt="山月"/></div><h1 class="nickname">山月</h1><a id="podcaster-{uid}">"#
        );
        let results = radio_profile(&html, uid).unwrap();
        assert_eq!(results[0].name, "山月");
        assert!(radio_profile(&html, "other").is_err());
        for bad in [
            html.replace("qtfm.cn", "qtfm.cn.invalid"),
            html.replace("device/ab", "images/default"),
            html.replace(">山月<", ">其他<"),
        ] {
            assert!(radio_profile(&bad, uid).unwrap().is_empty());
        }
    }

    #[test]
    fn same_public_icon_preserves_size_and_signed_parameters() {
        assert_eq!(weibo_id("https://weibo.com/u/123?share=xx").unwrap(), 123);
        assert_eq!(weibo_id("https://www.sina.cn/media/123").unwrap(), 123);
        assert!(weibo_id("https://weibo.com/123/post").is_err());
        assert!(weibo_id("https://www.sina.cn/u/123").is_err());
        let page = r#"<title>云舟的微博_新浪新闻</title><div class="avatar-wrap"><img class="avatar" src="https://tvax3.sinaimg.cn/crop.0.0.240.240.50/id.jpg?x=1&amp;y=2" alt="云舟" /></div><span class="name">云舟</span>"#;
        let images = sina_profile(page, "page".into()).unwrap();
        let raw = page.replace("&amp;", "&");
        let raw_image = sina_profile(&raw, "page".into()).unwrap();
        assert_eq!(raw_image[0].image_url, images[0].image_url);
        assert!(images[0].image_url.ends_with("240.50/id.jpg?x=1&y=2"));
        for bad in [
            page.replace("tvax3.", "img."),
            page.replace("云舟的微博", "山月的微博"),
            page.replace("crop.", "album."),
            page.replace("id.jpg", "extra/id.jpg"),
        ] {
            assert!(sina_profile(&bad, "page".into()).unwrap().is_empty());
        }
    }
}
