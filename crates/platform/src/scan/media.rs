use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, SeekFrom},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::watch,
};

use crate::pg::catalog::{MAX_SAFE, Metadata};

use super::{
    Settings,
    execution::{self, Execution},
    process, recognition,
};
use crate::pg::Pg;

pub(crate) const INPUT_FORMATS: &str =
    "mp3,mov,aac,flac,wav,ogg,matroska,asf,aiff,amr,amrwb,caf,mpeg,mpegts";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Probe {
    Valid(Box<Audio>),
    Invalid(String),
}

pub enum ProbeFailure {
    Retry(&'static str),
    Tool(io::Error),
}

impl From<io::Error> for ProbeFailure {
    fn from(error: io::Error) -> Self {
        Self::Tool(error)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Audio {
    pub stream: i32,
    pub duration_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub label: Option<String>,
    pub tags: Metadata,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub cover_stream: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) markers: Option<Vec<recognition::overdrive::Marker>>,
    pub chapters: Arc<[Chapter]>,
    #[serde(default)]
    pub format: Option<DirectFormat>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DirectFormat {
    pub container: String,
    pub codec: String,
    pub content_type: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

// Keep CPU hashing and consecutive reads on a blocking thread per lane.
// A dropped caller (timeout, lease loss) also stops the read loop.
pub async fn hash(
    mut file: File,
    limit: u64,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<(Vec<u8>, i64)> {
    use std::io::Read;
    let cancel = stop.clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let result = (|| {
            let mut hash = Sha256::new();
            let mut bytes = 0_u64;
            let mut buffer = vec![0; 256 * 1024];
            loop {
                if *cancel.borrow() || send.is_closed() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    return Ok((hash.finalize().to_vec(), bytes as i64));
                }
                bytes += n as u64;
                if bytes > limit {
                    return Err(io::ErrorKind::FileTooLarge.into());
                }
                hash.update(&buffer[..n]);
            }
        })();
        let _ = send.send(result);
    });
    tokio::select! {
        biased;
        _ = stop.wait_for(|x| *x) => Err(io::ErrorKind::Interrupted.into()),
        result = receive => result.map_err(io::Error::other)?,
    }
}

// One pass through the bounded verified source. ADTS stores the
// sample rate, frame length and AAC block count in each frame header.
pub(crate) async fn adts_duration(
    file: File,
    size: u64,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<i64> {
    async fn duration(file: File, mut left: u64) -> io::Result<i64> {
        let mut reader =
            tokio::io::BufReader::with_capacity(128 * 1024, tokio::fs::File::from_std(file));
        let rates = [
            96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
        ];
        let mut blocks = 0i64;
        let mut rate = None;
        let mut header = [0; 7];
        let mut buffer = [0; 8192];
        while left > 0 {
            reader.read_exact(&mut header[..3]).await?;
            if &header[..3] == b"ID3" {
                let mut rest = [0; 7];
                reader.read_exact(&mut rest).await?;
                let tag_size = id3v2_size(&rest)?;
                left = left
                    .checked_sub(10 + tag_size)
                    .ok_or(io::ErrorKind::InvalidData)?;
                reader.seek(SeekFrom::Current(tag_size as i64)).await?;
                continue;
            }
            if &header[..3] == b"TAG" && left == 128 {
                break;
            }
            reader.read_exact(&mut header[3..]).await?;
            let frame_rate = rates.get(usize::from((header[2] >> 2) & 15)).copied();
            let length = usize::from(header[3] & 3) * 2048
                + usize::from(header[4]) * 8
                + usize::from(header[5] >> 5);
            if header[0] != 255
                || header[1] & 0xf6 != 0xf0
                || frame_rate.is_none()
                || rate.is_some_and(|previous| Some(previous) != frame_rate)
                || length < if header[1] & 1 == 0 { 9 } else { 7 }
                || length as u64 > left
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            reader.read_exact(&mut buffer[..length - 7]).await?;
            blocks += i64::from(header[6] & 3) + 1;
            rate = frame_rate;
            left -= length as u64;
        }
        let rate = rate.ok_or(io::ErrorKind::InvalidData)?;
        Ok((blocks * 1_024_000 + rate / 2) / rate)
    }
    tokio::select! {
        result = duration(file, size) => result,
        _ = stop.wait_for(|x| *x) => Err(io::ErrorKind::Interrupted.into()),
    }
}

// The four ID3v2 size octets store seven bits each. ID3v2.4 can
// also append a ten-byte footer outside that declared size.
fn id3v2_size(header: &[u8; 7]) -> io::Result<u64> {
    let [version, revision, flags, size @ ..] = *header;
    if !(2..=4).contains(&version) || revision == 255 || size.iter().any(|byte| byte & 128 != 0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let payload = size
        .into_iter()
        .fold(0, |length, byte| (length << 7) | u64::from(byte));
    Ok(payload + 10 * u64::from(version == 4 && flags & 0x10 != 0))
}

pub(crate) fn remux_duration_tolerance(duration_ms: i64) -> i64 {
    100.max(duration_ms / 50)
}

pub(super) async fn probe(
    pg: &Pg,
    file: &File,
    input: super::ScanInput<'_>,
    lane: usize,
    calls: &mut i64,
    stop: &mut watch::Receiver<bool>,
) -> Result<Probe, ProbeFailure> {
    probe_owned(
        file,
        input.settings,
        process::scan_slot(input.job.slot, lane),
        Some((pg, input.job, input.lease)),
        calls,
        stop,
        None,
    )
    .await
}

/// MP4 carries chapters in a separate track. Encoding can trim MP3 padding
/// from the audio while leaving the chapter track on the source timeline.
/// Only worker-generated files have an independently verified track length.
/// The caller still checks audio duration, every chapter and the decoded file.
pub(crate) async fn probe_derived(
    pg: &Pg,
    file: &File,
    settings: &Settings,
    job: Execution,
    source_duration_ms: i64,
    stop: &mut watch::Receiver<bool>,
    lease: &watch::Receiver<u64>,
) -> Result<Probe, ProbeFailure> {
    probe_owned(
        file,
        settings,
        job.slot,
        Some((pg, job, lease)),
        &mut 0,
        stop,
        Some(source_duration_ms),
    )
    .await
}

pub(super) async fn probe_import(
    file: &File,
    settings: &Settings,
    stop: &mut watch::Receiver<bool>,
) -> Result<Probe, ProbeFailure> {
    probe_owned(
        file,
        settings,
        process::IMPORT_SLOT,
        None,
        &mut 0,
        stop,
        None,
    )
    .await
}

async fn probe_owned(
    file: &File,
    settings: &Settings,
    slot: i16,
    owner: Option<(&Pg, Execution, &watch::Receiver<u64>)>,
    calls: &mut i64,
    stop: &mut watch::Receiver<bool>,
    verified_track_ms: Option<i64>,
) -> Result<Probe, ProbeFailure> {
    let args = [
        "-v",
        "error",
        "-max_alloc",
        "33554432",
        "-threads",
        "1",
        "-probesize",
        "5000000",
        "-analyzeduration",
        "5000000",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        INPUT_FORMATS,
        "-show_error",
        "-show_entries",
        "stream=index,codec_type,codec_name,profile,sample_rate,channels,duration,start_time:stream_disposition=attached_pic:stream_tags:format=duration,format_name,start_time:format_tags:chapter=start_time,end_time:chapter_tags=title:error=code",
        "-of",
        "json=compact=1",
        "-i",
        "/proc/self/fd/3",
    ];
    let outcome = run_tool(
        file,
        settings,
        slot,
        owner,
        Some(calls),
        stop,
        Tool {
            path: &settings.ffprobe,
            arguments: &args,
            read: |out| read_probe(out, settings.probe_bytes),
        },
    )
    .await;
    let (status, data) = match outcome {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
            return Ok(Probe::Invalid("PROBE_OUTPUT_LIMIT".into()));
        }
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return Err(ProbeFailure::Retry("PROBE_TIMEOUT"));
        }
        Err(error) => return Err(error.into()),
    };
    match status.code() {
        Some(process::TIMED_OUT) => return Err(ProbeFailure::Retry("PROBE_TIMEOUT")),
        Some(process::STOPPED) => return Err(io::Error::from(io::ErrorKind::Interrupted).into()),
        _ => {}
    }
    if status.success() {
        let probe = data.map_err(io::Error::other)?;
        return Ok(
            match parse(probe, settings.max_chapters, verified_track_ms) {
                Some(audio) => Probe::Valid(Box::new(audio)),
                None => Probe::Invalid("NO_VERIFIED_TIMELINE".into()),
            },
        );
    }
    // FFmpeg's structured input errors encoded with FFERRTAG.
    const INVALID_DATA: i64 = -(i32::from_le_bytes(*b"INDA") as i64);
    const END_OF_FILE: i64 = -(i32::from_le_bytes(*b"EOF ") as i64);
    let code = data.ok().and_then(|output| output.error["code"].as_i64());
    if status.code() == Some(1) && matches!(code, Some(INVALID_DATA | END_OF_FILE)) {
        return Ok(Probe::Invalid("PROBE_REJECTED".into()));
    }
    // A structured input error proves the executable reached the source. EIO can
    // mean either a truncated container or a temporary read failure.
    if status.code() == Some(1)
        && let Some(input_error) = code
    {
        tracing::info!(event = "scan_ffprobe_input_retry", slot, input_error);
        let diagnostic = if input_error == -i64::from(libc::EIO) {
            "PROBE_IO_RETRY"
        } else {
            "PROBE_INPUT_RETRY"
        };
        return Err(ProbeFailure::Retry(diagnostic));
    }
    tracing::warn!(
        event = "scan_ffprobe_failed",
        slot,
        exit_code = status.code(),
        input_error = code
    );
    Err(io::Error::other("FFprobe did not report a structured input result").into())
}

struct Tool<'a, F> {
    path: &'a std::path::Path,
    arguments: &'a [&'a str],
    read: F,
}

