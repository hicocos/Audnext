//! Optional declarative restrictions. A policy can only narrow the native
//! authorization checks. Look it up locally for every protected request so
//! revocation is coherent across processes and independent of the package URL.
use axum::http::{HeaderMap, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction, types::Json};
use url::Url;
use uuid::Uuid;

use super::{AppChannel, Problem, plugin_packages::unsafe_character};
use crate::pg::{self, identity::Principal};

#[derive(Debug, Deserialize, Serialize, Copy, Clone, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Channel {
    Web,
    PublicApi,
    App,
    BoundApp,
    Audiobookshelf,
}

impl Channel {
    pub fn native(app: Option<&AppChannel>, headers: &HeaderMap, principal: &Principal) -> Self {
        if !headers.contains_key(header::AUTHORIZATION) {
            return Self::Web;
        }
        if app.is_none() {
            return Self::PublicApi;
        }
        // Only the private Unix socket is trusted. Nginx replaces the header
        // with the complete subject of the verified client certificate. Match
        // a single canonical CN, never a user-supplied device ID or substring.
        let mut names = headers.get_all("x-audiobook-client-dn").iter();
        if let Some(value) = names.next()
            && names.next().is_none()
            && *value == format!("CN={}", principal.device_id)
        {
            return Self::BoundApp;
        }
        Self::App
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::PublicApi => "public_api",
            Self::App => "app",
            Self::BoundApp => "bound_app",
            Self::Audiobookshelf => "audiobookshelf",
        }
    }

    fn included(self, allowed: &[Self]) -> bool {
        allowed.contains(&self) || (self == Self::BoundApp && allowed.contains(&Self::App))
    }

    pub async fn playback(self, conn: &mut PgConnection) -> Result<bool, Problem> {
        match active(conn).await? {
            None => Ok(false),
            Some(policy) if self.included(&policy.playback) => Ok(policy.active_session),
            Some(_) => Err(RESTRICTED),
        }
    }

    pub async fn allows_download(self, conn: &mut PgConnection) -> Result<bool, Problem> {
        Ok(active(conn)
            .await?
            .is_none_or(|p| self.included(&p.download)))
    }

    pub async fn download(self, conn: &mut PgConnection) -> Result<(), Problem> {
        if !self.allows_download(conn).await? {
            return Err(RESTRICTED);
        }
        Ok(())
    }

    pub async fn apply_to_item(
        self,
        conn: &mut PgConnection,
        item: &mut Value,
        can_play: bool,
    ) -> Result<(), Problem> {
        let policy = active(conn).await?;
        if !can_play || policy.as_ref().is_some_and(|p| !self.included(&p.playback)) {
            item["permissions"]["play"] = json!(false);
        }
        if policy.is_some_and(|p| !self.included(&p.download)) {
            item["permissions"]["download"] = json!(false);
        }
        Ok(())
    }
}

const RESTRICTED: Problem = Problem::Domain(
    StatusCode::FORBIDDEN,
    "MEDIA_CHANNEL_RESTRICTED",
    "本站未向当前客户端开放此音频功能。",
);

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    playback: Vec<Channel>,
    download: Vec<Channel>,
    active_session: bool,
    message: String,
}

#[derive(Serialize)]
pub(super) struct Expansion {
    playback: Vec<Channel>,
    download: Vec<Channel>,
    removes_session_check: bool,
}

impl Policy {
    pub fn valid(&self) -> bool {
        let unique = |items: &[Channel]| {
            items.len() <= 4
                && items
                    .iter()
                    .enumerate()
                    .all(|(i, channel)| !items[..i].contains(channel))
                && !(items.contains(&Channel::App) && items.contains(&Channel::BoundApp))
        };
        unique(&self.playback)
            && unique(&self.download)
            && !self.playback.contains(&Channel::PublicApi)
            && valid_message(&self.message)
    }

