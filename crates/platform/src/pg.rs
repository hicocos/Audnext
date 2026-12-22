pub mod accounts;
pub mod catalog;
pub mod identity;
pub mod jobs;
pub(crate) mod notifications;
pub(crate) mod operations;
pub mod playback;
pub(crate) mod plugins;
pub(crate) mod reader_email;
pub(crate) mod requests;
pub(crate) mod telegram;
pub(crate) mod transfers;

use std::{
    borrow::Cow,
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use sqlx::{
    ConnectOptions, Connection, PgConnection, PgPool, Postgres,
    migrate::{Migrate, Migration, MigrationType, Migrator},
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::time::timeout;

use crate::{
    config::{self, Config},
    metrics::Metrics,
};

static MIGRATOR: LazyLock<Migrator> = LazyLock::new(|| {
    let sections: &[(i64, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/migrations.rs"));
    let migrations = sections
        .iter()
        .map(|&(version, description, sql)| {
            Migration::new(
                version,
                description.into(),
                MigrationType::Simple,
                sql.into(),
                false,
            )
        })
        .collect();
    Migrator {
        migrations: Cow::Owned(migrations),
        ..Migrator::DEFAULT
    }
});

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    Schema,
    Privileges,
    MediaStore,
    Credentials,
    MembershipExpired,
    TelegramRequired,
    TelegramCommunity,
    TelegramBound,
    TelegramExpired,
    EmailRestricted,
    Quota(&'static str, i64, u32),
    Maintenance,
    Conflict,
    Forbidden,
    Reused,
    Revision(i64),
    Capacity,
    DerivedCapacity,
    Probe,
    Scan(&'static str),
    Missing,
    Entropy,
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl Error {
    pub fn category(&self) -> &'static str {
        match self {
            Self::Database(sqlx::Error::PoolTimedOut) => "pool_timeout",
            Self::Database(sqlx::Error::Database(error)) => match error.code().as_deref() {
                Some("55P03") => "lock_timeout",
                Some("57014") => "statement_timeout",
                Some("42P01" | "42703") => "schema",
                Some(_) | None => "database",
            },
            Self::Database(_) => "connection",
            Self::Schema => "schema",
            Self::MediaStore => "track_store",
            Self::Privileges => "database_privileges",
            Self::Quota(reason, _, _) => reason,
            Self::Maintenance => "maintenance",
            Self::Credentials
            | Self::TelegramRequired
            | Self::TelegramCommunity
            | Self::TelegramBound
            | Self::TelegramExpired
            | Self::MembershipExpired
            | Self::EmailRestricted
            | Self::Conflict
            | Self::Forbidden
            | Self::Reused
            | Self::Revision(_)
            | Self::Missing => "expected",
            Self::Capacity => "scan_queue",
            Self::DerivedCapacity => "transcode_queue",
            Self::Probe => "ffprobe",
            Self::Scan(_) => "scan_io",
            Self::Entropy => "entropy",
        }
    }
}

#[derive(Clone)]
pub struct Pg {
    pool: PgPool,
    acquire_timeout: Duration,
    metrics: Metrics,
    verify_api_grants: bool,
}

impl Pg {
    pub fn new(
        role: &str,
        name: &'static str,
        max: u32,
        config: &Config,
        metrics: Metrics,
    ) -> Result<Self> {
        let options = connection_options(role, name)?.options([
            // These are short, deadline-bound OLTP statements. Compiling a
            // catalog query with many optional filters can otherwise consume
            // the entire statement budget before PostgreSQL returns a row.
            ("jit", "off".to_owned()),
            (
                "statement_timeout",
                format!("{}ms", config.statement.as_millis()),
            ),
            ("lock_timeout", format!("{}ms", config.lock.as_millis())),
            (
                "idle_in_transaction_session_timeout",
                format!("{}ms", config.request.as_millis()),
            ),
        ]);
        let budget = config.budget.clone();
        // An active scan can queue behind one background statement on the same
        // worker pool. Give that wait a single deadline without losing its place.
        let pool_timeout = if role == "WORKER" {
            config.acquire + config.statement
        } else {
            config.acquire
        };
        let pool = PgPoolOptions::new()
            .max_connections(max)
            .acquire_timeout(pool_timeout)
            .after_connect(move |conn, _| {
                let budget = budget.clone();
                Box::pin(async move {
                    let (max, reserved, superuser_reserved, version): (i32, i32, i32, i32) =
                        sqlx::query_as(
                            "SELECT current_setting('max_connections')::int,
                                    current_setting('reserved_connections')::int,
                                    current_setting('superuser_reserved_connections')::int,
                                    current_setting('server_version_num')::int",
                        )
                        .fetch_one(conn)
                        .await?;
                    if version / 10_000 != 17
                        || budget.max_connections > max as u32
                        || budget.reserved < (reserved + superuser_reserved) as u32 + 3
                    {
                        return Err(sqlx::Error::Configuration(
                            "PostgreSQL version or connection budget mismatch".into(),
                        ));
                    }
                    Ok(())
                })
            })
            .connect_lazy_with(options);
        metrics.pool_limit.set(max.into());
        Ok(Self {
            pool,
            acquire_timeout: config.acquire,
            metrics,
            verify_api_grants: role == "API",
        })
    }

    pub async fn acquire(&self) -> Result<PoolConnection<Postgres>, Error> {
        self.acquire_with_timeout(self.acquire_timeout).await
    }

    pub(crate) async fn acquire_for_scan(&self) -> Result<PoolConnection<Postgres>, Error> {
        self.acquire_with_timeout(self.pool.options().get_acquire_timeout())
            .await
    }

    async fn acquire_with_timeout(
        &self,
        budget: Duration,
    ) -> Result<PoolConnection<Postgres>, Error> {
        let started = Instant::now();
        let result = timeout(budget, self.pool.acquire())
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
            .map_err(Error::from);
        self.metrics.acquire(category(&result), started.elapsed());
        result
    }

    pub async fn measure<T>(
        &self,
        name: &'static str,
        query: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let started = Instant::now();
        let result = query.await;
        self.metrics.sql(name, category(&result), started.elapsed());
        result
    }

    pub(crate) fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub fn report_pool(&self) {
        self.metrics.pool_size.set(self.pool.size().into());
        self.metrics.pool_idle.set(self.pool.num_idle() as i64);
    }

    pub async fn ready(&self) -> Result<(), Error> {
        let mut conn = self.acquire().await?;
        self.measure("readiness", async {
            validate_ledger(&mut conn).await?;
            let grants = if self.verify_api_grants {
                include_str!("../queries/api_privileges.sql")
            } else {
                include_str!("../queries/worker_privileges.sql")
            };
            let allowed: bool = sqlx::query_scalar(grants).fetch_one(&mut *conn).await?;
            if !allowed {
                return Err(Error::Privileges);
            }
            if self.verify_api_grants && !plugins::registered(&mut conn).await? {
                return Err(Error::Schema);
            }
            Ok(())
        })
        .await
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

fn category<T>(result: &Result<T, Error>) -> &'static str {
    result.as_ref().map_or_else(Error::category, |_| "ok")
}

fn connection_options(role: &str, application_name: &str) -> Result<PgConnectOptions> {
    let url = config::database_url(role)?;
    let parsed =
        url::Url::parse(&url).map_err(|_| anyhow::anyhow!("invalid {role} database URL"))?;
    ensure!(
        matches!(parsed.scheme(), "postgres" | "postgresql")
            && parsed.query_pairs().all(|(name, _)| matches!(
                name.as_ref(),
                "sslmode" | "sslrootcert" | "sslcert" | "sslkey"
            )),
        "unsupported {role} database URL scheme or query parameters"
    );
    let options = url
        .parse::<PgConnectOptions>()
        .map_err(|_| anyhow::anyhow!("invalid {role} database options"))?;
    Ok(options
        .application_name(application_name)
        .options([
            ("synchronous_commit", "on"),
            ("search_path", "public"),
            ("TimeZone", "UTC"),
        ])
        .disable_statement_logging())
}

pub(crate) async fn validate_ledger(conn: &mut PgConnection) -> Result<(), Error> {
    let expected = MIGRATOR.iter().len();
    let rows: Vec<(i64, bool, Vec<u8>)> = sqlx::query_as(
        "SELECT version, success, checksum FROM _sqlx_migrations ORDER BY version LIMIT $1",
    )
    .bind(expected as i64 + 1)
    .fetch_all(conn)
    .await?;
    if rows.len() != expected
        || !rows
            .iter()
            .zip(MIGRATOR.iter())
            .all(|((version, success, checksum), migration)| {
                *success && *version == migration.version && checksum == migration.checksum.as_ref()
            })
    {
        return Err(Error::Schema);
    }
    Ok(())
}

pub async fn migration_connection() -> Result<PgConnection> {
    let options = connection_options("MIGRATE", "audiobook-migrate")?
        .options([("statement_timeout", "90s"), ("lock_timeout", "60s")]);
    let connection =
        tokio::time::timeout(Duration::from_secs(5), PgConnection::connect_with(&options))
            .await
            .context("migration connection timed out")?;
    connection.map_err(|_| anyhow::anyhow!("migration database connection failed"))
}

const BASELINE: usize = 49;

// The caller holds SQLx's database lock, including across simultaneous first starts.
async fn initialize_empty_database(conn: &mut PgConnection) -> Result<()> {
    let mut tx = conn.begin().await?;
    tx.ensure_migrations_table().await?;
    let has_history: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM public._sqlx_migrations)")
            .fetch_one(&mut *tx)
            .await?;
    if has_history {
        tx.commit().await?;
        return Ok(());
    }

    let occupied: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM pg_catalog.pg_class
         WHERE relnamespace = 'public'::regnamespace
           AND relkind IN ('r','p','f','v','m','S')
           AND oid <> 'public._sqlx_migrations'::regclass)",
    )
    .fetch_one(&mut *tx)
    .await?;
    ensure!(!occupied, "nonempty public schema has no migration history");

    sqlx::raw_sql(include_str!("../queries/bootstrap_0049.sql"))
        .execute(&mut *tx)
        .await?;

    // Keep the original identities for older binaries, readiness and restore.
    // Zero elapsed time denotes a version covered by the snapshot.
    let covered = &MIGRATOR.migrations[..BASELINE];
    sqlx::query(
        "INSERT INTO public._sqlx_migrations (version, description, success, checksum, execution_time)
         SELECT version, description, true, checksum, 0
         FROM unnest($1::bigint[], $2::text[], $3::bytea[]) AS m(version, description, checksum)",
    )
    .bind(covered.iter().map(|m| m.version).collect::<Vec<_>>())
    .bind(covered.iter().map(|m| m.description.as_ref()).collect::<Vec<_>>())
    .bind(covered.iter().map(|m| m.checksum.as_ref()).collect::<Vec<_>>())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(event = "database_initialized", version = BASELINE);
    Ok(())
}

pub async fn migrate(through: Option<i64>) -> Result<()> {
    let version = through.unwrap_or_else(|| MIGRATOR.iter().last().unwrap().version);
    ensure!(
        MIGRATOR.version_exists(version),
        "unknown migration version"
    );
    // Versions start at 1 and are checked for continuity at build time.
    let target = version as usize;
    let plan = Migrator {
        migrations: Cow::Borrowed(&MIGRATOR.migrations[..target]),
        locking: false,
        ..Migrator::DEFAULT
    };
    let mut conn = migration_connection().await?;
    conn.lock().await?;
    if target >= BASELINE {
        initialize_empty_database(&mut conn).await?;
    }
    // Validate the ledger and apply any versions after the snapshot, or all
    // pending historical changes for databases that already had a ledger.
    plan.run_direct(&mut conn).await?;
    conn.unlock().await?;
    tracing::info!(event = "migration_complete", version);
    Ok(())
}
