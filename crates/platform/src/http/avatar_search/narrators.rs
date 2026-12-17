use futures_util::{StreamExt, stream};
use std::{sync::Arc, time::Instant};
use tokio::sync::Mutex;

use super::*;

#[derive(Debug, PartialEq)]
enum Target<'a> {
    Profile(u64),
    Album(u64),
    Name(&'a str),
}

fn target(query: &str) -> Result<Target<'_>, Problem> {
    if let Some(uid) = number(query) {
        return Ok(Target::Profile(uid));
    }
    if !query.contains('/') {
        if query.bytes().all(|c| c.is_ascii_digit()) {
            return Err(INVALID);
        }
        return Ok(Target::Name(person_name(query)?));
    }
    let url = link(
        query,
        &["www.ximalaya.com", "m.ximalaya.com", "ximalaya.com"],
    )?;
    let path = url.path().trim_end_matches('/');
    let path = path
        .strip_prefix("/share/")
        .or_else(|| path.strip_prefix('/'))
        .ok_or(INVALID)?;
    let (kind, raw) = path.split_once('/').ok_or(INVALID)?;
    // A track URL also contains album-like digits. Never reinterpret a
    // track ID as a profile ID, or a share URL parameter as a target.
    let key = number(raw).ok_or(INVALID)?;
    match kind {
        "zhubo" => Ok(Target::Profile(key)),
        "album" | "youshengshu" => Ok(Target::Album(key)),
        _ => Err(INVALID),
    }
}

pub(super) async fn ximalaya(
    query: &str,
    page: u32,
    next_page: &mut Option<u32>,
    through_page: &mut Option<u32>,
) -> Result<Vec<Candidate>, Problem> {
    match target(query)? {
        Target::Profile(uid) if page == 1 => Ok(profile(uid).await?.into_iter().collect()),
        Target::Album(album) if page == 1 => {
            Ok(album_owner(album, None).await?.into_iter().collect())
        }
        Target::Name(name) => {
            // Match locally, never transmit the typed name to the category endpoint.
            // Look further only if the earlier page had no match. Do not crawl
            // beyond this small window until the operator asks for more.
            let mut matches = vec![];
            let mut current = page;
            let started = tokio::time::Instant::now();
            let deadline = started + Duration::from_secs(7);
            for _ in 0..8 {
                // Never lose the last completed page to a slow *later* page.
                // Leave the continuation pointing at the unfinished one.
                let directory = if current == page {
                    directory(current).await?
                } else {
                    match tokio::time::timeout_at(deadline, directory(current)).await {
                        Ok(Ok(records)) => records,
                        Ok(Err(_)) | Err(_) => break,
                    }
                };
                *next_page = directory.next;
                *through_page = Some(current);
                matches = directory.matches(name);
                if !matches.is_empty() || tokio::time::Instant::now() >= deadline {
                    break;
                }
                match directory.next {
                    Some(next) => current = next,
                    None => break,
                }
            }
            let mut items = Vec::new();
            // Keep earlier usable results if another similar nickname is slow.
            let mut failed = None;
            let finish = started + TIMEOUT - Duration::from_millis(250);
            let mut lookups = stream::iter(matches)
                .map(|entry| async move {
                    tokio::time::timeout_at(finish, matched_profile(name, entry))
                        .await
                        .unwrap_or(Err(SOURCE_TIMEOUT))
                })
                .buffered(2);
            while let Some(result) = lookups.next().await {
                match result {
                    Ok(Some(item)) => items.push(item),
                    Ok(None) => {}
                    Err(error) => failed = Some(error),
                }
            }
            if items.is_empty()
                && let Some(error) = failed
            {
                return Err(error);
            }
            Ok(items)
        }
        _ => Err(INVALID),
    }
}

fn xm_data(data: &Value) -> Result<&Value, Problem> {
    if data["ret"] != 200
        || data["data"]
            .get("riskLevel")
            .is_some_and(|level| level != 0)
    {
        return Err(UNAVAILABLE);
    }
    data["data"]
        .is_object()
        .then_some(&data["data"])
        .ok_or(UNAVAILABLE)
}

#[derive(Clone)]
struct Host {
    nick: String,
    uid: u64,
    album: Option<String>,
    album_id: Option<u64>,
}
struct Directory {
    hosts: Vec<Host>,
    next: Option<u32>,
}

