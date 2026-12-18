use std::{env, fs, net::SocketAddr, os::unix::fs::OpenOptionsExt, time::Duration};

use anyhow::{Context, Result, ensure};
use url::Url;

pub(crate) fn secret_key(name: &str) -> Result<Option<[u8; 32]>> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::{fs::OpenOptions, io::Read, os::unix::fs::PermissionsExt};

    let Some(path) = std::env::var_os(name) else {
        return Ok(None);
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| anyhow::anyhow!("could not open {name}"))?;
    let metadata = file
        .metadata()
        .map_err(|_| anyhow::anyhow!("could not inspect {name}"))?;
    anyhow::ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o037 == 0,
        "{name} must be a restricted regular file"
    );
    let mut contents = String::new();
    file.take(256)
        .read_to_string(&mut contents)
        .map_err(|_| anyhow::anyhow!("could not read {name}"))?;
    let invalid = || anyhow::anyhow!("{name} must contain a base64url 32-byte key");
    anyhow::ensure!(contents.len() < 256, "{name} is too large");
    let raw = URL_SAFE_NO_PAD
        .decode(contents.trim())
        .map_err(|_| invalid())?;
    Ok(Some(raw.try_into().map_err(|_| invalid())?))
}

#[derive(Clone)]
pub struct Budget {
    pub max_connections: u32,
    pub reserved: u32,
    pub api_instances: u32,
    pub worker_instances: u32,
    pub api_connections: u32,
    pub worker_connections: u32,
}

impl Budget {
    pub fn assigned(&self) -> u32 {
        self.api_instances * self.api_connections + self.worker_instances * self.worker_connections
    }
}

#[derive(Clone)]
pub struct Config {
    pub budget: Budget,
    pub acquire: Duration,
    pub statement: Duration,
    pub lock: Duration,
    pub request: Duration,
    pub drain: Duration,
    pub drain_notice: Duration,
    pub queue: Duration,
    pub probe_interval: Duration,
    pub probe_backoff_max: Duration,
    pub inflight: usize,
    pub waiting: usize,
    pub password_jobs: usize,
    pub thumbnail_prebuild: bool,
    pub thumbnail_memory_bytes: usize,
    pub body_limit: usize,
    pub retry_after: u32,
    pub access_ttl: u32,
    pub refresh_ttl: u32,
    pub operations_retention: bool,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let budget = Budget {
            max_connections: number("AB_DB_MAX_CONNECTIONS", 30, 4, 10_000)?,
            reserved: number("AB_DB_RESERVED", 6, 3, 10_000)?,
            api_instances: number("AB_API_INSTANCES", 1, 1, 100)?,
            worker_instances: number("AB_WORKER_INSTANCES", 1, 1, 100)?,
            api_connections: number("AB_API_DB_CONNECTIONS", 8, 1, 1_000)?,
            worker_connections: number("AB_WORKER_DB_CONNECTIONS", 2, 1, 1_000)?,
        };
        ensure!(
            budget.assigned() + budget.reserved <= budget.max_connections,
            "API/worker instance allocations plus reserve exceed AB_DB_MAX_CONNECTIONS"
        );
        let config = Self {
            budget,
            acquire: millis("AB_DB_ACQUIRE_MS", 350, 10, 10_000)?,
            statement: millis("AB_DB_STATEMENT_MS", 1_000, 50, 30_000)?,
            lock: millis("AB_DB_LOCK_MS", 600, 10, 30_000)?,
            request: millis("AB_HTTP_REQUEST_MS", 2_500, 100, 60_000)?,
            drain: millis("AB_DRAIN_MS", 4_000, 200, 65_000)?,
            drain_notice: millis("AB_DRAIN_NOTICE_MS", 250, 50, 5_000)?,
            queue: millis("AB_HTTP_QUEUE_MS", 100, 5, 5_000)?,
            probe_interval: millis("AB_WORKER_PROBE_MS", 500, 50, 10_000)?,
            probe_backoff_max: millis("AB_WORKER_BACKOFF_MAX_MS", 4_000, 50, 60_000)?,
            inflight: number("AB_HTTP_INFLIGHT", 64, 1, 1_000)? as usize,
            waiting: number("AB_HTTP_WAITING", 16, 0, 1_000)? as usize,
            password_jobs: number("AB_PASSWORD_JOBS", 2, 1, 32)? as usize,
            thumbnail_prebuild: number("AB_THUMBNAIL_PREBUILD", 1, 0, 1)? == 1,
            thumbnail_memory_bytes: number("AB_THUMBNAIL_MEMORY_MIB", 128, 0, 1024)? as usize
                * 1024
                * 1024,
            body_limit: number("AB_HTTP_BODY_BYTES", 262_144, 1_024, 262_144)? as usize,
            retry_after: number("AB_RETRY_AFTER_SECONDS", 1, 1, 3_600)?,
            access_ttl: number("AB_ACCESS_SECONDS", 900, 1, 900)?,
            refresh_ttl: number("AB_FAMILY_SECONDS", 2_592_000, 2, 2_592_000)?,
            operations_retention: number("AB_OPERATIONS_RETENTION", 0, 0, 1)? == 1,
        };
        ensure!(
            config.lock <= config.statement
                && config.acquire + config.statement + config.queue < config.request
                && config.request + config.drain_notice <= config.drain
                && config.probe_interval <= config.probe_backoff_max
                && config.access_ttl < config.refresh_ttl,
            "AB time budgets are inconsistent"
        );
        Ok(config)
    }
}