/// Both tools are supervised under the scan's existing slot, cancellation
/// signal and generation lease. No external path is sent to the subprocess.
async fn run_tool<T, F, R>(
    file: &File,
    settings: &Settings,
    slot: i16,
    owner: Option<(&Pg, Execution, &watch::Receiver<u64>)>,
    mut calls: Option<&mut i64>,
    stop: &mut watch::Receiver<bool>,
    tool: Tool<'_, F>,
) -> io::Result<(std::process::ExitStatus, T)>
where
    F: FnOnce(tokio::process::ChildStdout) -> R,
    R: Future<Output = io::Result<T>>,
{
    let (mut command, mut socket) = process::command(
        file,
        &settings.media_dir,
        slot,
        tool.path,
        tool.arguments,
        settings.probe_timeout,
        settings.probe_grace,
    )?;
    let mut child = command.spawn()?;
    // The pre-exec closure owns the supervisor end until the Command is dropped.
    drop(command);
    let pid = child.id().expect("new supervisor PID");
    let output = child.stdout.take().unwrap();
    let mut errors = child.stderr.take().unwrap();
    let mut renewals = owner.map(|(_, _, lease)| lease.clone());
    let mut probe_gauge = None;
    let worker = async {
        if socket.read_u8().await? != b'L' {
            return Err(io::Error::other("probe supervisor handshake failed"));
        }
        let deadline = if let Some((pg, job, _)) = owner {
            let current = execution::check(pg, job)
                .await
                .map_err(|error| io::Error::other(error.category()))?;
            let deadline = *renewals.as_mut().expect("worker lease").borrow_and_update();
            if !current || deadline <= process::clock_ms() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if calls.is_some() {
                probe_gauge = Some(pg.metrics().probe_started());
            }
            tracing::info!(event=if calls.is_some() {"scan_ffprobe_started"} else {"scan_cover_started"}, job_id=%job.job_id, generation=job.generation, supervisor_pid=pid);
            deadline
        } else {
            process::clock_ms() + settings.probe_timeout.as_millis() as u64
        };
        socket.write_all(&deadline.to_ne_bytes()).await?;
        if let Some(count) = calls.as_deref_mut() {
            *count += 1;
        }
        let read = async {
            // Diagnostics are not parsed. Drain them without buffering so a
            // verbose input cannot deadlock the tool or exhaust a byte quota.
            let mut sink = tokio::io::sink();
            let (output, _) =
                tokio::try_join!((tool.read)(output), tokio::io::copy(&mut errors, &mut sink))?;
            let status = child.wait().await?;
            Ok::<_, io::Error>((status, output))
        };
        let keepalive = async {
            let Some(renewals) = renewals.as_mut() else {
                return std::future::pending().await;
            };
            loop {
                renewals.changed().await.map_err(io::Error::other)?;
                let deadline = *renewals.borrow_and_update();
                // If the process is already exiting, its status and output
                // still determine the probe outcome.
                if socket.write_all(&deadline.to_ne_bytes()).await.is_err() {
                    return std::future::pending().await;
                }
            }
        };
        tokio::select! {
            result = read => result,
            result = keepalive => result,
        }
    };
    let outcome = tokio::select! {
        biased;
        _ = stop.wait_for(|x| *x) => Err(io::ErrorKind::Interrupted.into()),
        result = worker => result,
    };
    drop(socket);
    if outcome.is_err() {
        child.wait().await?;
    }
    if let Some((_, job, _)) = owner {
        tracing::info!(event=if calls.is_some() {"scan_ffprobe_reaped"} else {"scan_cover_reaped"}, job_id=%job.job_id, generation=job.generation, supervisor_pid=pid);
    }
    outcome
}

