//! A public publisher feature with a fixed, historic roster. Match names
//! against its signed author panels, not book covers or decorative graphics.
use super::*;

const PAGE: &str = "https://acts.qidian.com/2020/857269865/index.html";
static PANELS: Featured<String> = Featured::new(PAGE, panels);

fn panels(html: &str) -> Rows<String> {
    html.split(r#"class="ai-author-five-msg">"#)
        .skip(1)
        .filter_map(|block| {
            let (_, pic) = block.split_once(r#"class="ai-author-five-pic"><img src=""#)?;
            let (raw, rest) = pic.split_once('"')?;
            let title = rest
                .split_once(r#"<h4 class="ai-author-five-name">"#)?
                .1
                .split_once("</h4>")?
                .0;
            let (name, credit) = title.split_once('｜')?;
            let name = name.trim();
            if name.is_empty() || name.len() > 512 || name.contains('<') || !credit.contains("作家")
            {
                return None;
            }
            let url = image(raw, &["qidian.qpic.cn"])?;
            if !photo(&Url::parse(&url).ok()?) {
                return None;
            }
            Some((name.to_owned(), url))
        })
        .collect()
}

pub(super) fn photo(url: &Url) -> bool {
    url.path()
        .strip_prefix("/qidian_common/349573/")
        .and_then(|s| s.strip_suffix("/0"))
        .is_some_and(|hash| hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) async fn lookup(name: &str) -> Result<Vec<Candidate>, Problem> {
    let Some((name, image_url)) = PANELS.find(name).await? else {
        return Ok(Vec::new());
    };
    Ok(vec![Candidate {
        name,
        image_url,
        source_url: PAGE.to_owned(),
        detail: "阅文集团 · 2020 年作家专题".to_owned(),
        preview_id: None,
        credit_url: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn associate_only_a_signed_writers_photo() {
        let panel = r#"<div class="ai-author-five-msg"><div class="ai-author-five-pic"><img src="//qidian.qpic.cn/qidian_common/349573/0123456789abcdef0123456789abcdef/0"></div><i style="background-image:url(icon)"></i><h4 class="ai-author-five-name">海风｜平台作家</h4></div>"#;
        let entries = panels(&format!(
            "{}{}",
            panel.replace("海风｜平台作家", "画报｜作品"),
            panel
        ));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "海风");
        assert!(panels(&panel.replace("qidian_common", "unrelated")).is_empty());
        assert!(panels(&panel.replace("qidian.qpic.cn", "other.invalid")).is_empty());
    }
}