pub fn database_url(role: &str) -> Result<String> {
    let name = format!("AB_{role}_DATABASE_URL");
    let file = format!("{name}_FILE");
    match (optional(&name)?, optional(&file)?) {
        (Some(url), None) => Ok(url),
        (None, Some(path)) => {
            // Secret mounts may use symlinks. Check the opened file and do
            // not wait on pipes or buffer an unbounded file during startup.
            let bytes = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .and_then(|input| crate::local_file::read_handle(input, 128 * 1024))
                .map_err(|_| anyhow::anyhow!("could not read {file}"))?;
            let url = std::str::from_utf8(&bytes).map_err(|_| anyhow::anyhow!("invalid {file}"))?;
            Ok(url.trim_end_matches(['\r', '\n']).to_owned())
        }
        _ => anyhow::bail!("set exactly one of {name} and {file}"),
    }
}

pub(crate) fn http_listener() -> Result<bool> {
    Ok(number("AB_HTTP_ONLY", 0, 0, 1)? == 1)
}

pub fn origin() -> Result<String> {
    let origin = env::var("AB_PUBLIC_ORIGIN").context("set AB_PUBLIC_ORIGIN")?;
    let parsed = Url::parse(&origin).context("AB_PUBLIC_ORIGIN is invalid")?;
    ensure!(
        (parsed.scheme() == "https" || (http_listener()? && parsed.scheme() == "http"))
            && parsed.origin().ascii_serialization() == origin
            && origin.len() <= 512,
        "AB_PUBLIC_ORIGIN must be a canonical site origin without a trailing slash (HTTPS unless AB_HTTP_ONLY=1)"
    );
    Ok(origin)
}

pub fn listen(name: &str, default: &str) -> Result<SocketAddr> {
    optional(name)?
        .unwrap_or_else(|| default.to_owned())
        .parse()
        .with_context(|| format!("{name} must be an IP and port"))
}

fn optional(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => anyhow::bail!("{name} must be UTF-8"),
    }
}

pub(crate) fn number(name: &str, default: u32, low: u32, high: u32) -> Result<u32> {
    let value = match optional(name)? {
        Some(value) => value
            .parse::<u32>()
            .map_err(|_| anyhow::anyhow!("{name} must be an integer"))?,
        None => default,
    };
    ensure!(
        (low..=high).contains(&value),
        "{name} must be in {low}..={high}"
    );
    Ok(value)
}

pub(crate) fn millis(name: &str, default: u32, low: u32, high: u32) -> Result<Duration> {
    Ok(Duration::from_millis(
        number(name, default, low, high)?.into(),
    ))
}
