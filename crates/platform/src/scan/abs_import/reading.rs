use std::{fs::File, io, path::Path};

use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection};
use tokio::sync::watch;
use uuid::Uuid;

use crate::pg::{self, catalog, playback::Timeline};

use super::{
    super::{
        Settings,
        files::{self, Stamp},
        media::{self, Probe},
        object_claims::Pin,
        objects,
        store::{self, Prepared, Track},
        track_health,
    },
    input::{Book, Mapping, Seconds},
};

pub(super) type Issue = &'static str;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct TrackSource {
    pub offset_ms: i64,
    pub duration_ms: i64,
    pub sha256: String,
    pub size: i64,
}

struct OpenTrack {
    source: TrackSource,
    hash: Vec<u8>,
    stamp: Stamp,
}

pub(super) struct SourceLayout {
    pub duration: i64,
    pub tracks: Vec<TrackSource>,
    pub fingerprint: Vec<u8>,
    ordered: bool,
}

pub(super) struct Media {
    pub source: SourceLayout,
    pub legacy: Option<SourceLayout>,
    pub paths: Vec<std::path::PathBuf>,
    root: File,
    opened: Vec<OpenTrack>,
}

pub(super) enum ChapterProjection {
    Decimal,
    Legacy,
    Either,
}

pub(super) struct VerifiedProjection {
    pub legacy_chapters: bool,
    pub track_signature: Vec<u8>,
}