pub(super) async fn embedded_cover(
    pg: &Pg,
    file: &File,
    input: super::ScanInput<'_>,
    stream: i32,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<Vec<u8>> {
    let map = format!("0:{stream}");
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-max_alloc",
        "33554432",
        "-threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        INPUT_FORMATS,
        "-i",
        "/proc/self/fd/3",
        "-map",
        &map,
        "-frames:v",
        "1",
        "-c:v",
        "copy",
        "-f",
        "image2pipe",
        "pipe:1",
    ];
    let (status, bytes) = run_tool(
        file,
        input.settings,
        input.job.slot,
        Some((pg, input.job, input.lease)),
        None,
        stop,
        Tool {
            path: &input.settings.ffmpeg,
            arguments: &args,
            read: |out| read_limited(out, super::cover::INPUT_BYTES),
        },
    )
    .await?;
    if !status.success() || bytes.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

async fn read_limited(input: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut data).await?;
    if data.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(data)
}

// Most probes fit a small buffer. For long chapter lists, feed serde from
// the supervised pipe on a blocking thread while the async lease and
// cancellation loop stays responsive. Do not retain a whole raw JSON copy.
async fn read_probe(
    output: tokio::process::ChildStdout,
    limit: usize,
) -> io::Result<serde_json::Result<ProbeData>> {
    use std::io::Read;
    const PREFIX: u64 = 64 * 1024;
    struct Pipe(tokio::io::Take<tokio::process::ChildStdout>);
    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            tokio::runtime::Handle::current().block_on(self.0.read(buf))
        }
    }
    let budget = if limit == 0 {
        u64::MAX
    } else {
        limit as u64 + 1
    };
    let mut pipe = Pipe(output.take(budget));
    let mut prefix = Vec::new();
    (&mut pipe.0).take(PREFIX).read_to_end(&mut prefix).await?;
    if pipe.0.limit() == 0 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    if prefix.len() < PREFIX as usize {
        return Ok(serde_json::from_slice(&prefix));
    }
    tokio::task::spawn_blocking(move || {
        let stream = Read::chain(prefix.as_slice(), io::BufReader::new(&mut pipe));
        let parsed = serde_json::from_reader(stream);
        if pipe.0.limit() == 0 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(parsed)
    })
    .await
    .map_err(io::Error::other)?
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProbeData {
    error: serde_json::Value,
    streams: Vec<Stream>,
    format: Format,
    chapters: Vec<RawChapter>,
}

