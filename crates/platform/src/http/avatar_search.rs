//! On-demand portrait metadata for a single person. The caller has already
//! checked the plugin switch, operator role and catalog visibility.
//! Only canonical provider endpoints receive metadata requests. Browsers
//! can request a short-lived, scoped preview of certain provider images.
//! The server never accepts an image URL from the client.
mod authors;
mod heiyan;
mod kujiang;
mod narrators;
mod people;
pub(super) mod previews;
mod profiles;
mod qidian;
mod qimao;
mod seventeen;
mod tadu;
#[cfg(test)]
mod tests;
mod yuewen;

use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{sync::Semaphore, time::timeout};
use url::Url;
use uuid::Uuid;

use super::Problem;

pub(super) const TIMEOUT: Duration = Duration::from_secs(12);
const UNAVAILABLE: Problem = Problem::Domain(
    StatusCode::BAD_GATEWAY,
    "AVATAR_SOURCE_UNAVAILABLE",
    "图片来源暂时不可用，请稍后重试或更换来源",
);
const SOURCE_TIMEOUT: Problem = Problem::Domain(
    StatusCode::GATEWAY_TIMEOUT,
    "AVATAR_SOURCE_TIMEOUT",
    "图片来源响应超时，请重试或更换来源",
);
const INVALID: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "INVALID_AVATAR_QUERY",
    "请填写单个人名，或使用所选来源支持的主页链接或数字 ID",
);

// A network stall must not occupy every HTTP handler. This is shared across
// administrators, and is independent of library size and scan settings.
static SLOTS: Semaphore = Semaphore::const_new(12);
static HTTP: LazyLock<Result<Client, reqwest::Error>> = LazyLock::new(|| client_builder().build());

fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(concat!(
            "hicocos/Audnext/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/hicocos/Audnext; user-requested portrait lookup)"
        ))
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(TIMEOUT)
}