pub(super) async fn inspect(
    book: &Book,
    map: &Mapping,
    settings: &Settings,
) -> Result<Media, Issue> {
    if book.is_missing {
        return Err("SOURCE_REPORTED_MISSING");
    }
    if book.is_invalid
        || book.media.tracks.is_empty()
        || book.media.tracks.len() > settings.max_tracks
    {
        return Err("SOURCE_INVALID_TRACKS");
    }
    if !book.media.metadata.fields(&book.media.tags).valid() {
        return Err("SOURCE_METADATA_LIMIT");
    }
    let root =
        files::absolute(&map.roots[&book.folder_id]).map_err(|_| "SOURCE_ROOT_UNAVAILABLE")?;
    let duration = book
        .media
        .duration
        .millis()
        .filter(|ms| *ms > 0)
        .ok_or("SOURCE_DURATION_INVALID")?;
    let mut opened = Vec::new();
    let mut raw_end = 0.0;
    let mut paths = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let (_keep, mut stop) = watch::channel(false);
    for (i, track) in book.media.tracks.iter().enumerate() {
        let offset_ms = track.start_offset.millis().ok_or("SOURCE_OFFSET_INVALID")?;
        let span_ms = track
            .duration
            .millis()
            .filter(|ms| *ms > 0)
            .ok_or("SOURCE_DURATION_INVALID")?;
        let start = track
            .start_offset
            .legacy_float()
            .ok_or("SOURCE_OFFSET_INVALID")?;
        let span = track
            .duration
            .legacy_float()
            .ok_or("SOURCE_DURATION_INVALID")?;
        if track.index != i + 1 || (start - raw_end).abs() > 0.001 {
            return Err("SOURCE_TIMELINE_DISCONTINUITY");
        }
        raw_end = start + span;
        let path = book.track_path(track).ok_or("SOURCE_PATH_INVALID")?;
        if !seen.insert(path.clone()) {
            return Err("SOURCE_TRACK_PATH_DUPLICATE");
        }
        let file = files::relative(&root, &path, false).map_err(|_| "SOURCE_TRACK_UNAVAILABLE")?;
        let stamp = Stamp::from(file.metadata().map_err(|_| "SOURCE_TRACK_UNAVAILABLE")?);
        if track.metadata.size <= 0 || stamp.size() != track.metadata.size as u64 {
            return Err("SOURCE_SIZE_CHANGED");
        }
        let (hash, size) = tokio::time::timeout(
            crate::scan::hash_timeout(settings.probe_timeout, stamp.size()),
            media::hash(file, settings.max_file_bytes, &mut stop),
        )
        .await
        .map_err(|_| "SOURCE_HASH_TIMEOUT")?
        .map_err(|_| "SOURCE_HASH_FAILED")?;
        if size != track.metadata.size || !files::path_matches(&root, &path, false, Some(&stamp)) {
            return Err("SOURCE_TRACK_CHANGED");
        }
        paths.push(path);
        opened.push(OpenTrack {
            source: TrackSource {
                offset_ms,
                duration_ms: span_ms,
                sha256: super::input::hex(&hash),
                size,
            },
            hash,
            stamp,
        });
    }
    if (raw_end
        - book
            .media
            .duration
            .legacy_float()
            .ok_or("SOURCE_DURATION_INVALID")?)
    .abs()
        > 0.001
    {
        return Err("SOURCE_TIMELINE_DISCONTINUITY");
    }
    if book.media.chapters.len() > settings.max_chapters ||
        book.media.chapters.iter().any(|c| {
            !catalog::valid_text(&c.title, 512) ||
                !matches!((c.start.millis(),c.end.millis()), (Some(start),Some(end)) if start < end && end <= duration)
        }) {
        return Err("SOURCE_CHAPTER_INVALID");
    }
    let chapters: Vec<_> = book
        .media
        .chapters
        .iter()
        .map(|c| (c.start.legacy_float(), c.end.legacy_float(), &c.title))
        .collect();
    let layout = |duration, tracks: Vec<TrackSource>| SourceLayout {
        fingerprint: catalog::digest(&("abs-media-v1", duration, &tracks, &chapters)),
        ordered: tracks.is_sorted_by_key(|track| track.offset_ms),
        duration,
        tracks,
    };
    let source = layout(duration, opened.iter().map(|t| t.source.clone()).collect());
    // Both fingerprints describe this exact input. Rebuild the old one from
    // its original conversion, never by relaxing a comparison of digests.
    let legacy = book
        .media
        .duration
        .legacy_millis()
        .filter(|ms| *ms > 0)
        .and_then(|duration| {
            let tracks = opened
                .iter()
                .zip(&book.media.tracks)
                .map(|(open, track)| {
                    Some(TrackSource {
                        offset_ms: track.start_offset.legacy_millis()?,
                        duration_ms: track.duration.legacy_millis().filter(|ms| *ms > 0)?,
                        ..open.source.clone()
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            book.media
                .chapters
                .iter()
                .all(|chapter| {
                    matches!((chapter.start.legacy_millis(), chapter.end.legacy_millis()),
                    (Some(start), Some(end)) if start < end && end <= duration)
                })
                .then(|| layout(duration, tracks))
        });
    Ok(Media {
        source,
        legacy,
        paths,
        root,
        opened,
    })
}

impl SourceLayout {
    pub fn position(&self, ms: i64, target: impl Fn(usize) -> Option<(i64, i64)>) -> Option<i64> {
        if ms > self.duration || ms < 0 {
            return None;
        }
        if ms == self.duration {
            return target(self.tracks.len().checked_sub(1)?).map(|(start, span)| start + span);
        }
        let index = if self.ordered {
            self.tracks
                .partition_point(|track| track.offset_ms <= ms)
                .checked_sub(1)?
        } else {
            // Tiny adjacent tracks can overlap within the source's 1 ms tolerance.
            self.tracks
                .iter()
                .rposition(|track| track.offset_ms <= ms)?
        };
        let within = ms - self.tracks[index].offset_ms;
        let (start, span) = target(index)?;
        (within < span).then_some(start + within)
    }

    fn chapters(
        &self,
        book: &Book,
        timeline: &[(i64, i64)],
        millis: fn(&Seconds) -> Option<i64>,
    ) -> Option<Vec<media::Chapter>> {
        let project =
            |seconds| self.position(millis(seconds)?, |index| timeline.get(index).copied());
        book.media
            .chapters
            .iter()
            .map(|chapter| {
                let start_ms = project(&chapter.start)?;
                let end_ms = project(&chapter.end)?;
                (start_ms < end_ms).then(|| media::Chapter {
                    title: chapter.title.clone(),
                    start_ms,
                    end_ms,
                })
            })
            .collect()
    }
}

impl Media {
    /// Validate the stored time axis against projections from the exact source
    /// input. Apply additionally requires every stored track to match FFprobe.
    pub async fn verify_projection(
        &self,
        conn: &mut PgConnection,
        book: &Book,
        target: &Timeline,
        signature: &[u8],
        projection: ChapterProjection,
        probed: Option<&[Track]>,
    ) -> Result<Option<VerifiedProjection>, sqlx::Error> {
        if !target.complete()
            || target.tracks.len() != self.source.tracks.len()
            || !target.tracks.iter().zip(&self.opened).all(|(track, open)| {
                track.sha256 == open.hash
                    && track.size_bytes == open.source.size
                    && track.duration_ms.abs_diff(open.source.duration_ms) <= 100
            })
        {
            return Ok(None);
        }
        let tracks: Vec<_> = target
            .tracks
            .iter()
            .map(|track| Track {
                sha: track.sha256.clone(),
                size: track.size_bytes,
                stream: track.stream_index,
                offset_ms: track.offset_ms,
                duration_ms: track.duration_ms,
                label: track.label.clone(),
                snapshot: objects::Verification::Unchecked,
            })
            .collect();
        let track_signature = store::timeline_signature(&tracks, &[]);
        if probed
            .is_some_and(|expected| track_signature != store::timeline_signature(expected, &[]))
        {
            return Ok(None);
        }
        let timeline: Vec<_> = tracks
            .iter()
            .map(|t| (t.offset_ms, t.duration_ms))
            .collect();
        let canonical = (!matches!(projection, ChapterProjection::Legacy))
            .then(|| self.source.chapters(book, &timeline, Seconds::millis))
            .flatten();
        let legacy = self
            .legacy
            .as_ref()
            .filter(|_| !matches!(projection, ChapterProjection::Decimal))
            .and_then(|layout| layout.chapters(book, &timeline, Seconds::legacy_millis));
        let Some((chapters, is_legacy)) = canonical
            .into_iter()
            .map(|c| (c, false))
            .chain(legacy.into_iter().map(|c| (c, true)))
            .find(|(chapters, _)| store::timeline_signature(&tracks, chapters) == signature)
        else {
            return Ok(None);
        };
        let stored: Vec<(i64, i64, String)> = sqlx::query_as(
            r#"SELECT start_ms,end_ms,title FROM media_chapters WHERE version_id=$1
               ORDER BY start_ms,end_ms,title COLLATE "C""#,
        )
        .bind(target.media_version_id)
        .fetch_all(conn)
        .await?;
        let mut expected: Vec<_> = chapters
            .into_iter()
            .map(|chapter| (chapter.start_ms, chapter.end_ms, chapter.title))
            .collect();
        expected.sort_unstable();
        Ok((stored == expected).then_some(VerifiedProjection {
            legacy_chapters: is_legacy,
            track_signature,
        }))
    }

    pub fn current(&self, book: &Book, root: &Path) -> bool {
        files::absolute(root).is_ok_and(|dir| {
            self.opened
                .iter()
                .zip(&book.media.tracks)
                .all(|(open, track)| {
                    book.track_path(track).is_some_and(|path| {
                        files::path_matches(&dir, &path, false, Some(&open.stamp))
                    })
                })
        })
    }

    pub async fn prepare(
        &self,
        conn: &mut PgConnection,
        book: &Book,
        settings: &Settings,
    ) -> Result<PreparedMedia, Issue> {
        let mut tracks = Vec::new();
        let mut timeline = Vec::new();
        let mut probes = Vec::new();
        let mut duration: i64 = 0;
        let (_keep, mut stop) = watch::channel(false);
        for (open, source_track) in self.opened.iter().zip(&book.media.tracks) {
            let path = book.track_path(source_track).ok_or("SOURCE_PATH_INVALID")?;
            let file = files::relative(&self.root, &path, false)
                .map_err(|_| "SOURCE_TRACK_UNAVAILABLE")?;
            if !super::super::matches_stamp(&file, &open.stamp) {
                return Err("SOURCE_TRACK_CHANGED");
            }
            let probe = media::probe_import(&file, settings, &mut stop)
                .await
                .map_err(|_| "TARGET_PROBE_FAILED")?;
            let Probe::Valid(audio) = &probe else {
                return Err("TARGET_MEDIA_INVALID");
            };
            // ABS uses a different duration probe on MP3. Restrict drift to
            // 100 ms per track and preserve offsets within the corresponding track.
            if audio.format.is_none() || audio.duration_ms.abs_diff(open.source.duration_ms) > 100 {
                return Err("TARGET_TRACK_TIMELINE_MISMATCH");
            }
            if audio
                .format
                .as_ref()
                .is_some_and(|format| format.container == "aac")
            {
                return Err("RAW_AAC_REQUIRES_VERIFIED_FRAME_TIMELINE");
            }
            tracks.push(Track {
                sha: open.hash.clone(),
                size: open.source.size,
                stream: audio.stream,
                duration_ms: audio.duration_ms,
                offset_ms: duration,
                label: audio.label.clone(),
                snapshot: objects::Verification::Unchecked,
            });
            timeline.push((duration, audio.duration_ms));
            duration = duration
                .checked_add(audio.duration_ms)
                .filter(|value| *value <= catalog::MAX_SAFE)
                .ok_or("TARGET_DURATION_LIMIT")?;
            probes.push(probe);
        }
        let chapters = self.source.chapters(book, &timeline, Seconds::millis);
        let canonical_chapters = chapters.is_some();
        for ((track, source_track), open) in
            tracks.iter_mut().zip(&book.media.tracks).zip(&self.opened)
        {
            let path = book.track_path(source_track).ok_or("SOURCE_PATH_INVALID")?;
            let file = files::relative(&self.root, &path, false)
                .map_err(|_| "SOURCE_TRACK_UNAVAILABLE")?;
            if !super::super::matches_stamp(&file, &open.stamp) {
                return Err("SOURCE_TRACK_CHANGED");
            }
            let attempt = Uuid::new_v4().to_string();
            let stamp = objects::publish(
                objects::Snapshot {
                    destination: objects::path(&settings.media_dir, &track.sha, track.size),
                    hash: &track.sha,
                    size: track.size,
                    attempt: &attempt,
                    budget: settings.track_budget,
                    timeout: settings.probe_timeout,
                    verify_existing: true,
                },
                tokio::fs::File::from_std(file),
                stop.clone(),
                async || pin(conn, &track.sha, track.size).await,
                // Only repair already referenced objects through the normal scanner/auditor,
                // which records lost or damaged storage before changing bytes.
                async |_| {
                    Err(io::Error::other(
                        "referenced track needs normal snapshot repair",
                    ))
                },
                async |_| Ok(()),
            )
            .await
            .map_err(|_| "TARGET_SNAPSHOT_WRITE_FAILED")?
            .ok_or("TARGET_SNAPSHOT_UNVERIFIED")?;
            track.snapshot = objects::Verification::Verified(stamp);
        }
        // Cache format declarations together with the version in the caller's transaction.
        let mut metadata = catalog::Metadata::default();
        metadata.overlay(book.media.metadata.fields(&book.media.tags), "abs-2.38.0");
        Ok(PreparedMedia {
            data: Prepared {
                files: Vec::new(),
                source_stamps: Vec::new(),
                sidecars: Vec::new(),
                cover_source: None,
                tracks,
                duration: Some(duration),
                chapters: chapters.unwrap_or_default(),
                move_identity: None,
                metadata,
                cover: None,
                state: "available",
                diagnostic: None,
            },
            probes,
            canonical_chapters,
        })
    }
}

pub(super) struct PreparedMedia {
    pub data: Prepared,
    probes: Vec<Probe>,
    pub canonical_chapters: bool,
}

impl PreparedMedia {
    pub async fn register(&self, conn: &mut PgConnection) -> Result<(), pg::Error> {
        for (track, probe) in self.data.tracks.iter().zip(&self.probes) {
            store::register_media(conn, &track.sha, track.size, probe).await?;
        }
        Ok(())
    }

    pub async fn finish(
        &self,
        conn: &mut PgConnection,
        settings: &Settings,
    ) -> Result<bool, pg::Error> {
        track_health::finish_verification(conn, &self.data.tracks).await?;
        for track in &self.data.tracks {
            let objects::Verification::Verified(stamp) = &track.snapshot else {
                return Ok(false);
            };
            if !objects::matches_stamp(
                &objects::path(&settings.media_dir, &track.sha, track.size),
                stamp,
            ) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

async fn pin(conn: &mut PgConnection, hash: &[u8], size: i64) -> io::Result<Pin> {
    let mut tx = conn.begin().await.map_err(io::Error::other)?;
    sqlx::query(
        "INSERT INTO abs_import_pending_tracks VALUES($1,$2,true)
                 ON CONFLICT(sha256,size_bytes) DO UPDATE SET active=true",
    )
    .bind(hash)
    .bind(size)
    .execute(&mut *tx)
    .await
    .map_err(io::Error::other)?;
    let (referenced, faulted, installed, recheck_required) = sqlx::query_as(
        "SELECT EXISTS(SELECT FROM media_tracks WHERE sha256=$1 AND size_bytes=$2),
                EXISTS(SELECT FROM version_snapshot_faults WHERE sha256=$1 AND size_bytes=$2),
                (SELECT snapshot_installed FROM media_contents WHERE sha256=$1 AND size_bytes=$2),
                EXISTS(SELECT FROM media_contents WHERE sha256=$1 AND size_bytes=$2 AND snapshot_recheck_required)")
        .bind(hash).bind(size).fetch_one(&mut *tx).await.map_err(io::Error::other)?;
    tx.commit().await.map_err(io::Error::other)?;
    Ok(Pin {
        referenced,
        faulted,
        installed,
        recheck_required,
    })
}
