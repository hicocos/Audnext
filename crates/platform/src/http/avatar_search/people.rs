//! Public person records. A search hit alone is not an identity match.
//! Require an exact name/alias and the right profession for the catalog role.
use super::*;
use unicode_normalization::UnicodeNormalization;

fn normalized(name: &str) -> String {
    name.nfkc()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn actor_name(name: &str) -> &str {
    name.strip_prefix("cv")
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

pub(super) fn same_name(query: &str, candidate: &str, role: Role) -> bool {
    let a = normalized(query);
    let b = normalized(candidate);
    a == b || (role == Role::Narrator && actor_name(&a) == actor_name(&b))
}

pub(super) async fn bangumi(query: &str, role: Role) -> Result<Vec<Candidate>, Problem> {
    if query.contains('/') {
        let url = link(query, &["bgm.tv", "bangumi.tv", "chii.in"])?;
        let key = number(
            url.path()
                .trim_end_matches('/')
                .strip_prefix("/person/")
                .ok_or(INVALID)?,
        )
        .ok_or(INVALID)?;
        let data = json(&format!("https://api.bgm.tv/v0/persons/{key}"), &[]).await?;
        if id(&data["id"]) != Some(key) {
            return Err(UNAVAILABLE);
        }
        return Ok(bgm_person(&data, None, role).into_iter().collect());
    }
    let query = person_name(query)?;
    // This endpoint is a read-only search, although it uses POST.
    // Leave time for one retry when the first connection stalls before
    // headers. Never repeat a received HTTP response (including 429).
    let client = HTTP.as_ref().map_err(|_| UNAVAILABLE)?;
    let payload = serde_json::json!({"keyword":query}).to_string();
    let send = || {
        client
            .post("https://api.bgm.tv/v0/search/persons?limit=8")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(payload.clone())
            .send()
    };
    let req = send_with_retry(Duration::from_secs(5), send).await?;
    let value: Value =
        serde_json::from_slice(&body(req, 512 * 1024).await?).map_err(|_| UNAVAILABLE)?;
    let people = value["data"].as_array().ok_or(UNAVAILABLE)?;
    Ok(people
        .iter()
        .filter_map(|person| bgm_person(person, Some(query), role))
        .take(4)
        .collect())
}

fn alias_matches(person: &Value, query: &str, role: Role) -> bool {
    person["infobox"].as_array().is_some_and(|infos| {
        infos.iter().any(|entry| {
            if !matches!(field(&entry["key"]), Some("别名" | "简体中文名" | "中文名")) {
                return false;
            }
            let value = &entry["value"];
            field(value).is_some_and(|s| same_name(query, s, role))
                || value.as_array().is_some_and(|names| {
                    names
                        .iter()
                        .any(|n| field(&n["v"]).is_some_and(|s| same_name(query, s, role)))
                })
        })
    })
}

fn bgm_person(person: &Value, query: Option<&str>, role: Role) -> Option<Candidate> {
    let name = field(&person["name"])?;
    let uid = id(&person["id"])?;
    let jobs = person["career"].as_array()?;
    let accepted = jobs.iter().any(|j| match role {
        Role::Author => matches!(j.as_str(), Some("writer" | "mangaka")),
        Role::Narrator => matches!(j.as_str(), Some("seiyu" | "actor")),
    });
    if !accepted {
        return None;
    }
    let job = match role {
        Role::Author => "作者",
        Role::Narrator => "配音 / 演员",
    };
    let detail = if let Some(q) = query
        && !same_name(q, name, role)
    {
        if !alias_matches(person, q, role) {
            return None;
        }
        format!("{job} · 别名匹配「{q}」")
    } else {
        format!("{job} · ID {uid}")
    };
    let image_url = ["large", "medium", "small"].into_iter().find_map(|size| {
        let url = image(field(&person["images"][size])?, &["lain.bgm.tv"])?;
        let parsed = Url::parse(&url).ok()?;
        let path = parsed.path();
        (path.contains("/pic/crt/")
            && path
                .rsplit('/')
                .next()?
                .starts_with(&format!("{uid}_prsn_")))
        .then_some(url)
    })?;
    Some(Candidate {
        name: name.to_owned(),
        detail,
        image_url,
        source_url: format!("https://bgm.tv/person/{uid}"),
        credit_url: None,
        preview_id: None,
    })
}

// Only the canonical public entry ID is carried forward, never a redirect
// host, arbitrary destination or supplied query string.
fn baike_id(path: &str) -> Option<u64> {
    number(path.trim_end_matches('/').strip_prefix("/wikiid/")?)
}

fn canonical_id(location: &str) -> Result<Option<u64>, Problem> {
    let base = Url::parse("https://www.baike.com/").map_err(|_| UNAVAILABLE)?;
    let dest = base.join(location).map_err(|_| UNAVAILABLE)?;
    if dest.origin() != base.origin() || !dest.username().is_empty() || dest.password().is_some() {
        return Err(UNAVAILABLE);
    }
    if dest.path().starts_with("/search/") || dest.path() == "/search" {
        return Ok(None);
    }
    Ok(Some(baike_id(dest.path()).ok_or(UNAVAILABLE)?))
}

// Serialize just this site's requests so a challenge stops subsequent
// lookups. Keep a timestamp only. No automatic retry, scheduled job or
// attempt to process a verification page.
static BAIKE_ACCESS: tokio::sync::Mutex<Option<Instant>> = tokio::sync::Mutex::const_new(None);

pub(super) async fn baike(query: &str, role: Role) -> Result<Vec<Candidate>, Problem> {
    let mut last = BAIKE_ACCESS.lock().await;
    with_cooloff(&mut last, lookup_entry(query, role)).await
}

async fn lookup_entry(query: &str, role: Role) -> Result<Vec<Candidate>, Problem> {
    let (key, name) = if query.contains('/') {
        let url = link(query, &["www.baike.com", "baike.com"])?;
        (baike_id(url.path()).ok_or(INVALID)?, None)
    } else {
        let name = person_name(query)?;
        if matches!(name, "." | "..") {
            return Err(INVALID);
        }
        let mut url = Url::parse("https://www.baike.com/wiki/").map_err(|_| UNAVAILABLE)?;
        url.path_segments_mut()
            .map_err(|_| UNAVAILABLE)?
            .pop_if_empty()
            .push(name);
        let res = public_get(url.as_str(), &[]).await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(vec![]);
        }
        if res.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(PAUSED);
        }
        if res.status() == StatusCode::OK {
            check_landing(res).await?;
            return Err(UNAVAILABLE);
        }
        if !res.status().is_redirection() {
            return Err(UNAVAILABLE);
        }
        let location = res
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(UNAVAILABLE)?;
        let Some(key) = canonical_id(location)? else {
            return Ok(vec![]);
        };
        (key, Some(name))
    };
    let mut response = public_get(&format!("https://www.baike.com/wikiid/{key}"), &[]).await?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(vec![]),
        StatusCode::TOO_MANY_REQUESTS => return Err(PAUSED),
        StatusCode::OK => {}
        _ => return Err(UNAVAILABLE),
    }
    let mut reader = EntryReader::default();
    let mut header = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        check_header(&mut header, &bytes)?;
        if let Some(entry) = reader.push(&bytes)? {
            return Ok(baike_page(entry, key, name, role)?.into_iter().collect());
        }
    }
    Err(UNAVAILABLE)
}