#[derive(Deserialize)]
struct Stream {
    index: i32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    profile: Option<String>,
    start_time: Option<String>,
    disposition: Option<Disposition>,
    duration: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Disposition {
    attached_pic: u8,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Format {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RawChapter {
    start_time: String,
    end_time: String,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

fn ms(value: &str) -> Option<i64> {
    let millis = (value.parse::<f64>().ok()? * 1000.0).round();
    (0.0..=(MAX_SAFE as f64))
        .contains(&millis)
        .then_some(millis as i64)
}

fn parse(data: ProbeData, max_chapters: usize, verified_track_ms: Option<i64>) -> Option<Audio> {
    let stream = data
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))?;
    let duration_ms = stream
        .duration
        .as_deref()
        .and_then(ms)
        .or_else(|| data.format.duration.as_deref().and_then(ms))
        .filter(|ms| *ms > 0)?;
    let format = playback_format(&data, stream);
    let cover_stream = data
        .streams
        .iter()
        .find(|s| {
            s.codec_type.as_deref() == Some("video")
                && s.disposition.as_ref().is_some_and(|d| d.attached_pic == 1)
                && matches!(s.codec_name.as_deref(), Some("mjpeg" | "png" | "webp"))
        })
        .map(|s| s.index);
    let tags: BTreeMap<_, _> = stream
        .tags
        .clone()
        .into_iter()
        .chain(data.format.tags)
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(key, value)| (key.to_ascii_lowercase(), value))
        .collect();
    let markers = tags
        .get("overdrive mediamarkers")
        .and_then(|raw| recognition::overdrive::parse(raw, max_chapters));
    let (tags, label, numbers) = recognition::audio_tags(&tags);
    if data.chapters.len() > max_chapters {
        return None;
    }
    let chapter_limit = duration_ms.max(verified_track_ms.unwrap_or_default());
    let chapters = data
        .chapters
        .into_iter()
        .enumerate()
        .filter_map(|(index, chapter)| {
            let start_ms = ms(&chapter.start_time)?;
            let end_ms = ms(&chapter.end_time)?;
            (start_ms < duration_ms && start_ms < end_ms && end_ms <= chapter_limit).then(|| {
                Chapter {
                    title: chapter
                        .tags
                        .get("title")
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| format!("Chapter {}", index + 1), |s| clean(s, 256)),
                    start_ms,
                    end_ms,
                }
            })
        })
        .collect();
    Some(Audio {
        stream: stream.index,
        duration_ms,
        sample_rate: stream
            .sample_rate
            .as_deref()
            .and_then(|rate| rate.parse().ok()),
        channels: stream.channels,
        profile: stream.profile.clone(),
        label,
        tags,
        track_number: numbers.track,
        disc_number: numbers.disc,
        cover_stream,
        markers,
        chapters,
        format: Some(format),
    })
}

