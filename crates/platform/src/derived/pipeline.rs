mod fragments;

use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::ExitStatus,
};

use sqlx::PgConnection;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
    time::{Duration, sleep},
};
use uuid::Uuid;

use crate::{
    http::Runtime,
    pg::Error,
    scan::{
        self,
        execution::{self, Execution},
        media::{self, Probe},
        objects, process,
    },
};

use super::{
    Settings, cache, object_path,
    store::{self, Output, Source, Spec, Window},
};

#[derive(Clone, Copy)]
pub(super) struct Failure(&'static str);

impl Failure {
    pub(super) fn code(&self) -> &'static str {
        self.0
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self(match error {
            Error::Conflict => "DERIVED_STOPPED",
            Error::Scan(code) => code,
            _ => "DERIVED_DATABASE",
        })
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self(match error.kind() {
            io::ErrorKind::Interrupted => "DERIVED_STOPPED",
            io::ErrorKind::StorageFull => "DERIVED_SPACE",
            io::ErrorKind::FileTooLarge => "DERIVED_LIMIT",
            _ => "DERIVED_IO",
        })
    }
}

type Result<T> = std::result::Result<T, Failure>;

#[derive(PartialEq, Eq)]
struct Stamp {
    dev: u64,
    inode: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stamp {
    fn read(metadata: std::fs::Metadata) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(io::Error::other("expected regular file"));
        }
        Ok(Self {
            dev: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

struct VerifiedSource {
    path: PathBuf,
    stamp: Stamp,
}

#[derive(Default)]
pub(super) struct Publication {
    version: Option<(Uuid, String)>,
    sources: Vec<VerifiedSource>,
    files: Vec<VerifiedFile>,
    snapshot: Option<Uuid>,
    pub(super) coverage: i64,
    finished: bool,
}

struct VerifiedFile {
    id: Uuid,
    kind: &'static str,
    track: Option<Uuid>,
    origin: i64,
    digest: Vec<u8>,
    bytes: i64,
    stamp: Stamp,
}

struct ToolLimits {
    staging: i64,
    file: i64,
    pcm_bytes: Option<u64>,
}

pub(super) struct Attempt<'a> {
    runtime: &'a Runtime,
    settings: &'a Settings,
    job: Execution,
    cancel: watch::Receiver<bool>,
    lease: watch::Receiver<u64>,
    dir: PathBuf,
}

impl<'a> Attempt<'a> {
    pub(super) fn new(
        runtime: &'a Runtime,
        settings: &'a Settings,
        job: Execution,
        cancel: watch::Receiver<bool>,
        lease: watch::Receiver<u64>,
    ) -> Self {
        Self {
            runtime,
            settings,
            job,
            cancel,
            lease,
            dir: settings.attempt(job.job_id, job.generation),
        }
    }

    pub(super) async fn generate(&self, spec: Spec) -> Result<Publication> {
        if self.settings.toolchain.as_deref() != Some(&spec.toolchain) || spec.policy != 1 {
            return Err(Failure("DERIVED_TOOLCHAIN_CHANGED"));
        }
        let mut conn = self.runtime.pg().acquire_for_scan().await?;
        let timeline = crate::pg::playback::timeline(&mut conn, spec.item, spec.version).await?;
        drop(conn);
        if !timeline.complete()
            || timeline.has_unavailable_snapshot()
            || timeline.tracks.len() != spec.tracks.len()
            || !timeline
                .tracks
                .iter()
                .zip(&spec.tracks)
                .all(|(track, input)| {
                    track.track_id == input.track
                        && track.stream_index == input.stream
                        && track.sha256 == input.digest
                        && track.size_bytes == input.size
                        && track.offset_ms == input.offset
                        && track.duration_ms == input.duration
                        && track.label == input.label
                })
        {
            return Err(Failure("DERIVED_SOURCE_CHANGED"));
        }
        let (duration, count, source_bytes) = match spec.output {
            Output::Mp4 => (
                timeline.duration_ms,
                spec.tracks.len() as i32 * 2 + 4,
                spec.tracks
                    .iter()
                    .filter(|track| track.copy)
                    .map(|track| track.size)
                    .sum::<i64>(),
            ),
            Output::Hls { track, window } => {
                let input = spec
                    .tracks
                    .iter()
                    .find(|input| input.track == track)
                    .ok_or(Failure("DERIVED_SOURCE_CHANGED"))?;
                let duration = window.duration(input);
                let segments = duration / (i64::from(window.segment_seconds) * 1000) + 2;
                if !(1..=4096).contains(&segments) {
                    return Err(Failure("DERIVED_LIMIT"));
                }
                (duration, segments as i32 * 2 + 6, segments * segments * 60)
            }
        };
        let bytes = duration
            .checked_mul(16)
            .and_then(|bytes| bytes.checked_add(source_bytes))
            .and_then(|bytes| bytes.checked_add(4 * 1024 * 1024))
            .ok_or(Failure("DERIVED_LIMIT"))?;
        cache::reserve(self.runtime.pg(), self.settings, self.job, bytes, count).await?;
        let version = (spec.version, spec.source_version.clone());
        let publication = match spec.output {
            Output::Mp4 => self.complete(&spec, &timeline, bytes).await?,
            Output::Hls { track, window } => {
                let input = spec
                    .tracks
                    .iter()
                    .find(|input| input.track == track)
                    .ok_or(Failure("DERIVED_SOURCE_CHANGED"))?;
                self.hls(version.clone(), input, window, bytes).await?
            }
        };
        Ok(Publication {
            version: Some(version),
            finished: true,
            ..publication
        })
    }

    async fn open_source(&self, input: &Source) -> Result<(File, VerifiedSource)> {
        let path = objects::path(&self.settings.media, &input.digest, input.size);
        let file = open(&path).await?;
        let stamp = Stamp::read(file.metadata()?)?;
        let (digest, size) = media::hash(
            file.try_clone()?,
            input.size as u64,
            &mut self.cancel.clone(),
        )
        .await?;
        let source = VerifiedSource { path, stamp };
        if digest != input.digest || size != input.size || !source.unchanged().await {
            return Err(Failure("DERIVED_SOURCE_CHANGED"));
        }
        Ok((file, source))
    }

    async fn complete(
        &self,
        spec: &Spec,
        timeline: &crate::pg::playback::Timeline,
        budget: i64,
    ) -> Result<Publication> {
        let mut checked = Publication {
            coverage: timeline.duration_ms,
            ..Publication::default()
        };
        let probe_settings =
            scan::Settings::from_env().map_err(|_| Failure("DERIVED_CONFIGURATION"))?;
        let mut remaining = budget;
        for input in &spec.tracks {
            let (file, source) = self.open_source(input).await?;
            let metadata = self.dir.join("track.ffmetadata");
            let chapters = timeline.track_chapters(input.offset, input.duration);
            let mut tags = String::from(";FFMETADATA1\n");
            if let Some(label) = &input.label {
                tags.push_str(&format!("title={}\n", escape(label)));
            }
            for chapter in &chapters {
                tags.push_str(&format!(
                    "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
                    chapter.start_ms,
                    chapter.end_ms,
                    escape(&chapter.title)
                ));
            }
            tokio::fs::write(&metadata, tags).await?;
            let file_id = Uuid::new_v4();
            let output = self.dir.join(file_id.to_string());
            let mut args = base_args();
            args.extend([
                "-protocol_whitelist".into(),
                "file".into(),
                "-f".into(),
                "ffmetadata".into(),
                "-i".into(),
                path_arg(&metadata)?,
                "-map".into(),
                format!("0:{}", input.stream),
                "-map_metadata".into(),
                "1".into(),
                "-map_chapters".into(),
                "1".into(),
            ]);
            codec(&mut args, input.copy);
            args.extend([
                "-movflags".into(),
                "+faststart".into(),
                "-fs".into(),
                remaining.to_string(),
                "-f".into(),
                "mp4".into(),
                path_arg(&output)?,
            ]);
            self.tool(&file, &args, budget).await?;
            let probe_file = open(&output).await?;
            let result = media::probe(
                self.runtime.pg(),
                &probe_file,
                &probe_settings,
                self.job,
                &mut 0,
                &mut self.cancel.clone(),
                &self.lease,
            )
            .await
            .map_err(|error| match error {
                media::ProbeFailure::Retry(code) => Failure(code),
                media::ProbeFailure::Tool(error) => Failure::from(error),
            })?;
            let Probe::Valid(audio) = result else {
                return Err(Failure("DERIVED_INVALID_OUTPUT"));
            };
            let tolerance = if input.copy {
                media::remux_duration_tolerance(input.duration)
            } else {
                100
            };
            if audio.format.as_ref().is_none_or(|format| {
                format.content_type.as_deref() != Some("audio/mp4") || format.codec != "aac"
            }) || (!input.copy
                && (audio.sample_rate != Some(48_000)
                    || audio.channels != Some(1)
                    || audio.profile.as_deref() != Some("LC")))
                || (audio.duration_ms - input.duration).abs() > tolerance
                || audio.chapters.len() != chapters.len()
                || !audio
                    .chapters
                    .iter()
                    .zip(&chapters)
                    .all(|(actual, expected)| {
                        actual.title == expected.title
                            && (actual.start_ms - expected.start_ms).abs() <= 30
                            && (actual.end_ms - expected.end_ms).abs() <= 30
                    })
            {
                return Err(Failure("DERIVED_INVALID_OUTPUT"));
            }
            let validation = [
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-max_alloc",
                "33554432",
                "-threads",
                "1",
                "-protocol_whitelist",
                "file",
                "-f",
                "mov",
                "-i",
                "/proc/self/fd/3",
                "-map",
                "0:a:0",
                "-f",
                "null",
                "-",
            ]
            .map(str::to_owned);
            self.tool(&probe_file, &validation, budget).await?;
            let sealed = self
                .verify(
                    file_id,
                    "artifacts",
                    Some(input.track),
                    input.offset,
                    remaining,
                )
                .await?;
            remaining -= sealed.bytes;
            checked.files.push(sealed);
            checked.sources.push(source);
        }
        Ok(checked)
    }

    async fn verify(
        &self,
        id: Uuid,
        kind: &'static str,
        track: Option<Uuid>,
        origin: i64,
        limit: i64,
    ) -> Result<VerifiedFile> {
        let file = open(&self.dir.join(id.to_string())).await?;
        let (file, stamp) = tokio::task::spawn_blocking(move || {
            file.set_permissions(std::fs::Permissions::from_mode(0o444))?;
            let stamp = Stamp::read(file.metadata()?)?;
            file.sync_all()?;
            Ok::<_, io::Error>((file, stamp))
        })
        .await
        .map_err(io::Error::other)??;
        let (digest, bytes) = media::hash(
            file.try_clone()?,
            limit.max(0) as u64,
            &mut self.cancel.clone(),
        )
        .await?;
        if bytes <= 0 || stamp != Stamp::read(file.metadata()?)? {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        Ok(VerifiedFile {
            id,
            kind,
            track,
            origin,
            digest,
            bytes,
            stamp,
        })
    }

    async fn tool(&self, input: &File, args: &[String], budget: i64) -> Result<()> {
        let (_stop, stopped) = watch::channel(false);
        self.tool_with_stop(
            input,
            args,
            ToolLimits {
                staging: budget,
                file: budget,
                pcm_bytes: None,
            },
            stopped,
        )
        .await
        .map(|_| ())
    }

    async fn tool_with_stop(
        &self,
        input: &File,
        args: &[String],
        limits: ToolLimits,
        mut stopped: watch::Receiver<bool>,
    ) -> Result<u64> {
        let validation = limits.pcm_bytes.is_some();
        let slot = if validation {
            process::validation_slot(self.job.slot)
        } else {
            self.job.slot
        };
        let (mut child, mut socket) = process::command(
            input,
            &self.settings.media,
            slot,
            &self.settings.ffmpeg,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            self.settings.timeout,
            Duration::from_millis(200),
        )?;
        child.env(process::OUTPUT_LIMIT, limits.file.to_string());
        let mut child_process = child.spawn()?;
        drop(child);
        let pid = child_process.id();
        let mut stderr = child_process.stderr.take().unwrap();
        let stdout = child_process.stdout.take().unwrap();
        let mut lease = self.lease.clone();
        let mut cancel = self.cancel.clone();
        let run = async {
            if socket.read_u8().await? != b'L'
                || !execution::check(self.runtime.pg(), self.job).await?
            {
                return Err(Failure("DERIVED_STOPPED"));
            }
            let deadline = *lease.borrow_and_update();
            socket.write_all(&deadline.to_ne_bytes()).await?;
            let event = if validation {
                "derived_ffmpeg_validation_started"
            } else {
                "derived_ffmpeg_started"
            };
            tracing::info!(event, job_id=%self.job.job_id, generation=self.job.generation, supervisor_pid=pid);
            // FFmpeg logs may contain input metadata. Drain them without forwarding.
            let wait = async {
                let stderr = async {
                    let mut errors = Vec::new();
                    (&mut stderr).take(16_384).read_to_end(&mut errors).await?;
                    if errors.len() == 16_384 {
                        return Err(Failure("FFMPEG_ERROR_LIMIT"));
                    }
                    Ok(errors)
                };
                let stdout = async {
                    let limit = limits.pcm_bytes.unwrap_or(4096);
                    let count =
                        tokio::io::copy(&mut stdout.take(limit + 1), &mut tokio::io::sink())
                            .await?;
                    if count > limit {
                        return Err(Failure("DERIVED_INVALID_OUTPUT"));
                    }
                    Ok(count)
                };
                let (errors, bytes) = tokio::try_join!(stderr, stdout)?;
                let status = child_process.wait().await?;
                if errors.windows(23).any(|s| s == b"No space left on device") {
                    return Err(Failure("DERIVED_SPACE"));
                }
                Ok((status, bytes))
            };
            let renew = async {
                loop {
                    lease
                        .changed()
                        .await
                        .map_err(|_| Failure("DERIVED_STOPPED"))?;
                    let deadline = *lease.borrow_and_update();
                    if socket.write_all(&deadline.to_ne_bytes()).await.is_err() {
                        return std::future::pending::<Result<(ExitStatus, u64)>>().await;
                    }
                }
            };
            tokio::select! { result = wait => result, result = renew => result }
        };
        let outcome = tokio::select! {
            biased;
            _ = cancel.wait_for(|x| *x) => Err(Failure("DERIVED_STOPPED")),
            _ = stopped.wait_for(|x| *x) => Err(Failure("DERIVED_STOPPED")),
            result = async {
                if validation { run.await } else { self.disk_guard(limits.staging, run).await }
            } => result,
        };
        drop(socket);
        if outcome.is_err() {
            child_process.wait().await?;
        }
        let event = if validation {
            "derived_ffmpeg_validation_reaped"
        } else {
            "derived_ffmpeg_reaped"
        };
        tracing::info!(event, job_id=%self.job.job_id, generation=self.job.generation, supervisor_pid=pid);
        let (status, bytes) = outcome?;
        match status {
            status if status.success() => Ok(bytes),
            status if status.code() == Some(process::TIMED_OUT) => Err(Failure("FFMPEG_TIMEOUT")),
            status if status.code() == Some(process::STOPPED) => Err(Failure("DERIVED_STOPPED")),
            _ if validation => Err(Failure("DERIVED_INVALID_OUTPUT")),
            _ => Err(Failure("FFMPEG_FAILED")),
        }
    }

    pub(super) async fn publish(&self, conn: &mut PgConnection, data: &Publication) -> Result<()> {
        execution::guard(conn, self.job).await?;
        let Some((version, signature)) = &data.version else {
            return Ok(());
        };
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM scan_jobs j JOIN media_versions v USING(version_id)
             JOIN derived_outputs o USING(job_id)
             WHERE j.job_id=$1 AND v.version_id=$2 AND v.signature=decode($3,'hex') AND o.retired_at IS NULL)",
        )
        .bind(self.job.job_id)
        .bind(version)
        .bind(signature)
        .fetch_one(&mut *conn)
        .await
        .map_err(Error::from)?;
        if !valid {
            return Err(Failure("DERIVED_SOURCE_CHANGED"));
        }
        for source in &data.sources {
            if !source.unchanged().await {
                return Err(Failure("DERIVED_SOURCE_CHANGED"));
            }
        }
        if data.files.is_empty() {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        sync_dir(self.dir.clone()).await?;
        cache::confirm_publication(
            conn,
            self.settings,
            &data.files.iter().map(|file| file.bytes).collect::<Vec<_>>(),
        )
        .await?;
        for file in &data.files {
            let staged = self.dir.join(file.id.to_string());
            if Stamp::read(tokio::fs::symlink_metadata(&staged).await?)? != file.stamp {
                return Err(Failure("DERIVED_INVALID_OUTPUT"));
            }
            tokio::fs::hard_link(staged, object_path(&self.settings.media, file.id)).await?;
            sqlx::query("INSERT INTO derived_files(file_id,job_id,generation,kind,track_id,origin_ms,sha256,size_bytes) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
                .bind(file.id).bind(self.job.job_id).bind(self.job.generation).bind(file.kind).bind(file.track)
                .bind(file.origin).bind(&file.digest).bind(file.bytes).execute(&mut *conn).await.map_err(Error::from)?;
        }
        sync_dir(self.settings.objects()).await?;
        if let Some(snapshot) = data.snapshot {
            sqlx::query(
                "UPDATE derived_files SET superseded_at=clock_timestamp()
                         WHERE file_id=(SELECT snapshot_id FROM derived_outputs WHERE job_id=$1)",
            )
            .bind(self.job.job_id)
            .execute(&mut *conn)
            .await
            .map_err(Error::from)?;
            sqlx::query("UPDATE derived_outputs SET snapshot_id=$2,coverage_ms=$3 WHERE job_id=$1 AND retired_at IS NULL")
                .bind(self.job.job_id).bind(snapshot).bind(data.coverage).execute(&mut *conn).await.map_err(Error::from)?;
            sqlx::query("UPDATE scan_jobs SET processed=$2 WHERE job_id=$1")
                .bind(self.job.job_id)
                .bind(data.coverage)
                .execute(&mut *conn)
                .await
                .map_err(Error::from)?;
        }
        if data.finished {
            let ids: Vec<_> = data.snapshot.map_or_else(
                || data.files.iter().map(|f| f.id).collect(),
                |_| vec![self.job.job_id],
            );
            sqlx::query("UPDATE scan_jobs SET result_artifact_ids=$2 WHERE job_id=$1")
                .bind(self.job.job_id)
                .bind(ids)
                .execute(&mut *conn)
                .await
                .map_err(Error::from)?;
        }
        execution::guard(conn, self.job).await?;
        Ok(())
    }

    async fn disk_guard<T>(
        &self,
        budget: i64,
        complete: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::pin!(complete);
        loop {
            tokio::select! {
                result = &mut complete => return result,
                _ = sleep(Duration::from_millis(90)) => {
                    let mut files = tokio::fs::read_dir(&self.dir).await?;
                    let mut total = 0u64;
                    while let Some(file) = files.next_entry().await? {
                        match file.metadata().await {
                            Ok(meta) => total += meta.len(),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    if total > budget as u64 {
                        return Err(Failure("DERIVED_LIMIT"));
                    }
                }
            }
        }
    }
}

impl VerifiedSource {
    async fn unchanged(&self) -> bool {
        tokio::fs::symlink_metadata(&self.path)
            .await
            .and_then(Stamp::read)
            .is_ok_and(|stamp| stamp == self.stamp)
    }
}

async fn open(path: &Path) -> io::Result<File> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    })
    .await
    .map_err(io::Error::other)?
}

async fn sync_dir(path: PathBuf) -> io::Result<()> {
    tokio::task::spawn_blocking(move || File::open(path)?.sync_all())
        .await
        .map_err(io::Error::other)?
}

fn path_arg(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(Failure("DERIVED_CONFIGURATION"))
}

fn base_args() -> Vec<String> {
    [
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-max_alloc",
        "33554432",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "mp3,mov,aac,flac,wav,ogg,matroska,asf",
        "-i",
        "/proc/self/fd/3",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn codec(args: &mut Vec<String>, copy: bool) {
    if copy {
        args.extend(["-c:a", "copy"].map(str::to_owned));
    } else {
        args.extend(
            [
                "-c:a",
                store::AAC_ENCODER,
                "-profile:a",
                store::AAC_PROFILE,
                "-b:a",
                store::AAC_BITRATE,
                "-ar",
                store::AAC_SAMPLE_RATE,
                "-ac",
                store::AAC_CHANNELS,
                "-threads",
                "1",
            ]
            .map(str::to_owned),
        );
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        if matches!(ch, '=' | ';' | '#' | '\\' | '\n') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}