const HEADER_LEN: usize = 4096;
fn check_header(prefix: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Problem> {
    if prefix.len() >= HEADER_LEN {
        return Ok(());
    }
    prefix.extend_from_slice(&bytes[..bytes.len().min(HEADER_LEN - prefix.len())]);
    let tag = "<title>验证码中间页</title>".as_bytes();
    if prefix.windows(tag.len()).any(|w| w == tag) {
        return Err(PAUSED);
    }
    Ok(())
}
async fn check_landing(mut response: reqwest::Response) -> Result<(), Problem> {
    let mut prefix = Vec::new();
    while prefix.len() < HEADER_LEN {
        let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? else {
            break;
        };
        check_header(&mut prefix, &chunk)?;
    }
    Ok(())
}

struct Entry {
    formdata: Value,
    portrait: Value,
}

// A long filmography or bibliography can be many megabytes. Discard the
// article and unrelated scripts while streaming, retaining at most a marker
// prefix plus an incomplete field. Markers and UTF-8 may span HTTP chunks.
#[derive(Default)]
struct EntryReader {
    buf: Vec<u8>,
    started: bool,
    form: Option<Value>,
}

impl EntryReader {
    fn marker(&mut self, key: &[u8]) -> Option<usize> {
        if let Some(offset) = self.buf.windows(key.len()).position(|s| s == key) {
            self.buf.drain(..offset);
            Some(key.len())
        } else {
            self.buf
                .drain(..self.buf.len().saturating_sub(key.len() - 1));
            None
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Result<Option<Entry>, Problem> {
        self.buf.extend_from_slice(bytes);
        if !self.started {
            let Some(length) = self.marker(b"_ROUTER_DATA = ") else {
                return Ok(None);
            };
            self.buf.drain(..length);
            self.started = true;
        }
        loop {
            let key: &[u8] = if self.form.is_none() {
                br#""formdata":"#
            } else {
                br#""abstractImageModel":"#
            };
            let Some(offset) = self.marker(key) else {
                return Ok(None);
            };
            let mut field =
                serde_json::Deserializer::from_slice(&self.buf[offset..]).into_iter::<Value>();
            let value = match field.next() {
                Some(Ok(v)) if v.is_object() => v,
                None => return Ok(None),
                Some(Err(e)) if e.is_eof() && self.buf.len() <= 256 * 1024 => return Ok(None),
                _ => return Err(UNAVAILABLE),
            };
            if let Some(formdata) = self.form.take() {
                return Ok(Some(Entry {
                    formdata,
                    portrait: value,
                }));
            }
            self.form = Some(value);
            self.buf.drain(..offset + field.byte_offset());
        }
    }
}

pub(super) fn matches_job(description: &str, role: Role) -> bool {
    let jobs: &[&str] = match role {
        Role::Author => &[
            "作家",
            "作者",
            "写手",
            "小说家",
            "文学家",
            "诗人",
            "编剧",
            "文人",
            "漫画家",
            "漫畫家",
            "小說家",
            "詩人",
            "文學家",
            "編劇",
            "翻译家",
            "翻譯家",
            "散文家",
            "剧作家",
            "剧作人",
            "出版人",
        ],
        Role::Narrator => &[
            "配音",
            "声优",
            "聲優",
            "播音員",
            "廣播主持",
            "配音員",
            "播音员",
            "演播",
            "有声书主播",
            "有声小说主播",
            "有声读物主播",
            "朗诵",
            "说书",
            "评书",
            "广播主持",
            "电台主播",
        ],
    };
    // The introductory image for a book or a fictional character is often
    // available even though the writer/actor has no photo.
    jobs.iter().any(|word| description.contains(word))
        && ![
            "中的角色",
            "中的人物",
            "同名小说",
            "创作的",
            "所著",
            "饰演的",
            "演唱的",
            "演播的",
            "配音的",
            "創作的",
            "小說中",
            "虚构",
            "虛構",
            "筆下",
            "笔下",
            "虚拟",
            "传记电影",
            "百科词条",
            "消歧义",
        ]
        .iter()
        .any(|word| description.contains(word))
}

pub(super) const BAIKE_MEDIA: &[&str] = &[
    "p3-sdbk2-media.byteimg.com",
    "p6-sdbk2-media.byteimg.com",
    "p9-sdbk2-media.byteimg.com",
    "p26-sdbk2-media.byteimg.com",
];

fn baike_page(
    entry: Entry,
    key: u64,
    query: Option<&str>,
    role: Role,
) -> Result<Option<Candidate>, Problem> {
    let data = entry.formdata;
    if id(&data["docId"]) != Some(key) {
        return Err(UNAVAILABLE);
    }
    let Some(name) = field(&data["title"]) else {
        return Ok(None);
    };
    let Some(description) = field(&data["subtitle"]) else {
        return Ok(None);
    };
    if query.is_some_and(|q| !same_name(q, name, role)) || !matches_job(description, role) {
        return Ok(None);
    }
    let photos = entry.portrait;
    if photos["visible"] != true || photos["isAbstractImageHidden"] == true {
        return Ok(None);
    }
    let Some(src) = field(&photos["imageList"][0]["url"]) else {
        return Ok(None);
    };
    let image_url = image(src, BAIKE_MEDIA).ok_or(UNAVAILABLE)?;
    Ok(Some(Candidate {
        name: name.to_owned(),
        detail: format!("{description} · 词条配图"),
        source_url: format!("https://www.baike.com/wikiid/{key}"),
        image_url,
        credit_url: None,
        preview_id: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn challenge_pauses_only_this_source_until_another_click_after_cooloff() {
        let mut header = Vec::new();
        check_header(&mut header, b"<html><title>").unwrap();
        let result = check_header(&mut header, "验证码中间页</title>".as_bytes());
        let mut last = None;
        assert!(
            with_cooloff(&mut last, std::future::ready(result))
                .await
                .is_err()
        );
        assert!(last.is_some());
        assert!(
            with_cooloff::<()>(&mut last, async { panic!("must not connect") })
                .await
                .is_err()
        );
        last = Some(Instant::now() - COOL_OFF);
        assert!(with_cooloff(&mut last, async { Ok(()) }).await.is_ok());
    }

    #[test]
    fn match_role_and_published_alias_but_not_tokenized_lookalikes() {
        let person = json!({"id":123,"name":"画眉","career":["seiyu"],"infobox":[
            {"key":"别名","value":[{"k":"昵称","v":"CV 浮云"}]},
            {"key":"链接","value":[{"v":"山月"}]}],
            "images":{"large":"https://lain.bgm.tv/pic/crt/l/10/aa/123_prsn_x.jpg?r=99"}});
        assert!(bgm_person(&person, Some("画眉"), Role::Author).is_none());
        let found = bgm_person(&person, Some("浮云"), Role::Narrator).unwrap();
        assert_eq!(found.name, "画眉");
        assert!(found.detail.contains("别名匹配"));
        assert!(bgm_person(&person, Some("山月"), Role::Narrator).is_none());
        assert!(bgm_person(&person, Some("画"), Role::Narrator).is_none());
        assert!(!same_name("一柄墨刀", "柄刀一", Role::Author));
        assert!(same_name("ＣＶ 云浅", "cv云浅", Role::Narrator));
        for url in [
            "",
            "https://lain.bgm.tv/pic/crt/l/10/aa/456_prsn_x.jpg",
            "https://other.test/pic/crt/l/10/aa/123_prsn_x.jpg",
            "https://lain.bgm.tv/img/default.png",
        ] {
            let mut other = person.clone();
            other["images"]["large"] = json!(url);
            assert!(bgm_person(&other, None, Role::Narrator).is_none());
        }
    }

    #[test]
    fn restrict_canonical_entries_to_public_numeric_ids() {
        assert_eq!(canonical_id("/wikiid/42?ignored=1").unwrap(), Some(42));
        assert_eq!(
            canonical_id("https://www.baike.com/wikiid/42").unwrap(),
            Some(42)
        );
        assert_eq!(canonical_id("/search?name=abc").unwrap(), None);
        for uri in [
            "//other.invalid/wikiid/42",
            "https://user@www.baike.com/wikiid/1",
            "/wikiid/12text",
            "/wikiid/0",
            "/wikiid/3/trailing",
            "/user/42",
            "http://www.baike.com/wikiid/42",
        ] {
            assert!(canonical_id(uri).is_err(), "{uri}");
        }
    }

    fn entry(title: &str, job: &str) -> Entry {
        Entry {
            formdata: json!({"title":title,"subtitle":job,"docId":"42"}),
            portrait: json!({"visible":true,"imageList":[{"url":"//p3-sdbk2-media.byteimg.com/tos-cn-i/example.image"}]}),
        }
    }

    #[test]
    fn introductory_artwork_requires_a_matching_person() {
        let actor = baike_page(entry("山月", "配音演员"), 42, Some("山月"), Role::Narrator)
            .unwrap()
            .unwrap();
        assert_eq!(actor.source_url, "https://www.baike.com/wikiid/42");
        assert!(
            baike_page(entry("山月", "配音演员"), 42, Some("山月"), Role::Author)
                .unwrap()
                .is_none()
        );
        assert!(
            baike_page(entry("山月", "网络作家"), 42, Some("山河"), Role::Author)
                .unwrap()
                .is_none()
        );
        assert!(
            baike_page(
                entry("山月", "作家创作的小说"),
                42,
                Some("山月"),
                Role::Author
            )
            .unwrap()
            .is_none()
        );
        assert!(baike_page(entry("山月", "中国作家"), 43, Some("山月"), Role::Author).is_err());
        let mut hidden = entry("山月", "中国作家");
        hidden.portrait["isAbstractImageHidden"] = json!(true);
        assert!(
            baike_page(hidden, 42, None, Role::Author)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn stream_large_pages_including_split_markers_and_characters() {
        let prefix = "bad \"formdata\":{} _ROUTER_DATA = {\"formdata\":{\"title\":\"山月\",\"docId\":42},\"content\":\"";
        let suffix = r#"","abstractImageModel":{"visible":true,"imageList":[]}}"#;
        let mut r = EntryReader::default();
        for byte in prefix.as_bytes() {
            assert!(r.push(&[*byte]).unwrap().is_none());
        }
        for _ in 0..640 {
            assert!(r.push(&[b'x'; 4096]).unwrap().is_none());
            assert!(r.buf.len() < 32);
        }
        let found = suffix
            .as_bytes()
            .iter()
            .find_map(|&b| r.push(&[b]).unwrap())
            .unwrap();
        assert_eq!(found.formdata["title"], "山月");
        assert_eq!(found.portrait["visible"], true);
    }
}