    fn allowed(channels: &[Channel]) -> Vec<&'static str> {
        [
            Channel::Web,
            Channel::PublicApi,
            Channel::App,
            Channel::BoundApp,
            Channel::Audiobookshelf,
        ]
        .into_iter()
        .filter(|c| c.included(channels))
        .map(Channel::name)
        .collect()
    }

    pub fn effective(&self, settings: &Settings) -> Self {
        let mut policy = self.clone();
        if settings.downloads_disabled {
            policy.download.clear();
        }
        policy
    }

    pub fn allows_web(&self) -> bool {
        Channel::Web.included(&self.playback)
    }

    pub fn narrows_playback(&self, before: &Self) -> bool {
        before.playback.iter().any(|c| !c.included(&self.playback))
    }

    pub fn expansion(&self, before: &Self) -> Option<Expansion> {
        let added = |old: &[Channel], new: &[Channel]| {
            new.iter()
                .copied()
                .filter(|c| !c.included(old))
                .collect::<Vec<_>>()
        };
        let change = Expansion {
            playback: added(&before.playback, &self.playback),
            download: added(&before.download, &self.download),
            removes_session_check: before.active_session
                && !self.active_session
                && !self.playback.is_empty(),
        };
        (change.removes_session_check || !change.playback.is_empty() || !change.download.is_empty())
            .then_some(change)
    }

    pub async fn recent_playback(&self, conn: &mut PgConnection) -> Result<bool, Problem> {
        // Only a listening event for a server-assigned channel counts. Login or
        // session creation alone does not show that the device could play.
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT FROM playback_events e
               JOIN playback_sessions s ON s.session_id=e.session_id AND s.user_id=e.user_id
               JOIN devices d ON d.device_id=s.device_id AND d.user_id=e.user_id
               WHERE e.entry IS NOT NULL AND e.committed_at >= now() - interval '24 hours'
                 AND s.media_channel=ANY($1) AND d.revoked_at IS NULL AND d.removed_at IS NULL
            )",
        )
        .bind(Self::allowed(&self.playback))
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?)
    }

    pub async fn impact(&self, conn: &mut PgConnection, listener: bool) -> Result<Value, Problem> {
        let (sessions, leases, transfers): (i64, i64, i64) = sqlx::query_as(
            "SELECT
               (SELECT count(*) FROM playback_sessions
                 WHERE NOT closed AND active_until>now() AND sync_deadline_at>now()
                   AND (media_channel IS NULL OR media_channel<>ALL($1))),
               (SELECT count(*) FROM download_leases
                 WHERE expires_at>now() AND (media_channel IS NULL OR media_channel<>ALL($2))),
               (SELECT count(*) FROM download_transfers)",
        )
        .bind(Self::allowed(&self.playback))
        .bind(Self::allowed(&self.download))
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
        let recent = self.recent_playback(conn).await?;
        Ok(json!({
            "web_playback": self.allows_web(),
            "web_download": Channel::Web.included(&self.download),
            "sessions_to_close": sessions,
            "leases_to_release": leases,
            "active_transfers": transfers,
            "recent_playback": recent,
            "needs_confirmation": !self.allows_web() && (!listener || !recent),
        }))
    }

    pub async fn retire_sessions(&self, tx: &mut Transaction<'_, Postgres>) -> Result<(), Problem> {
        sqlx::query(
            "UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
             WHERE NOT closed AND (media_channel IS NULL OR media_channel<>ALL($1))",
        ).bind(Self::allowed(&self.playback)).execute(&mut **tx).await.map_err(pg::Error::from)?;
        // Release reservations for disallowed resumable downloads. Transfers
        // already in flight still count until the edge reports completion.
        sqlx::query(
            "DELETE FROM download_leases WHERE media_channel IS NULL OR media_channel<>ALL($1)",
        )
        .bind(Self::allowed(&self.download))
        .execute(&mut **tx)
        .await
        .map_err(pg::Error::from)?;
        Ok(())
    }
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= limit
        && !text.chars().any(unsafe_character)
}

fn valid_message(text: &str) -> bool {
    valid_text(text, 100)
}

#[derive(Clone, Default, Deserialize, Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum QrMode {
    #[default]
    Download,
    Book,
    None,
}

impl QrMode {
    fn is_default(&self) -> bool {
        *self == Self::Download
    }
}

#[derive(Clone, Default, Deserialize, Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum HomeAction {
    #[default]
    Details,
    App,
}

impl HomeAction {
    fn is_default(&self) -> bool {
        *self == Self::Details
    }
}

// URLs can be entered only by the local operator. Never publish a remote
// package author's links or embed any authorization data in those links.
#[derive(Clone, Default, Deserialize, Serialize, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Settings {
    message: String,
    open_url: String,
    download_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    open_label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    download_label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    android_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    ios_url: String,
    #[serde(skip_serializing_if = "QrMode::is_default")]
    qr_mode: QrMode,
    #[serde(skip_serializing_if = "HomeAction::is_default")]
    home_action: HomeAction,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub downloads_disabled: bool,
}