fn playback_format(data: &ProbeData, stream: &Stream) -> DirectFormat {
    let container = match data.format.format_name.as_str() {
        "mov,mp4,m4a,3gp,3g2,mj2" => "mp4",
        "matroska,webm" => "matroska",
        other => other,
    };
    let codec = stream.codec_name.as_deref().unwrap_or("unknown");
    let single_audio = data
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        .count()
        == 1;
    let audio_only = data.streams.iter().all(|s| {
        s.codec_type.as_deref() != Some("video")
            || s.disposition.as_ref().is_some_and(|d| d.attached_pic == 1)
    });
    // Some M4A muxers leave ~114 ms of AAC priming in both start times.
    // Only widen that case. Never let an edit list shift an entire chapter,
    // or an unrelated video/alternate soundtrack through the raw-file path.
    let tolerance = if (container, codec) == ("mp4", "aac") {
        0.250
    } else {
        0.050
    };
    let near_zero = |start: Option<&str>| {
        start.is_none_or(|value| {
            value
                .parse::<f64>()
                .is_ok_and(|seconds| seconds.abs() <= tolerance)
        })
    };
    let content_type = match (container, codec) {
        ("mp3", "mp3") => Some("audio/mpeg"),
        ("mp4", "aac" | "alac") => Some("audio/mp4"),
        ("flac", "flac") => Some("audio/flac"),
        ("ogg", "opus" | "vorbis") => Some("audio/ogg"),
        ("wav", "pcm_s16le" | "pcm_s24le" | "pcm_s32le" | "pcm_f32le" | "pcm_u8") => {
            Some("audio/wav")
        }
        _ => None,
    };
    DirectFormat {
        container: container.to_owned(),
        codec: codec.to_owned(),
        content_type: content_type
            .filter(|_| {
                single_audio
                    && audio_only
                    && near_zero(stream.start_time.as_deref())
                    && near_zero(data.format.start_time.as_deref())
            })
            .map(str::to_owned),
    }
}

