use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, SeekFrom},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::watch,
};

use crate::pg::catalog::{Fields, MAX_SAFE};

use super::{
    Settings,
    execution::{self, Execution},
    process,
};
use crate::pg::Pg;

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
    pub tags: Fields,
    pub chapters: Vec<Chapter>,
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

pub async fn hash(
    file: File,
    limit: u64,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<(Vec<u8>, i64)> {
    let mut file = tokio::fs::File::from_std(file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
        let count = tokio::select! {
            biased;
            _ = stop.wait_for(|x| *x) => return Err(io::ErrorKind::Interrupted.into()),
            count = file.read(&mut buf) => count?,
        };
        if count == 0 {
            return Ok((hasher.finalize().to_vec(), bytes as i64));
        }
        bytes += count as u64;
        if bytes > limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        hasher.update(&buf[..count]);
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

pub async fn probe(
    pg: &Pg,
    file: &File,
    settings: &Settings,
    job: Execution,
    calls: &mut i64,
    stop: &mut watch::Receiver<bool>,
    lease: &watch::Receiver<u64>,
) -> Result<Probe, ProbeFailure> {
    probe_owned(
        file,
        settings,
        job.slot,
        Some((pg, job, lease)),
        calls,
        stop,
    )
    .await
}

pub(super) async fn probe_import(
    file: &File,
    settings: &Settings,
    stop: &mut watch::Receiver<bool>,
) -> Result<Probe, ProbeFailure> {
    probe_owned(file, settings, process::IMPORT_SLOT, None, &mut 0, stop).await
}

async fn probe_owned(
    file: &File,
    settings: &Settings,
    slot: i16,
    owner: Option<(&Pg, Execution, &watch::Receiver<u64>)>,
    calls: &mut i64,
    stop: &mut watch::Receiver<bool>,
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
        "mp3,mov,aac,flac,wav,ogg,matroska,asf",
        "-show_error",
        "-show_entries",
        "stream=index,codec_type,codec_name,profile,sample_rate,channels,duration,start_time:stream_disposition=attached_pic:stream_tags:format=duration,format_name,start_time:format_tags:chapter=start_time,end_time:chapter_tags:error=code",
        "-of",
        "json",
        "-i",
        "/proc/self/fd/3",
    ];
    let (mut command, mut socket) = process::command(
        file,
        &settings.media_dir,
        slot,
        &settings.ffprobe,
        &args,
        settings.probe_timeout,
        settings.probe_grace,
    )?;
    let mut child = command.spawn()?;
    // The pre-exec closure owns the supervisor end until the Command is dropped.
    drop(command);
    let pid = child.id().expect("new supervisor PID");
    let output = child.stdout.take().unwrap();
    let errors = child.stderr.take().unwrap();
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
            probe_gauge = Some(pg.metrics().probe_started());
            tracing::info!(event="scan_ffprobe_started", job_id=%job.job_id, generation=job.generation, supervisor_pid=pid);
            deadline
        } else {
            process::clock_ms() + settings.probe_timeout.as_millis() as u64
        };
        socket.write_all(&deadline.to_ne_bytes()).await?;
        *calls += 1;
        let read = async {
            let (output, _) =
                tokio::try_join!(read_limited(output, settings.probe_bytes), async {
                    read_limited(errors, 8192).await.map_err(io::Error::other)
                },)?;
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
        tracing::info!(event="scan_ffprobe_reaped", job_id=%job.job_id, generation=job.generation, supervisor_pid=pid);
    }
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
        let probe: ProbeData = serde_json::from_slice(&data).map_err(io::Error::other)?;
        return Ok(match parse(probe, settings.max_chapters) {
            Some(audio) => Probe::Valid(Box::new(audio)),
            None => Probe::Invalid("NO_VERIFIED_TIMELINE".into()),
        });
    }
    // FFmpeg's structured input errors encoded with FFERRTAG.
    const INVALID_DATA: i64 = -(i32::from_le_bytes(*b"INDA") as i64);
    const END_OF_FILE: i64 = -(i32::from_le_bytes(*b"EOF ") as i64);
    let code = serde_json::from_slice::<serde_json::Value>(&data)
        .ok()
        .and_then(|output| output["error"]["code"].as_i64());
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

async fn read_limited(input: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut data).await?;
    if data.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(data)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProbeData {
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

fn parse(data: ProbeData, max_chapters: usize) -> Option<Audio> {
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
    let tags: BTreeMap<_, _> = stream
        .tags
        .clone()
        .into_iter()
        .chain(data.format.tags)
        .map(|(key, value)| (key.to_ascii_lowercase(), value))
        .collect();
    let tag = |key: &str, limit: usize| {
        tags.get(key)
            .filter(|s| !s.trim().is_empty())
            .map(|s| clean(s, limit))
    };
    let single = |key| tag(key, 256).map(|name| vec![name]);
    let fields = Fields {
        title: tag("album", 512).or_else(|| tag("title", 512)),
        authors: single("album_artist").or_else(|| single("artist")),
        narrators: single("narrator").or_else(|| single("composer")),
        series: single("series"),
        description: tag("description", 8192)
            .or_else(|| tag("comment", 8192))
            .map(Some),
        tags: tag("genre", 128).map(|name| vec![name]),
        aliases: None,
    };
    if data.chapters.len() > max_chapters {
        return None;
    }
    let chapters = data
        .chapters
        .into_iter()
        .enumerate()
        .filter_map(|(index, chapter)| {
            let start_ms = ms(&chapter.start_time)?;
            let end_ms = ms(&chapter.end_time)?;
            (start_ms < end_ms && end_ms <= duration_ms).then(|| Chapter {
                title: chapter
                    .tags
                    .get("title")
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| format!("Chapter {}", index + 1), |s| clean(s, 256)),
                start_ms,
                end_ms,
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
        label: tag("title", 256),
        tags: fields,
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
    let near_zero = |start: Option<&str>| {
        start.is_none_or(|value| {
            value
                .parse::<f64>()
                .is_ok_and(|seconds| seconds.abs() <= 0.050)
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
