use serde::Serialize;
use sqlx::{PgConnection, Postgres, Transaction};

use super::Error;

pub const AUDIOBOOKSHELF: &str = "audiobookshelf";
pub const AVATAR_SEARCH: &str = "avatar-search";

#[derive(Serialize, sqlx::FromRow)]
pub struct Plugin {
    id: String,
    enabled: bool,
}

pub async fn list(conn: &mut PgConnection) -> Result<Vec<Plugin>, Error> {
    Ok(
        sqlx::query_as("SELECT id, enabled FROM builtin_plugins ORDER BY id")
            .fetch_all(conn)
            .await?,
    )
}

pub async fn registered(conn: &mut PgConnection) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("SELECT count(*)=2 FROM builtin_plugins WHERE id IN ($1,$2)")
            .bind(AUDIOBOOKSHELF)
            .bind(AVATAR_SEARCH)
            .fetch_one(conn)
            .await?,
    )
}

pub async fn enabled(conn: &mut PgConnection, id: &str) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("SELECT enabled FROM builtin_plugins WHERE id=$1")
            .bind(id)
            .fetch_one(conn)
            .await?,
    )
}

// Serialize ABS session issuance and writes with disabling the plugin.
// Call before the per-account lock and keep the lock through commit.
pub async fn lock_enabled(conn: &mut PgConnection, id: &str) -> Result<(), Error> {
    let enabled = sqlx::query_scalar("SELECT enabled FROM builtin_plugins WHERE id=$1 FOR SHARE")
        .bind(id)
        .fetch_one(conn)
        .await?;
    if enabled { Ok(()) } else { Err(Error::Missing) }
}

pub async fn set_enabled(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    enabled: bool,
) -> Result<Plugin, Error> {
    let plugin =
        sqlx::query_as("UPDATE builtin_plugins SET enabled=$2 WHERE id=$1 RETURNING id, enabled")
            .bind(id)
            .bind(enabled)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(Error::Missing)?;
    if !enabled && id == AUDIOBOOKSHELF {
        sqlx::query(
            "WITH revoked AS (
                UPDATE devices SET revoked_at=clock_timestamp()
                WHERE plugin_id=$1 AND revoked_at IS NULL RETURNING device_id
             ), families AS (
                UPDATE credential_families SET revoked_at=clock_timestamp()
                WHERE device_id IN (SELECT device_id FROM revoked) AND revoked_at IS NULL
             ), playback AS (
                UPDATE playback_sessions
                SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
                WHERE device_id IN (SELECT device_id FROM revoked) AND NOT closed
             )
             DELETE FROM download_leases WHERE device_id IN (SELECT device_id FROM revoked)",
        )
        .bind(id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(plugin)
}