impl Directory {
    fn parse(value: &Value, page: u32) -> Result<Self, Problem> {
        let data = xm_data(value)?;
        let albums = data["albums"].as_array().ok_or(UNAVAILABLE)?;
        let size = id(&data["pageSize"]).ok_or(UNAVAILABLE)?;
        if id(&data["pageNum"]) != Some(u64::from(page)) {
            return Err(UNAVAILABLE);
        }
        let more = !albums.is_empty()
            && u64::from(page).saturating_mul(size) < id(&data["total"]).unwrap_or_default();
        let mut hosts = Vec::new();
        for row in albums {
            if row["isDeleted"] == true {
                continue;
            }
            let (Some(nick), Some(uid)) = (field(&row["albumUserNickName"]), id(&row["anchorId"]))
            else {
                continue;
            };
            if !hosts.iter().any(|h: &Host| h.uid == uid) {
                hosts.push(Host {
                    nick: nick.to_lowercase(),
                    uid,
                    album: field(&row["albumTitle"]).map(str::to_owned),
                    album_id: id(&row["albumId"]),
                });
            }
        }
        if !albums.is_empty() && hosts.is_empty() {
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            hosts,
            next: if more { page.checked_add(1) } else { None },
        })
    }

    fn matches(&self, name: &str) -> Vec<Host> {
        let needle = name.to_lowercase();
        let allow_partial = needle.chars().count() >= 2;
        let mut matches: Vec<_> = self
            .hosts
            .iter()
            .filter_map(|host| {
                let exact = people::same_name(&needle, &host.nick, Role::Narrator);
                (exact || (allow_partial && host.nick.contains(&needle))).then_some((!exact, host))
            })
            .collect();
        matches.sort_by_key(|(partial, _)| *partial);
        matches
            .into_iter()
            .take(3)
            .map(|(_, host)| host.clone())
            .collect()
    }
}

// If the public profile stalls, check the matching album instead of
// issuing a second identical lookup. A refusal, invalid response or missing
// avatar is final. The alternate source must confirm both owner ID and name.
async fn profile_or_owner<T>(
    primary: impl Future<Output = Result<T, Problem>>,
    alternate: impl Future<Output = Result<T, Problem>>,
    wait: Duration,
) -> Result<T, Problem> {
    match timeout(wait, primary).await {
        Ok(answer) => answer,
        Err(_) => alternate.await,
    }
}

async fn matched_profile(name: &str, host: Host) -> Result<Option<Candidate>, Problem> {
    let result = match host.album_id {
        Some(album) => {
            profile_or_owner(
                profile(host.uid),
                album_owner(album, Some(host.uid)),
                Duration::from_millis(2500),
            )
            .await?
        }
        None => profile(host.uid).await?,
    };
    let Some(mut result) = result else {
        return Ok(None);
    };
    if !people::same_name(&result.name, &host.nick, Role::Narrator) {
        // The directory can outlive a rename. Never show an unrelated nickname.
        return Ok(None);
    }
    let close = !people::same_name(name, &result.name, Role::Narrator);
    let info = host
        .album
        .map(|title| format!("《{title}》"))
        .unwrap_or(result.detail);
    result.detail = if close {
        format!("相似昵称 · {info}")
    } else {
        info
    };
    Ok(Some(result))
}

// The same popular pages are reused for many different people. Serialize
// fills per page, never hold a global lock across I/O and never store a query.
// The fixed array bounds memory only. Later pages remain accessible as usual.
type CachedPage = Mutex<Option<(Instant, Arc<Directory>)>>;
static PAGES: [CachedPage; 32] = [const { Mutex::const_new(None) }; 32];

async fn directory(page: u32) -> Result<Arc<Directory>, Problem> {
    let slot = PAGES.get(page.saturating_sub(1) as usize);
    let mut cached = if let Some(slot) = slot {
        Some(slot.lock().await)
    } else {
        None
    };
    if let Some((then, records)) = cached.as_deref().and_then(Option::as_ref)
        && then.elapsed() < Duration::from_secs(30 * 60)
    {
        return Ok(Arc::clone(records));
    }
    let data = json(
        "https://www.ximalaya.com/revision/category/v2/albums",
        &[
            ("pageNum", &page.to_string()),
            ("pageSize", "100"),
            ("sort", "1"),
            ("categoryId", "3"),
        ],
    )
    .await?;
    let records = Arc::new(Directory::parse(&data, page)?);
    if let Some(slot) = cached.as_mut() {
        **slot = Some((Instant::now(), Arc::clone(&records)))
    }
    Ok(records)
}

const XM_IMAGES: &[&str] = &[
    "imagev2.xmcdn.com",
    "image.xmcdn.com",
    "fdfs.xmcdn.com",
    "img.xmcdn.com",
];

pub(super) fn xm_photo(url: &Url) -> bool {
    if !url.host_str().is_some_and(|host| XM_IMAGES.contains(&host)) {
        return false;
    }
    let path = url.path().split('!').next().unwrap_or_default();
    let group = path
        .strip_prefix("/group")
        .and_then(|s| s.split_once('/'))
        .and_then(|(id, _)| number(id));
    (group.is_some() || path.starts_with("/storages/"))
        && [".jpg", ".jpeg", ".png", ".webp"]
            .iter()
            .any(|ext| path.to_ascii_lowercase().ends_with(ext))
}

