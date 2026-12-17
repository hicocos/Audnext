//! Fetch just the bytes under review. No background polling or second fetch on
//! installation. Signed URLs, redirects, response bodies and network errors
//! must never reach application logs or the persistent package registry.
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
};
use reqwest::{Client, redirect};
use serde::Deserialize;
use tokio::{net::lookup_host, sync::Semaphore, time::timeout};
use url::{Host, Url};

use super::{Api, Inspection, Problem, admin, bundle, command, conflict, manifest, preview};

pub(in crate::http) const TIMEOUT: Duration = Duration::from_secs(8);
static SLOTS: Semaphore = Semaphore::const_new(3);
const INVALID: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "INVALID_PLUGIN_LINK",
    "请使用公网 HTTPS 直链（443 端口），不支持账号密码、内网地址或跳转。",
);
const UNAVAILABLE: Problem = Problem::Domain(
    StatusCode::BAD_GATEWAY,
    "PLUGIN_SOURCE_UNAVAILABLE",
    "无法读取插件包，请检查证书、链接有效期和文件访问权限。",
);
const TIMED_OUT: Problem = Problem::Domain(
    StatusCode::GATEWAY_TIMEOUT,
    "PLUGIN_SOURCE_TIMEOUT",
    "读取插件包超时，请稍后再试或上传本地文件。",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    url: String,
    sha256: Option<String>,
}

pub(super) async fn inspect(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Inspection>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    drop(admin(&api, &headers, false).await?);
    let Link { url, sha256 } = command(request).await?;
    let (url, pin) = parse_link(&url)?;
    let digest = sha256.as_deref().map(bundle::checked_digest).transpose()?;
    if let (Some(a), Some(b)) = (&pin, &digest)
        && a != b
    {
        return Err(conflict(
            "PLUGIN_DIGEST_MISMATCH",
            "单独填写的 SHA-256 与直链中的摘要不一致。",
        ));
    }
    let bytes = {
        let _permit = SLOTS.try_acquire().map_err(|_| {
            Problem::Domain(
                StatusCode::TOO_MANY_REQUESTS,
                "PLUGIN_SOURCE_BUSY",
                "正在读取其他插件包，请稍后重试。",
            )
        })?;
        timeout(TIMEOUT, fetch(url))
            .await
            .map_err(|_| TIMED_OUT)??
    };
    let bundle = bundle::Bundle::read(bytes, pin.or(digest).as_deref())?;
    preview(&api, &headers, bundle).await
}

fn parse_link(value: &str) -> Result<(Url, Option<String>), Problem> {
    if value.len() > 4096
        || !value
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        || value
            .chars()
            .any(|c| super::unsafe_character(c) || c.is_whitespace() || c == '\\')
        || value[8..]
            .split(['/', '?', '#'])
            .next()
            .is_none_or(|s| s.is_empty() || s.contains('@'))
    {
        return Err(INVALID);
    }
    let mut url = Url::parse(value).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID);
    }
    match url.host().ok_or(INVALID)? {
        Host::Domain(host) => {
            if !host.contains('.')
                || host.len() > 253
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                || [
                    ".localhost",
                    ".local",
                    ".internal",
                    ".home.arpa",
                    ".onion",
                    ".lan",
                ]
                .iter()
                .any(|suffix| host.ends_with(suffix))
            {
                return Err(INVALID);
            }
        }
        Host::Ipv4(ip) if !public(ip.into()) => return Err(INVALID),
        Host::Ipv6(ip) if !public(ip.into()) => return Err(INVALID),
        _ => {}
    }
    let digest = match url.fragment() {
        None => None,
        Some(value) => {
            let hash = value.strip_prefix("sha256=").ok_or(INVALID)?;
            Some(bundle::checked_digest(hash).map_err(|_| INVALID)?)
        }
    };
    url.set_fragment(None);
    Ok((url, digest))
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
                | [168, 63, 129, 16]
        ),
        // Only native global unicast. Exclude protocol assignments, 6to4,
        // documentation space, mapped IPv4, NAT64, ULA and link-local.
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002 | 0x3fff, ..]
                )
        }
    }
}

