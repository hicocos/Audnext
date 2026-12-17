//! Read-only audio. A version keeps the ordered source paths and the exact
//! stamps observed while hashing. A filename alone is never a media identity.
use std::{fs::File, io, path::Path};

use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    files::{self, Root, Stamp},
    store::Prepared,
};
use crate::pg::{Error, Pg, catalog};

pub(super) async fn bind(
    conn: &mut PgConnection,
    version: Uuid,
    root: &Root,
    data: &Prepared,
) -> Result<(), Error> {
    if data.files.is_empty()
        || data.files.len() != data.tracks.len()
        || data.source_stamps.len() != data.tracks.len()
    {
        return Err(Error::Schema);
    }
    let stamps: Vec<_> = data.source_stamps.iter().map(Stamp::key).collect();
    let binding = catalog::digest(&(root.root_id, &data.files, &stamps));
    // The version signature already binds the hashes, streams and timeline.
    // Do not rewrite a large book or churn playback validators on every scan.
    let changed = sqlx::query(
        "INSERT INTO media_source_versions(version_id,root_id,binding)
         VALUES($1,$2,$3)
         ON CONFLICT(version_id) DO UPDATE SET root_id=excluded.root_id,
              binding=excluded.binding,source_key=gen_random_uuid(),unavailable=false
         WHERE media_source_versions.unavailable OR media_source_versions.binding<>excluded.binding",
    )
    .bind(version).bind(root.root_id).bind(binding)
    .execute(&mut *conn).await?.rows_affected();
    if changed == 0 {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO media_source_tracks(version_id,ordinal,relative_path,stamp)
         SELECT $1,ord,path,stamp FROM unnest($2::text[], $3::text[]) WITH ORDINALITY f(path,stamp,ord)
         ON CONFLICT(version_id,ordinal) DO UPDATE SET relative_path=excluded.relative_path,stamp=excluded.stamp
         WHERE (media_source_tracks.relative_path,media_source_tracks.stamp)
             IS DISTINCT FROM (excluded.relative_path,excluded.stamp)",
    ).bind(version).bind(&data.files).bind(stamps).execute(conn).await?;
    Ok(())
}

#[derive(Clone, sqlx::FromRow)]
pub(crate) struct Original {
    #[sqlx(flatten)]
    root: Root,
    version_id: Uuid,
    source_key: Uuid,
    relative_path: String,
    stamp: String,
    size_bytes: i64,
}

impl Original {
    // Pin the root, reject symlinks/mount crossings and check the opened fd,
    // including its inode, birth time, ctime, mtime and length.
    pub fn open(&self) -> io::Result<(File, Stamp)> {
        let root = self.root.open().map_err(|error| {
            error
                .downcast::<io::Error>()
                .unwrap_or_else(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        })?;
        let path = Path::new(&self.relative_path);
        if files::check_exclusion(&root, path)? {
            return Err(io::ErrorKind::NotFound.into());
        }
        let file = files::relative(&root, path, false)?;
        let stamp = Stamp::from(file.metadata()?);
        if stamp.key() != self.stamp || stamp.size() != self.size_bytes as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((file, stamp))
    }

    pub async fn checked(self, pg: &Pg) -> Result<(Self, File, Stamp), Error> {
        let (source, opened) = tokio::task::spawn_blocking(move || {
            let opened = self.open();
            (self, opened)
        })
        .await
        .map_err(|_| Error::MediaStore)?;
        match opened {
            Ok((file, stamp)) => Ok((source, file, stamp)),
            Err(error) => {
                // A concurrent rescan may have replaced the binding. A late
                // observation must never invalidate the repaired version.
                tracing::warn!(event="audio_source_unavailable", version=%source.version_id, cause=?error.kind());
                // A temporary I/O or descriptor shortage is not evidence that
                // the edition changed. Allow the next read to try again.
                if !matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData
                        | io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                        | io::ErrorKind::PermissionDenied
                ) && !matches!(error.raw_os_error(), Some(libc::ELOOP | libc::EXDEV))
                {
                    return Err(Error::MediaStore);
                }
                sqlx::query(
                    "UPDATE media_source_versions SET unavailable=true
                    WHERE version_id=$1 AND source_key=$2 AND NOT unavailable",
                )
                .bind(source.version_id)
                .bind(source.source_key)
                .execute(&mut *pg.acquire().await?)
                .await?;
                Err(Error::Missing)
            }
        }
    }
}

/// Resolve only an already authorized track, never a client-supplied path.
/// With an expected key a missing or replaced binding cannot fall back to a
/// legacy object, even if another library has the same audio digest.
pub(crate) async fn lookup(
    pg: &Pg,
    track: Uuid,
    expected: Option<Uuid>,
) -> Result<Option<Original>, Error> {
    let mut conn = pg.acquire().await?;
    let row: Option<Original> = sqlx::query_as(
        "SELECT r.*,s.version_id,s.source_key,f.relative_path,f.stamp,t.size_bytes
         FROM media_tracks t JOIN media_source_versions s USING(version_id)
         JOIN media_source_tracks f USING(version_id,ordinal)
         JOIN media_versions v USING(version_id)
         JOIN catalog_items i USING(item_id)
         JOIN library_roots r ON r.root_id=s.root_id AND r.library_id=i.library_id
         WHERE t.track_id=$1 AND NOT s.unavailable AND r.detached_at IS NULL
           AND ($2::uuid IS NULL OR s.source_key=$2)",
    )
    .bind(track)
    .bind(expected)
    .fetch_optional(&mut *conn)
    .await?;
    // Only a legacy edition may use the object store. In particular a
    // detached or faulted original must not reappear via a transcoding job.
    if row.is_none() && (expected.is_some() || sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT FROM media_tracks t JOIN media_source_versions s USING(version_id)
                        WHERE t.track_id=$1)"
    ).bind(track).fetch_one(&mut *conn).await?) {
        return Err(Error::Missing);
    }
    Ok(row)
}