fn xm_candidate(
    uid: u64,
    name: &Value,
    cover: &Value,
    detail: String,
) -> Result<Option<Candidate>, Problem> {
    let Some(src) = cover.as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if src.contains("/common/default/") || src.contains("unlogin-avatar") {
        return Ok(None);
    }
    let image_url = image(src, XM_IMAGES).ok_or(UNAVAILABLE)?;
    Ok(Some(Candidate {
        name: field(name).ok_or(UNAVAILABLE)?.to_owned(),
        detail,
        image_url,
        source_url: format!("https://www.ximalaya.com/zhubo/{uid}"),
        preview_id: None,
        credit_url: None,
    }))
}

async fn profile(uid: u64) -> Result<Option<Candidate>, Problem> {
    let data = json(
        "https://www.ximalaya.com/revision/user/basic",
        &[("uid", &uid.to_string())],
    )
    .await?;
    from_profile(&data, uid)
}

fn from_profile(data: &Value, uid: u64) -> Result<Option<Candidate>, Problem> {
    let person = xm_data(data)?;
    if id(&person["uid"]) != Some(uid) {
        return Err(UNAVAILABLE);
    }
    let detail = match id(&person["albumsCount"]) {
        Some(count) => format!("ID {uid} · {count} 张专辑"),
        None => format!("ID {uid}"),
    };
    xm_candidate(uid, &person["nickName"], &person["cover"], detail)
}

async fn album_owner(album: u64, expected: Option<u64>) -> Result<Option<Candidate>, Problem> {
    let data = json(
        "https://www.ximalaya.com/revision/album",
        &[("albumId", &album.to_string())],
    )
    .await?;
    from_album(&data, album, expected)
}

fn from_album(
    data: &Value,
    album: u64,
    expected: Option<u64>,
) -> Result<Option<Candidate>, Problem> {
    let data = xm_data(data)?;
    if id(&data["albumId"]) != Some(album) {
        return Err(UNAVAILABLE);
    }
    let anchor = &data["anchorInfo"];
    let uid = id(&anchor["anchorId"]).ok_or(UNAVAILABLE)?;
    if expected.is_some_and(|id| id != uid) {
        return Ok(None);
    }
    let detail = field(&data["mainInfo"]["albumTitle"]).map_or_else(
        || "专辑所属主播".to_owned(),
        |title| format!("《{title}》所属主播"),
    );
    xm_candidate(uid, &anchor["anchorName"], &anchor["anchorCover"], detail)
}

fn lanren_id(query: &str) -> Result<u64, Problem> {
    if let Some(uid) = number(query) {
        return Ok(uid);
    }
    let url = link(
        query,
        &["www.lanrentingshu.com", "www.lrts.me", "m.lrts.me"],
    )?;
    let path = url.path().trim_end_matches('/');
    let prefix = if url.host_str() == Some("www.lanrentingshu.com") {
        "/anchor/"
    } else {
        "/user/"
    };
    number(path.strip_prefix(prefix).ok_or(INVALID)?).ok_or(INVALID)
}

pub(super) async fn lanren(query: &str) -> Result<Vec<Candidate>, Problem> {
    let uid = lanren_id(query)?;
    let data = json(
        "https://www.lanrentingshu.com/api/anchor/getUserProfileInfo",
        &[("userId", &uid.to_string())],
    )
    .await?;
    lanren_profile(&data, uid)
}