fn get_client(url: &str) -> &'static LazyLock<Result<Client, reqwest::Error>> {
    // The public catalog emits two lines beginning with a space. Accept
    // HTTP/1 header folding only here, without pooling these responses.
    // Pictures, all other origins and redirects retain the default policy.
    static CATALOG: LazyLock<Result<Client, reqwest::Error>> = LazyLock::new(|| {
        client_builder()
            .http1_allow_obsolete_multiline_headers_in_responses(true)
            .pool_max_idle_per_host(0)
            .build()
    });
    if url.starts_with("https://www.qimao.com/") {
        &CATALOG
    } else {
        &HTTP
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Source {
    Ximalaya,
    Lanren,
    Qingting,
    Weibo,
    Fanqie,
    Zongheng,
    Wikipedia,
    OpenLibrary,
    Bangumi,
    Baike,
    Tadu,
    Yuewen,
    Qidian,
    Qimao,
    Heiyan,
    Kujiang,
    #[serde(rename = "17k")]
    Seventeen,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    source: Source,
    query: String,
    page: Option<u32>,
}

impl Query {
    pub(super) fn checks_works(&self) -> bool {
        matches!(
            self.source,
            Source::Qidian | Source::Qimao | Source::Heiyan | Source::Zongheng
        ) && !self.query.contains('/')
    }
}

// Visible titles are local evidence only. They are never serialized into
// an upstream query, a preview URL or a search history.
#[derive(Default)]
pub(super) struct Works(Vec<String>);

impl Works {
    pub(super) fn new(titles: Vec<String>) -> Self {
        Self(titles.into_iter().map(|s| Self::key(&s)).collect())
    }

    fn key(s: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        s.nfkc()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }

    fn contains(&self, title: &str) -> bool {
        let key = Self::key(title);
        !key.is_empty()
            && self
                .0
                .iter()
                .any(|s| s == &key || (key.chars().count() >= 3 && s.contains(&key)))
    }

    fn label(&self, title: &str) -> String {
        if self.contains(title) {
            format!("书名匹配 · 《{title}》")
        } else {
            format!("《{title}》")
        }
    }
}

#[derive(Serialize, Debug, Default)]
pub(super) struct Results {
    items: Vec<Candidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    through_page: Option<u32>,
}

#[derive(Serialize, Debug)]
struct Candidate {
    name: String,
    detail: String,
    image_url: String,
    source_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    credit_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_id: Option<Uuid>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Author,
    Narrator,
}

pub(super) async fn lookup(input: Query, role: Role, works: &Works) -> Result<Results, Problem> {
    let query = input.query.trim();
    if query.is_empty()
        || query.len() > 4096
        || query.chars().any(char::is_control)
        || query.contains('\\')
    {
        return Err(INVALID);
    }
    let _slot = SLOTS.try_acquire().map_err(|_| {
        Problem::Domain(
            StatusCode::TOO_MANY_REQUESTS,
            "AVATAR_SEARCH_BUSY",
            "已有多项查图请求，请稍后再试",
        )
    })?;
    let page = input.page.unwrap_or(1);
    if page == 0 || (page > 1 && !matches!(input.source, Source::Ximalaya)) {
        return Err(INVALID);
    }
    let mut matched_title = None;
    let mut next_page = None;
    let mut through_page = None;
    let items = timeout(TIMEOUT, async {
        match input.source {
            Source::Ximalaya => {
                narrators::ximalaya(query, page, &mut next_page, &mut through_page).await
            }
            Source::Lanren => narrators::lanren(query).await,
            Source::Qingting => profiles::qingting(query).await,
            Source::Weibo => profiles::weibo(query).await,
            Source::Fanqie => authors::fanqie(query).await,
            Source::Zongheng => authors::zongheng(query, works).await,
            Source::Wikipedia => authors::wikipedia(person_name(query)?, role).await,
            Source::OpenLibrary => authors::open_library(person_name(query)?).await,
            Source::Bangumi => people::bangumi(query, role).await,
            Source::Baike => people::baike(query, role).await,
            Source::Tadu => tadu::lookup(query).await,
            Source::Yuewen => yuewen::lookup(person_name(query)?).await,
            Source::Qidian => qidian::lookup(query, works, &mut matched_title).await,
            Source::Qimao => qimao::lookup(query, works, &mut matched_title).await,
            Source::Heiyan => heiyan::lookup(query, works).await,
            Source::Kujiang => kujiang::lookup(query).await,
            Source::Seventeen => seventeen::lookup(query).await,
        }
    })
    .await
    .map_err(|_| SOURCE_TIMEOUT)??;
    Ok(Results {
        items,
        matched_title,
        next_page,
        through_page,
    })
}

// These public lists are identical for all queries. Cache parsed, public
// names and provider identifiers only. Do not cache searches or start a
// timer. A subsequent click refreshes expired entries once per provider.
type Rows<T> = Vec<(String, T)>;
struct Featured<T> {
    url: &'static str,
    parse: fn(&str) -> Rows<T>,
    cache: tokio::sync::Mutex<Option<(Instant, Rows<T>)>>,
}

impl<T: Clone> Featured<T> {
    const fn new(url: &'static str, parse: fn(&str) -> Rows<T>) -> Self {
        Self {
            url,
            parse,
            cache: tokio::sync::Mutex::const_new(None),
        }
    }
    async fn find(&self, query: &str) -> Result<Option<(String, T)>, Problem> {
        let mut entry = self.cache.lock().await;
        if entry
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(3600))
        {
            let rows = (self.parse)(&html(self.url).await?);
            if rows.is_empty() {
                return Err(UNAVAILABLE);
            }
            *entry = Some((Instant::now(), rows));
        }
        Ok(entry.as_ref().and_then(|(_, rows)| {
            rows.iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(query))
                .cloned()
        }))
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    Some(text.split_once(start)?.1.split_once(end)?.0.trim())
}

fn book_credit(text: &str) -> Result<(String, String), Problem> {
    let value = |prefix: &str| {
        let raw = between(text, prefix, "\"").ok_or(UNAVAILABLE)?;
        let decoded = quick_xml::escape::unescape(raw).map_err(|_| UNAVAILABLE)?;
        if decoded.is_empty() || decoded.len() > 512 || decoded.chars().any(char::is_control) {
            return Err(UNAVAILABLE);
        }
        Ok(decoded.into_owned())
    };
    Ok((
        value(r#"<meta property="og:novel:author" content=""#)?,
        value(r#"<meta property="og:novel:book_name" content=""#)?,
    ))
}

fn person_name(query: &str) -> Result<&str, Problem> {
    if query.is_empty()
        || query.chars().count() > 128
        || query.contains(['/', '|', '?', '#', '@', ':', '&', '='])
    {
        return Err(INVALID);
    }
    Ok(query)
}

fn number(value: &str) -> Option<u64> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| value.parse().ok())
        .flatten()
        .filter(|id| *id > 0)
}

fn id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|&id| id > 0)
        .or_else(|| number(value.as_str()?))
}

fn field(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.len() <= 512 && !text.chars().any(char::is_control))
}

// Accept a pasted http share link as input too, but only ever issue HTTPS
// requests to fixed hosts, with freshly constructed paths and parameters.
fn link(query: &str, hosts: &[&str]) -> Result<Url, Problem> {
    let url = Url::parse(query).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !url.host_str().is_some_and(|host| hosts.contains(&host))
    {
        return Err(INVALID);
    }
    Ok(url)
}