fn network_error(err: reqwest::Error) -> Problem {
    if err.is_timeout() {
        TIMED_OUT
    } else {
        UNAVAILABLE
    }
}

async fn fetch(url: Url) -> Result<Vec<u8>, Problem> {
    let mut builder = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .connect_timeout(Duration::from_secs(4))
        .timeout(TIMEOUT);
    if let Some(host) = url.domain() {
        // Resolve once and pin the entire checked answer to this one client.
        // Use an absolute name to prevent DNS search-domain expansion.
        let addresses: Vec<SocketAddr> = lookup_host((format!("{host}.").as_str(), 443))
            .await
            .map_err(|_| UNAVAILABLE)?
            .collect();
        if addresses.is_empty() {
            return Err(UNAVAILABLE);
        }
        if addresses.iter().any(|addr| !public(addr.ip())) {
            return Err(INVALID);
        }
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    let client = builder.build().map_err(network_error)?;
    let mut response = client
        .get(url)
        .header(
            "Accept",
            "application/json, application/octet-stream, text/plain",
        )
        .header("Accept-Encoding", "identity")
        .header("User-Agent", "Audnext-Plugin-Loader")
        .send()
        .await
        .map_err(network_error)?;
    if response.status().is_redirection() {
        return Err(Problem::Domain(
            StatusCode::BAD_GATEWAY,
            "PLUGIN_SOURCE_REDIRECT",
            "该地址会跳转，请填写最终文件的 HTTPS 直链。",
        ));
    }
    if matches!(
        response.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE
    ) {
        return Err(Problem::Domain(
            StatusCode::BAD_GATEWAY,
            "PLUGIN_SOURCE_ACCESS",
            "找不到文件或链接已失效。请换用有效的临时直链，或下载到本地上传。",
        ));
    }
    if response.status() != StatusCode::OK
        || response.remote_addr().is_none_or(|a| !public(a.ip()))
        || response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v != "identity")
    {
        return Err(UNAVAILABLE);
    }
    if response
        .content_length()
        .is_some_and(|len| len > bundle::MAX_ARCHIVE_BYTES as u64)
    {
        return Err(Problem::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > bundle::MAX_ARCHIVE_BYTES - bytes.len() {
            return Err(Problem::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
        if bytes.len() > manifest::MAX_PACKAGE_BYTES && !bundle::is_archive(&bytes) {
            return Err(Problem::TooLarge);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_addresses_only() {
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "10.2.3.4",
            "100.64.0.1",
            "169.254.169.254",
            "172.31.77.1",
            "192.168.1.2",
            "198.19.1.1",
            "192.0.0.1",
            "192.0.2.7",
            "203.0.113.99",
            "224.0.1.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "2002::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "2606:4700:4700::1111"] {
            assert!(public(ip.parse().unwrap()));
        }
    }

    #[test]
    fn link_contract() {
        for link in [
            "http://example.org/a",
            "file:///tmp/package",
            "https://localhost",
            "https://a.local/",
            "https://metadata.google.internal",
            "https://x.example.org./",
            "https://2130706433/",
            "https://0x7f.0.0.1/package",
            "https://[::1]/",
            "https://127.1",
            "https://admin@example.com/",
            "https://example.org:81/",
            "https://example.org#bad",
            "https://example.org#sha256=abc",
            "https:////test.test/",
            "https://one.test/\n",
        ] {
            assert!(parse_link(link).is_err(), "{link}");
        }
        let link = "https://files.example.org/addon?sign=a%2Fb";
        let hash = "A1".repeat(32);
        let (url, digest) = parse_link(&format!("{link}#sha256={hash}")).unwrap();
        assert_eq!(url.as_str(), link);
        assert_eq!(digest.as_deref(), Some(hash.to_lowercase().as_str()));
    }
}
