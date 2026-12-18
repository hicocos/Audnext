//! Registration hints are independent of authentication. Only a verified
//! password login can use them, and the database always checks the owner.
use super::{
    Api, Problem, REFRESH_COOKIE, REFRESH_HEADER, audiobookshelf_credential, cookie, single_header,
};
use crate::pg::identity::{self, AbsDevice};
use axum::{
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};
use serde::Deserialize;
use uuid::Uuid;

const DEVICE_COOKIE: &str = "__Secure-audnext-abs-device";

#[derive(Deserialize)]
pub(super) struct DeviceInfo {
    #[serde(rename = "deviceId", alias = "device_id")]
    device_id: Option<String>,
}

pub(super) fn identify(
    api: &Api,
    user: Uuid,
    headers: &HeaderMap,
    submitted: Option<&str>,
    info: Option<DeviceInfo>,
    allow_cookie: bool,
) -> Result<AbsDevice, Problem> {
    let mut id = None;
    for value in [
        submitted,
        info.as_ref().and_then(|v| v.device_id.as_deref()),
        single_header(headers, header::HeaderName::from_static("x-device-id"))?,
        single_header(headers, header::HeaderName::from_static("x-abs-device-id"))?,
    ]
    .into_iter()
    .flatten()
    {
        let value = value.trim();
        if value.is_empty()
            || value.len() > 256
            || value.chars().any(char::is_control)
            || id.is_some_and(|prior| prior != value)
        {
            return Err(Problem::InvalidFields);
        }
        id = Some(value);
    }
    if let Some(id) = id {
        return Ok(AbsDevice::Installation(identity::digest(&format!(
            "abs-installation:{user}:{id}"
        ))));
    }
    if allow_cookie
        && let Some(value) = cookie(headers, DEVICE_COOKIE)?
        && let Ok(id) = Uuid::parse_str(value)
    {
        return Ok(AbsDevice::Remembered(id));
    }
    let refresh = match single_header(headers, REFRESH_HEADER)? {
        None if allow_cookie => cookie(headers, REFRESH_COOKIE)?,
        value => value,
    };
    if let Some(value) = refresh
        && let Ok(previous) = audiobookshelf_credential(value)
    {
        return Ok(AbsDevice::Refresh(previous.hash));
    }
    if let Ok(previous) = api.credential(headers, false, true) {
        return Ok(AbsDevice::Access(previous.hash));
    }
    Ok(AbsDevice::Shared)
}

pub(super) fn set_cookie(response: &mut Response, id: Option<Uuid>, age: i64) {
    let id = id.map(|v| v.to_string()).unwrap_or_default();
    let mut value = HeaderValue::from_str(&format!(
        "{DEVICE_COOKIE}={id}; Path=/abs/login; Max-Age={age}; Secure; HttpOnly; SameSite=Strict"
    ))
    .expect("generated device cookie");
    value.set_sensitive(true);
    response.headers_mut().append(header::SET_COOKIE, value);
}