fn image(value: &str, hosts: &[&str]) -> Option<String> {
    if value.len() > 4096 || value.contains('\\') || value.chars().any(char::is_control) {
        return None;
    }
    let value = value
        .strip_prefix("//")
        .map_or_else(|| value.to_owned(), |path| format!("https://{path}"));
    let mut url = link(&value, hosts).ok()?;
    url.set_scheme("https").ok()?;
    url.set_fragment(None);
    if url.path() == "/" {
        return None;
    }
    Some(url.to_string())
}

const PAUSED: Problem = Problem::Domain(
    StatusCode::BAD_GATEWAY,
    "AVATAR_SOURCE_PAUSED",
    "来源需要验证或正在限流，已暂停访问，请稍后再试或换个来源",
);
const COOL_OFF: Duration = Duration::from_secs(10 * 60);
async fn with_cooloff<T>(
    last_challenge: &mut Option<Instant>,
    fetch: impl Future<Output = Result<T, Problem>>,
) -> Result<T, Problem> {
    if last_challenge.is_some_and(|at| at.elapsed() < COOL_OFF) {
        return Err(PAUSED);
    }
    let result = fetch.await;
    if matches!(&result, Err(Problem::Domain(_, "AVATAR_SOURCE_PAUSED", _))) {
        *last_challenge = Some(Instant::now())
    }
    result
}

// Isolate each publisher's refusal from the others. Serialize only the
// initial request and response headers, never the body or image decoding.
// Once a site refuses, already queued clicks must not query it again.
type Access = tokio::sync::Mutex<Option<Instant>>;
fn catalog_access(url: &str) -> Option<&'static Access> {
    static XXSY: Access = Access::const_new(None);
    static QIDIAN: Access = Access::const_new(None);
    static QQ: Access = Access::const_new(None);
    static QIMAO: Access = Access::const_new(None);
    static QIMAO_IMAGES: Access = Access::const_new(None);
    match url.strip_prefix("https://")?.split_once('/')?.0 {
        "www.xxsy.net" => Some(&XXSY),
        "m.qidian.com" => Some(&QIDIAN),
        "book.qq.com" => Some(&QQ),
        "www.qimao.com" => Some(&QIMAO),
        "cdn.qimao.com" => Some(&QIMAO_IMAGES),
        _ => None,
    }
}

fn accepted(response: reqwest::Response) -> Result<reqwest::Response, Problem> {
    match response.status() {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(PAUSED),
        _ => Ok(response),
    }
}

async fn public_get(url: &str, params: &[(&str, &str)]) -> Result<reqwest::Response, Problem> {
    let client = get_client(url).as_ref().map_err(|_| UNAVAILABLE)?;
    let send = || {
        let request = client.get(url);
        let request = if params.is_empty() {
            request
        } else {
            request.query(params)
        };
        request.send()
    };
    let first_wait = if url.starts_with("https://www.ximalaya.com/") {
        // Directory pages share the budget with the matching profile.
        Duration::from_secs(3)
    } else if url.starts_with("https://search.zongheng.com/")
        || url.starts_with("https://home.zongheng.com/")
        || url.starts_with("https://user.17k.com/")
    {
        // A connected socket can stall before the first response byte.
        // Leave time for the profile lookup even if the search stalls.
        Duration::from_secs(5)
    } else {
        TIMEOUT
    };
    let request = send_with_retry(first_wait, send);
    if let Some(access) = catalog_access(url) {
        let mut last = access.lock().await;
        return with_cooloff(&mut last, async { accepted(request.await?) }).await;
    }
    request.await
}

// For read-only operations only. Retry a single pre-response timeout within
// the original search/preview deadline. An HTTP status is always final.
async fn send_with_retry<F>(
    first_wait: Duration,
    send: impl Fn() -> F,
) -> Result<reqwest::Response, Problem>
where
    F: Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    match timeout(first_wait, send()).await {
        Ok(Ok(response)) => return Ok(response),
        Ok(Err(error)) if !error.is_timeout() => return Err(UNAVAILABLE),
        _ => {}
    }
    send().await.map_err(|e| {
        if e.is_timeout() {
            SOURCE_TIMEOUT
        } else {
            UNAVAILABLE
        }
    })
}

async fn read(url: &str, params: &[(&str, &str)]) -> Result<Vec<u8>, Problem> {
    body(public_get(url, params).await?, 2 * 1024 * 1024).await
}

async fn body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, Problem> {
    if response.status() != StatusCode::OK {
        return Err(UNAVAILABLE);
    }
    // Bound untrusted metadata, including chunked responses. Never log
    // response bodies or reqwest errors containing the submitted name.
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > limit {
            return Err(UNAVAILABLE);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn json(url: &str, params: &[(&str, &str)]) -> Result<Value, Problem> {
    serde_json::from_slice(&read(url, params).await?).map_err(|_| UNAVAILABLE)
}

async fn html(url: &str) -> Result<String, Problem> {
    String::from_utf8(read(url, &[]).await?).map_err(|_| UNAVAILABLE)
}