fn lanren_profile(data: &Value, uid: u64) -> Result<Vec<Candidate>, Problem> {
    let person = &data["data"];
    if data["status"] != 0 || id(&person["userId"]) != Some(uid) {
        return Err(UNAVAILABLE);
    }
    let Some(src) = person["cover"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    Ok(vec![Candidate {
        name: field(&person["nickname"]).ok_or(UNAVAILABLE)?.to_owned(),
        detail: format!("主播 ID {uid}"),
        image_url: image(src, &["headpic.lrts.me"]).ok_or(UNAVAILABLE)?,
        source_url: format!("https://www.lanrentingshu.com/anchor/{uid}"),
        preview_id: None,
        credit_url: None,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_extract_known_ids_and_discard_share_parameters() {
        assert_eq!(
            target("https://m.ximalaya.com/share/album/4321/?from=app&uid=1").unwrap(),
            Target::Album(4321)
        );
        assert_eq!(
            target("http://www.ximalaya.com/zhubo/42?uid=99#section").unwrap(),
            Target::Profile(42)
        );
        assert_eq!(target("1234").unwrap(), Target::Profile(1234));
        assert_eq!(target("主播").unwrap(), Target::Name("主播"));
        for input in [
            "0",
            "999999999999999999999999999",
            "https://www.ximalaya.com/zhubo/0",
            "https://www.ximalaya.com/sound/42",
            "https://www.ximalaya.com/album/42/56",
            "https://www.ximalaya.com.invalid/zhubo/42",
            "//localhost/album/22",
            "https://ximalaya.com/zhubo/4%32",
            "https://127.0.0.1/album/1",
            "https://me@www.ximalaya.com/zhubo/1",
        ] {
            assert!(target(input).is_err(), "{input}");
        }
        assert_eq!(
            lanren_id("https://m.lrts.me/user/1111?userId=2").unwrap(),
            1111
        );
        assert_eq!(
            lanren_id("https://www.lanrentingshu.com/anchor/11/").unwrap(),
            11
        );
        assert!(lanren_id("https://www.lanrentingshu.com/book/11/").is_err());
    }

    #[test]
    fn only_return_the_requested_profile_or_album_owner() {
        let data = json!({"ret":200,"data":{"albumId":12,"mainInfo":{"albumTitle":"合演","cover":"//imagev2.xmcdn.com/album.jpg"},
            "anchorInfo":{"anchorId":45,"anchorName":"山月","anchorCover":"//imagev2.xmcdn.com/head.jpg","personalIntroduction":"omitted"}}});
        assert!(from_album(&data, 12, Some(99)).unwrap().is_none());
        let portrait = from_album(&data, 12, Some(45)).unwrap().unwrap();
        assert_eq!(portrait.image_url, "https://imagev2.xmcdn.com/head.jpg");
        assert_eq!(portrait.source_url, "https://www.ximalaya.com/zhubo/45");
        assert!(portrait.detail.contains("所属主播"));
        assert!(
            !serde_json::to_string(&portrait)
                .unwrap()
                .contains("omitted")
        );
        assert!(from_album(&data, 45, None).is_err());
        let data = json!({"ret":200,"data":{"uid":"45","nickName":"山月","cover":"//imagev2.xmcdn.com/head.jpg","albumsCount":5,"city":"omitted"}});
        assert!(from_profile(&data, 12).is_err());
        assert_eq!(from_profile(&data, 45).unwrap().unwrap().name, "山月");
        assert!(
            from_profile(
                &json!({"ret":200,"data":{"uid":45,"cover":"https://untrusted.invalid/i"}}),
                45
            )
            .is_err()
        );
        assert!(
            from_profile(&json!({"ret":200,"data":{"uid":45,"cover":""}}), 45)
                .unwrap()
                .is_none()
        );
        assert!(from_profile(&json!({"ret":200,"data":{"riskLevel":5}}), 45).is_err());
        let lr = json!({"status":0,"data":{"userId":18,"cover":"https://headpic.lrts.me/u?sign=a%2Fb","nickname":"海风"}});
        assert_eq!(lanren_profile(&lr, 18).unwrap()[0].name, "海风");
        assert!(lanren_profile(&lr, 19).is_err());
    }

    #[tokio::test]
    async fn album_fallback_only_runs_for_slow_profiles() {
        use std::future::{pending, ready};
        let wait = Duration::from_millis(2);
        assert_eq!(
            profile_or_owner(pending(), ready(Ok(12)), wait)
                .await
                .unwrap(),
            12
        );
        let unexpected = || async { panic!("must not retry completed profile") };
        assert_eq!(
            profile_or_owner(ready(Ok(3)), unexpected(), wait)
                .await
                .unwrap(),
            3
        );
        assert!(
            profile_or_owner::<u64>(ready(Err(UNAVAILABLE)), unexpected(), wait)
                .await
                .is_err()
        );
    }
    #[test]
    fn match_nicknames_not_titles_and_paginate_only_when_available() {
        let mut data = json!({"ret":200,"data":{"pageNum":1,"pageSize":6,"total":7,"albums":[
            {"anchorId":5,"albumUserNickName":"山月工作室"},
            {"anchorId":2,"albumUserNickName":"山月"},
            {"anchorId":2,"albumUserNickName":"山月"},
            {"anchorId":3,"albumUserNickName":"海风","albumTitle":"山月"},
            {"anchorId":7,"albumUserNickName":"山月","isDeleted":true},
            {"anchorId":4,"albumUserNickName":"云朵"}
        ]}});
        let directory = Directory::parse(&data, 1).unwrap();
        assert_eq!(
            directory
                .matches("山月")
                .iter()
                .map(|m| m.uid)
                .collect::<Vec<_>>(),
            [2, 5]
        );
        assert_eq!(directory.next, Some(2));
        assert_eq!(directory.hosts.len(), 4);
        data["data"]["pageNum"] = json!(2);
        let directory = Directory::parse(&data, 2).unwrap();
        assert!(directory.matches("云").is_empty());
        assert_eq!(directory.next, None);
        assert!(Directory::parse(&data, 1).is_err());
    }
}