pub fn clean(value: &str, limit: usize) -> String {
    value.chars().filter(|&ch| ch != '\0').take(limit).collect()
}

pub const POLL_CANCEL: Duration = Duration::from_millis(100);

#[cfg(test)]
mod tests {
    use super::*;

    fn mp4() -> ProbeData {
        serde_json::from_str(r#"{
            "streams": [{"index": 0, "codec_type": "audio", "codec_name": "aac", "duration": "46.000000"}],
            "format": {"format_name":"mov,mp4,m4a,3gp,3g2,mj2", "duration": "46.028000"},
            "chapters": [
                {"start_time": "0", "end_time":"30.000", "tags":{"title":"First"}},
                {"start_time": "30.000", "end_time":"46.028", "tags":{"title":"Second"}}
            ]
        }"#).unwrap()
    }

    #[test]
    fn aac_priming_preserves_the_original_audio_timeline() {
        for start in ["0.113991", "-0.113991", "0.250", "-0.250"] {
            let mut data = mp4();
            data.format.start_time = Some(start.into());
            data.streams[0].start_time = Some(start.into());
            let audio = parse(data, 10, None).unwrap();
            assert_eq!(audio.duration_ms, 46_000);
            assert_eq!(
                audio.format.unwrap().content_type.as_deref(),
                Some("audio/mp4")
            );
        }
        for start in ["0.250001", "-0.251", "NaN", "inf", "bad"] {
            let mut data = mp4();
            data.format.start_time = Some(start.into());
            assert!(
                playback_format(&data, &data.streams[0])
                    .content_type
                    .is_none()
            );
            data.streams[0].start_time = data.format.start_time.take();
            assert!(
                playback_format(&data, &data.streams[0])
                    .content_type
                    .is_none()
            );
        }
    }

    #[test]
    fn aac_tolerance_does_not_relax_other_direct_play_guards() {
        let mut data = mp4();
        data.streams[0].start_time = Some("0.114".into());
        data.streams[0].codec_name = Some("alac".into());
        assert!(
            playback_format(&data, &data.streams[0])
                .content_type
                .is_none()
        );
        data.streams[0].codec_name = Some("aac".into());
        data.streams.push(mp4().streams.remove(0));
        assert!(
            playback_format(&data, &data.streams[0])
                .content_type
                .is_none()
        );
        data.streams[1].codec_type = Some("video".into());
        assert!(
            playback_format(&data, &data.streams[0])
                .content_type
                .is_none()
        );
        data.streams[1].disposition = Some(Disposition { attached_pic: 1 });
        assert!(
            playback_format(&data, &data.streams[0])
                .content_type
                .is_some()
        );
    }

    #[test]
    fn derived_chapters_follow_verified_timeline_without_extending_audio() {
        let output = parse(mp4(), 2, Some(46_028)).unwrap();
        assert_eq!(output.duration_ms, 46_000);
        assert_eq!(output.chapters.len(), 2);
        assert_eq!(output.chapters[1].title, "Second");
        assert_eq!(output.chapters[1].end_ms, 46_028);
    }

    #[test]
    fn source_chapters_cannot_use_unverified_container_padding() {
        let original = parse(mp4(), 2, None).unwrap();
        assert_eq!(original.chapters.len(), 1);
        assert_eq!(original.chapters[0].end_ms, 30_000);
        assert_eq!(parse(mp4(), 2, Some(46_027)).unwrap().chapters.len(), 1);
        let mut outside = mp4();
        outside.chapters[1].start_time = "46.001".into();
        assert_eq!(parse(outside, 2, Some(46_028)).unwrap().chapters.len(), 1);
        assert!(parse(mp4(), 1, Some(46_028)).is_none());
    }
}
