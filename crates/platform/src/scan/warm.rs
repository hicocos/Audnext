//! Prefetch a bounded window of already published, healthy tracks.
//! A miss always takes the ordinary single-file path (including repair).
use std::path::Path;

use sqlx::types::Json;

use super::{Probe, ScanInput, Stamp, Verified, files, objects, probe_key};
use crate::pg::{Error, Pg};

pub(super) const WINDOW: usize = 32;

#[derive(sqlx::FromRow)]
struct Cached {
    ordinal: i64,
    sha256: Vec<u8>,
    size_bytes: i64,
    probe: Json<Probe>,
}

pub(super) async fn lookup(
    pg: &Pg,
    input: ScanInput<'_>,
    paths: &[String],
) -> Result<Vec<Option<Verified>>, Error> {
    // Targeted retries must rehash even objects of the expected length.
    if paths.len() < 2 || input.verify_snapshots {
        return Ok(Vec::new());
    }
    debug_assert!(paths.len() <= WINDOW);
    let Ok(directory) = input.directory.try_clone() else {
        return Ok(Vec::new());
    };
    let names = paths.to_vec();
    let stamps = tokio::task::spawn_blocking(move || {
        names
            .into_iter()
            .map(|name| {
                let file = files::relative(&directory, Path::new(&name), false).ok()?;
                Some(Stamp::from(file.metadata().ok()?))
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| Error::Scan("SOURCE_SET_CHANGED"))?;
    let fingerprints: Vec<_> = stamps
        .iter()
        .map(|stamp| {
            stamp
                .as_ref()
                .filter(|s| {
                    s.size() <= input.settings.max_file_bytes
                        && s.old_enough(input.settings.stability)
                })
                .map(|s| probe_key(s, input.settings))
        })
        .collect();
    // Only an existing media_tracks reference makes the object permanent.
    // Unpublished objects still need a claim under the reaper's store lock.
    // Bound the decoded page to 2 MiB of probe JSON. Large chapter lists are
    // read individually, just as on the cold path.
    // A freshly populated root may have no planner statistics yet. Keep
    // each lookup on the unique (root_id, fingerprint) key before measuring
    // JSON size, otherwise every window can decode the entire root.
    let rows = sqlx::query_as::<_, Cached>(if input.settings.copy_tracks {
        "SELECT k.ordinal,f.sha256,f.size_bytes,f.probe
         FROM unnest($2::text[]) WITH ORDINALITY AS k(fingerprint,ordinal)
         CROSS JOIN LATERAL (
           SELECT sha256,size_bytes,probe FROM scan_file_cache
           WHERE root_id=$1 AND fingerprint=k.fingerprint LIMIT 1
         ) f
         JOIN media_snapshot_access c USING(sha256,size_bytes)
         WHERE NOT c.snapshot_unavailable AND octet_length(f.probe::text)<=65536
           AND EXISTS (SELECT FROM media_tracks t
                       WHERE t.sha256=f.sha256 AND t.size_bytes=f.size_bytes)"
    } else {
        // Source-backed versions do not require a second file or a copy claim.
        "SELECT k.ordinal,f.sha256,f.size_bytes,f.probe
         FROM unnest($2::text[]) WITH ORDINALITY AS k(fingerprint,ordinal)
         CROSS JOIN LATERAL (
           SELECT sha256,size_bytes,probe FROM scan_file_cache
           WHERE root_id=$1 AND fingerprint=k.fingerprint LIMIT 1
         ) f WHERE octet_length(f.probe::text)<=65536"
    })
    .bind(input.root.root_id)
    .bind(fingerprints)
    .fetch_all(&mut *pg.acquire_for_scan().await?)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let dir = input.settings.media_dir.clone();
    let check_copy = input.settings.copy_tracks;
    tokio::task::spawn_blocking(move || {
        let mut hits: Vec<_> = (0..stamps.len()).map(|_| None).collect();
        for row in rows {
            let index = row.ordinal as usize - 1;
            let Some(stamp) = &stamps[index] else {
                continue;
            };
            let Probe::Valid(audio) = &row.probe.0 else {
                continue;
            };
            // Raw AAC requires a fresh frame count. Check the immutable file
            // even for a hit. Publication rechecks source stamps and faults.
            if audio.format.as_ref().is_none_or(|f| f.container == "aac")
                || row.size_bytes as u64 != stamp.size()
                || check_copy
                    && !objects::available_sync(
                        &objects::path(&dir, &row.sha256, row.size_bytes),
                        row.size_bytes,
                    )
            {
                continue;
            }
            hits[index] = Some(Verified {
                cache_key: None,
                stamp: stamp.clone(),
                snapshot: objects::Verification::Unchecked,
                hash: row.sha256,
                size: row.size_bytes,
                probe: row.probe.0,
            });
        }
        hits
    })
    .await
    .map_err(|_| Error::Scan("SOURCE_SET_CHANGED"))
}
