//! Admin-only version information. Only the API process contacts GitHub.
use std::cmp::Ordering;
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, watch};

use super::{Problem, Runtime, accounts::admin, auth::Api};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/hicocos/Audnext/releases/latest";
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
pub(super) const TIMEOUT: Duration = Duration::from_secs(6);
const MAX_RESPONSE: usize = 256 * 1024;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/version", get(version))
        .route("/api/v1/admin/version/check", post(check))
}

async fn version(State(api): State<Api>, headers: HeaderMap) -> Result<Json<VersionInfo>, Problem> {
    admin(&api, &headers, false).await?;
    Ok(Json(api.runtime.0.releases.snapshot()))
}

async fn check(State(api): State<Api>, headers: HeaderMap) -> Result<Json<VersionInfo>, Problem> {
    // Release the database connection before waiting for an external request.
    admin(&api, &headers, true).await?;
    Ok(Json(api.runtime.0.releases.refresh(fetch()).await))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Checking,
    UpToDate,
    UpdateAvailable,
    Ahead,
    Unavailable,
}

#[derive(Clone, Serialize)]
struct Release {
    version: Version,
    published_at: DateTime<Utc>,
    notes: String,
}

#[derive(Clone, Serialize)]
struct VersionInfo {
    current_version: &'static str,
    status: Status,
    checked_at: Option<DateTime<Utc>>,
    latest: Option<Release>,
}

fn compare(current: &Version, latest: &Version) -> Status {
    match current.cmp_precedence(latest) {
        Ordering::Less => Status::UpdateAvailable,
        Ordering::Equal => Status::UpToDate,
        Ordering::Greater => Status::Ahead,
    }
}

#[derive(Default)]
pub(super) struct Checker(Mutex<Option<(Instant, VersionInfo)>>);

impl Checker {
    // A slow or unavailable release feed must never block the overview.
    fn snapshot(&self) -> VersionInfo {
        self.0
            .try_lock()
            .ok()
            .and_then(|cache| cache.as_ref().map(|(_, info)| info.clone()))
            .unwrap_or(VersionInfo {
                current_version: CURRENT,
                status: Status::Checking,
                checked_at: None,
                latest: None,
            })
    }

    async fn refresh(&self, request: impl Future<Output = Option<Release>>) -> VersionInfo {
        let started = Instant::now();
        let mut cache = self.0.lock().await;
        // Manual checks that overlap another check can share its result.
        if let Some((finished, info)) = cache.as_ref()
            && *finished >= started
        {
            return info.clone();
        }
        let latest = request.await;
        let current = Version::parse(CURRENT).expect("Cargo package version");
        let info = VersionInfo {
            current_version: CURRENT,
            status: latest
                .as_ref()
                .map_or(Status::Unavailable, |r| compare(&current, &r.version)),
            checked_at: Some(Utc::now()),
            latest,
        };
        *cache = Some((Instant::now(), info.clone()));
        info
    }
}

fn parse_release(body: &[u8]) -> Option<Release> {
    #[derive(Deserialize)]
    struct GitHubRelease {
        tag_name: String,
        draft: bool,
        prerelease: bool,
        published_at: DateTime<Utc>,
        body: Option<String>,
    }
    let release: GitHubRelease = serde_json::from_slice(body).ok()?;
    let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
    if release.draft || release.prerelease || !version.pre.is_empty() || !version.build.is_empty() {
        return None;
    }
    Some(Release {
        version,
        published_at: release.published_at,
        notes: release.body.unwrap_or_default(),
    })
}

async fn fetch() -> Option<Release> {
    let client = reqwest::Client::builder()
        .user_agent("Audnext")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(TIMEOUT)
        .build()
        .ok()?;
    let mut response = client
        .get(LATEST)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_RESPONSE {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_release(&bytes)
}

pub(crate) async fn run(runtime: Runtime, mut closed: watch::Receiver<bool>) -> anyhow::Result<()> {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = closed.changed() => return Ok(()),
            _ = async {
                interval.tick().await;
                runtime.0.releases.refresh(fetch()).await;
            } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stable() -> serde_json::Value {
        json!({
            "tag_name": "v0.2.10",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-22T02:34:59Z",
            "body": "## 更新\n- 书单选集",
            "html_url": "https://example.org/untrusted"
        })
    }

    #[test]
    fn only_published_stable_tags_are_accepted() {
        let parse = |value: serde_json::Value| parse_release(&serde_json::to_vec(&value).unwrap());
        let release = parse(stable()).unwrap();
        assert_eq!(release.version, Version::new(0, 2, 10));
        assert_eq!(release.notes, "## 更新\n- 书单选集");
        let mut without_notes = stable();
        without_notes["body"] = json!(null);
        assert!(parse(without_notes).unwrap().notes.is_empty());
        for (field, value) in [
            ("draft", json!(true)),
            ("prerelease", json!(true)),
            ("tag_name", json!("v0.3.0-rc.1")),
            ("tag_name", json!("v0.3.0+local")),
            ("tag_name", json!("0.2.10")),
            ("tag_name", json!("v1.2")),
            ("published_at", json!(null)),
        ] {
            let mut invalid = stable();
            invalid[field] = value;
            assert!(parse(invalid).is_none());
        }
        assert!(parse_release(b"invalid").is_none());
    }

    #[test]
    fn compares_semver_including_prereleases_and_ignoring_build_metadata() {
        let latest = Version::new(0, 2, 10);
        for (local, expected) in [
            ("0.2.9", Status::UpdateAvailable),
            ("0.2.10-rc.1", Status::UpdateAvailable),
            ("0.2.10+custom", Status::UpToDate),
            ("0.2.10", Status::UpToDate),
            ("0.3.0", Status::Ahead),
        ] {
            assert_eq!(compare(&Version::parse(local).unwrap(), &latest), expected);
        }
    }

    #[tokio::test]
    async fn concurrent_checks_share_work_and_failure_keeps_the_current_version() {
        let checker = Checker::default();
        let first = checker.snapshot();
        assert_eq!(first.current_version, CURRENT);
        assert!(first.checked_at.is_none());
        assert_eq!(first.status, Status::Checking);

        let (automatic, manual) = tokio::join!(
            biased;
            checker.refresh(async {
                tokio::task::yield_now().await;
                assert_eq!(checker.snapshot().status, Status::Checking);
                parse_release(&serde_json::to_vec(&stable()).unwrap())
            }),
            checker.refresh(async { panic!("duplicate request") }),
        );
        assert_eq!(automatic.checked_at, manual.checked_at);
        assert_eq!(checker.snapshot().checked_at, manual.checked_at);
        assert!(manual.latest.is_some());
        checker.refresh(async { None }).await;
        let failed = checker.snapshot();
        assert_eq!(failed.status, Status::Unavailable);
        assert_eq!(failed.current_version, CURRENT);
        assert!(failed.latest.is_none());
        assert!(failed.checked_at.is_some());
    }
}