impl Settings {
    pub fn merge(&mut self, previous: &Self, supplied: &serde_json::Map<String, Value>) {
        if supplied.len() == 1 && supplied.contains_key("downloads_disabled") {
            // A download switch never changes the reader-facing notice.
            *self = Self {
                downloads_disabled: self.downloads_disabled,
                ..previous.clone()
            };
            return;
        }
        if !supplied.contains_key("downloads_disabled") {
            self.downloads_disabled = previous.downloads_disabled;
        }
        // An open tab from the original console always sends exactly these
        // three fields. The current editor sends every notice field to reset
        // optional values explicitly.
        if supplied.len() == 3
            && ["message", "open_url", "download_url"]
                .iter()
                .all(|k| supplied.contains_key(*k))
        {
            *self = Self {
                message: std::mem::take(&mut self.message),
                open_url: std::mem::take(&mut self.open_url),
                download_url: std::mem::take(&mut self.download_url),
                ..previous.clone()
            };
            if self.open_url.is_empty() && self.qr_mode == QrMode::Book {
                self.qr_mode = QrMode::Download;
            }
        }
    }

    pub fn valid(&self) -> bool {
        (self.message.is_empty() || valid_message(&self.message))
            && (self.description.is_empty() || valid_text(&self.description, 180))
            && [&self.open_label, &self.download_label]
                .iter()
                .all(|label| label.is_empty() || valid_text(label, 12))
            && valid_url(&self.open_url, true)
            && [&self.download_url, &self.ios_url, &self.android_url]
                .iter()
                .all(|url| valid_url(url, false))
            && (self.qr_mode != QrMode::Book || !self.open_url.is_empty())
    }
}

fn valid_url(value: &str, template: bool) -> bool {
    if value.is_empty() {
        return true;
    }
    if value.len() > 1024
        || !value.starts_with("https://")
        || value
            .chars()
            .any(|c| unsafe_character(c) || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let authority = value[8..].split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', '{', '}']) {
        return false;
    }
    let expanded = if template {
        value.replacen("{item_id}", &Uuid::nil().to_string(), 1)
    } else {
        value.to_owned()
    };
    !expanded.contains(['{', '}'])
        && Url::parse(&expanded).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                // These links are public. Catch common accidental pastes of
                // private download credentials before publishing them.
                && ![url.query(), url.fragment()].into_iter().flatten()
                    .flat_map(|part| part.split('?'))
                    .flat_map(|part| url::form_urlencoded::parse(part.as_bytes()))
                    .any(|(key, _)| matches!(
                        key.to_ascii_lowercase().as_str(),
                        "access_token" | "refresh_token" | "id_token" | "token" | "password" | "api_key" | "apikey"
                        | "signature" | "sig" | "x-amz-signature" | "x-goog-signature"
                    ))
        })
}

// The matching partial unique index allows at most one active policy.
// A missing row means no extra restrictions. Malformed rows and database
// errors must propagate, never fall back to the unrestricted case.
async fn active(conn: &mut PgConnection) -> Result<Option<Policy>, Problem> {
    let row: Option<(Json<Policy>, Json<bool>)> = sqlx::query_as(
        "SELECT manifest->'media', COALESCE(settings->'downloads_disabled', 'false'::jsonb)
           FROM plugin_packages WHERE enabled AND manifest->'schema_version'='2'::jsonb",
    )
    .fetch_optional(conn)
    .await
    .map_err(pg::Error::from)?;
    let Some((Json(mut policy), Json(disabled))) = row else {
        return Ok(None);
    };
    if !policy.valid() {
        return Err(Problem::Unavailable("media_policy"));
    }
    if disabled {
        policy.download.clear();
    }
    Ok(Some(policy))
}

pub(super) async fn site(conn: &mut PgConnection, site: &mut Value) -> Result<(), Problem> {
    let row: Option<(Json<Policy>,Json<Settings>)> = sqlx::query_as(
        "SELECT manifest->'media',settings FROM plugin_packages WHERE enabled AND manifest->'schema_version'='2'::jsonb"
    ).fetch_optional(conn).await.map_err(pg::Error::from)?;
    if let Some((Json(policy), Json(mut settings))) = row {
        if !policy.valid() {
            return Err(Problem::Unavailable("media_policy"));
        }
        let playback = policy.allows_web();
        site["web_playback"] = json!(playback);
        site["web_download"] =
            json!(!settings.downloads_disabled && Channel::Web.included(&policy.download));
        if !playback {
            // Older installations may predate validation of credentials in
            // links. Keep invalid saved values private until an admin edits
            // them. Never let a notice change the effective restrictions.
            if !settings.valid() {
                settings = Settings::default();
            }
            settings.downloads_disabled = false;
            if settings.message.is_empty() {
                settings.message = policy.message;
            }
            site["media_notice"] = json!(settings);
        }
    }
    Ok(())
}

// Take after the account lock, before creating a session or admitting a
// download. Plugin changes use the corresponding exclusive registry lock.
pub(super) async fn lock(tx: &mut Transaction<'_, Postgres>) -> Result<(), Problem> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared(6064872032)")
        .execute(&mut **tx)
        .await
        .map_err(pg::Error::from)?;
    Ok(())
}
