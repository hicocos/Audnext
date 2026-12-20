use std::{io::Write, os::fd::FromRawFd, path::Path};

use sha2::{Digest, Sha256};

use sqlx::Connection;
use tokio::{
    sync::watch,
    time::{Duration, sleep},
};
use uuid::Uuid;

use super::*;

struct Playlist {
    durations: Vec<i64>,
    sealed: bool,
}

impl Playlist {
    async fn read(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join("encoder.m3u8");
        let bytes = match crate::local_file::read_async(path, 512 * 1024).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let text = std::str::from_utf8(&bytes).map_err(|_| Failure("DERIVED_INVALID_OUTPUT"))?;
        let mut lines = text.lines();
        if lines.next() != Some("#EXTM3U") {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        let mut durations = Vec::new();
        let mut initialized = false;
        let mut sealed = false;
        while let Some(line) = lines.next() {
            if let Some(duration) = line
                .strip_prefix("#EXTINF:")
                .and_then(|line| line.strip_suffix(','))
            {
                let seconds: f64 = duration
                    .parse()
                    .map_err(|_| Failure("DERIVED_INVALID_OUTPUT"))?;
                let expected = segment_name(durations.len());
                if !initialized
                    || sealed
                    || !(0.001..=11.0).contains(&seconds)
                    || lines.next() != Some(expected.as_str())
                    || durations.len() == 4096
                {
                    return Err(Failure("DERIVED_INVALID_OUTPUT"));
                }
                durations.push((seconds * 1_000_000.0).round() as i64);
            } else if line == "#EXT-X-MAP:URI=\"init.mp4\"" {
                initialized = true;
            } else if line == "#EXT-X-ENDLIST" {
                sealed = true;
            } else if !line.starts_with('#') && !line.is_empty() {
                return Err(Failure("DERIVED_INVALID_OUTPUT"));
            }
        }
        Ok(Some(Self { durations, sealed }))
    }
}

fn segment_name(index: usize) -> String {
    format!("seg-{index:05}.m4s")
}

const INIT_LIMIT: u64 = 64 * 1024;
const PART_LIMIT: u64 = 512 * 1024;

struct Init {
    id: Uuid,
    data: Vec<u8>,
}

struct Stream {
    init: Option<Init>,
    segments: Vec<(Uuid, i64)>,
    duration_us: i64,
    next_tick: u64,
}

impl Attempt<'_> {
    pub(super) async fn hls(
        &self,
        version: (Uuid, String),
        input: &Source,
        window: Window,
        budget: i64,
    ) -> Result<Publication> {
        let (file, source) = self.open_source(input).await?;
        let source = [source];
        let mut args = base_args();
        let origin = window.origin;
        let expected = window.duration(input);
        let segment_seconds = window.segment_seconds;
        if origin > 0 {
            let at = args.iter().position(|arg| arg == "-i").unwrap();
            args.splice(
                at..at,
                [
                    "-ss".into(),
                    format!("{}.{:03}", origin / 1000, origin % 1000),
                ],
            );
        }
        args.extend([
            "-map".into(),
            format!("0:{}", input.stream),
            "-t".into(),
            format!("{}.{:03}", expected / 1000, expected % 1000),
        ]);
        args.extend(["-map_metadata", "-1", "-map_chapters", "-1"].map(str::to_owned));
        codec(&mut args, false);
        args.extend([
            "-f".into(),
            "hls".into(),
            "-hls_time".into(),
            segment_seconds.to_string(),
            "-hls_list_size".into(),
            "0".into(),
            "-hls_playlist_type".into(),
            "event".into(),
            "-hls_segment_type".into(),
            "fmp4".into(),
            "-hls_flags".into(),
            "temp_file".into(),
            "-hls_fmp4_init_filename".into(),
            "init.mp4".into(),
            "-hls_segment_filename".into(),
            path_arg(&self.dir.join("seg-%05d.m4s"))?,
            path_arg(&self.dir.join("encoder.m3u8"))?,
        ]);
        let (stop, halted) = watch::channel(false);
        let (encoding, mut encoded) = watch::channel(None);
        let encode = async {
            let limits = ToolLimits {
                duration_ms: 0,
                staging: budget,
                file: PART_LIMIT as i64,
                pcm_bytes: None,
            };
            let result = self
                .tool_with_stop(&file, &args, limits, halted)
                .await
                .map(|_| ());
            encoding.send_replace(Some(result));
        };
        let validate = async {
            let mut stream = Stream {
                init: None,
                segments: Vec::new(),
                duration_us: 0,
                next_tick: 0,
            };
            let origin = input.offset + origin;
            loop {
                let state = *encoded.borrow_and_update();
                let finished = match state {
                    Some(result) => {
                        result?;
                        true
                    }
                    None => false,
                };
                if let Some(mut pending) = self
                    .snapshot(
                        &mut stream,
                        version.0,
                        origin,
                        (expected, segment_seconds + 1),
                        finished,
                    )
                    .await?
                {
                    if finished {
                        return Ok(pending);
                    }
                    if let Some(Err(error)) = *encoded.borrow() {
                        return Err(error);
                    }
                    pending.version = Some(version.clone());
                    let mut conn = self.runtime.pg().acquire_for_scan().await?;
                    let mut tx = conn.begin().await.map_err(Error::from)?;
                    cache::lock(&mut tx).await?;
                    execution::guard(&mut tx, self.job).await?;
                    if !source[0].unchanged().await {
                        return Err(Failure("DERIVED_SOURCE_CHANGED"));
                    }
                    self.publish(&mut tx, &pending).await?;
                    tx.commit().await.map_err(Error::from)?;
                    tracing::info!(event="derived_snapshot_published", job_id=%self.job.job_id,
                        generation=self.job.generation, coverage_ms=pending.coverage, segments=stream.segments.len());
                }
                tokio::select! {
                    _ = encoded.changed() => {}
                    _ = sleep(Duration::from_millis(100)) => {}
                }
            }
        };
        // Poll both sides throughout validation and publication so the live
        // encoder keeps receiving lease updates while the decoder is busy.
        let publish = async {
            let result = validate.await;
            if result.is_err() {
                stop.send_replace(true);
            }
            result
        };
        let (_, final_snapshot) = tokio::join!(encode, publish);
        Ok(Publication {
            sources: Vec::from(source),
            ..final_snapshot?
        })
    }

    pub(super) async fn transport(
        &self,
        input: &Source,
        window: Window,
        budget: i64,
    ) -> Result<Publication> {
        let duration = window.duration(input);
        if duration > 12_120 {
            return Err(Failure("DERIVED_LIMIT"));
        }
        let (file, source) = self.open_source(input).await?;
        let mut args = base_args();
        // Align both ends on the book's 48 kHz AAC-LC frame grid. Rounding
        // segment lengths independently would accumulate a frame on every
        // other boundary, and restarting the encoder adds a priming packet.
        let frame = |ms: i64| (ms * 48 + 512) / 1024;
        let origin = input.offset + window.origin;
        let start = frame(origin);
        let samples = (frame(origin + duration) - start).max(1) * 1024;
        let seconds = |frames: i64| format!("{:.6}", frames as f64 * 1024.0 / 48000.0);
        if window.origin > 0 {
            let at = args.iter().position(|s| s == "-i").unwrap();
            args.splice(at..at, ["-ss".into(), seconds(start - frame(input.offset))]);
        }
        args.extend([
            "-map".into(),
            format!("0:{}", input.stream),
            "-af".into(),
            format!("aresample=48000,apad=pad_len=5760,atrim=end_sample={samples}"),
        ]);
        args.extend(["-map_metadata", "-1", "-map_chapters", "-1"].map(str::to_owned));
        codec(&mut args, false);
        let path = self.dir.join("segment.ts");
        args.extend([
            "-bsf:a".into(),
            "noise=drop=not(n)".into(),
            "-muxdelay".into(),
            "0".into(),
            "-output_ts_offset".into(),
            seconds(start),
            "-f".into(),
            "mpegts".into(),
            path_arg(&path)?,
        ]);
        self.tool(&file, &args, budget.min(PART_LIMIT as i64), duration)
            .await?;
        let data = crate::local_file::read_async(&path, PART_LIMIT as usize).await?;
        if data.is_empty()
            || !data.len().is_multiple_of(188)
            || data.chunks_exact(188).any(|p| p[0] != 0x47)
        {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        self.validate_audio(&[], &data, samples as u64 * 2).await?;
        let sealed = self.seal_part(path, &data, origin, PART_LIMIT).await?;
        Ok(Publication {
            sources: vec![source],
            files: vec![sealed],
            coverage: duration,
            ..Default::default()
        })
    }

    async fn validate_audio(&self, init: &[u8], part: &[u8], pcm_bytes: u64) -> Result<()> {
        // Decode the exact bounded bytes that were structurally checked.
        // The staging digests below bind publication to these same bytes.
        let fd = unsafe {
            libc::memfd_create(
                c"audiobook-hls-validation".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut input = unsafe { File::from_raw_fd(fd) };
        input.write_all(init)?;
        input.write_all(part)?;
        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, seals) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let args = [
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-err_detect",
            "explode",
            "-max_alloc",
            "33554432",
            "-threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-f",
            if init.is_empty() { "mpegts" } else { "mov" },
            "-i",
            "/proc/self/fd/3",
            "-map",
            "0:a:0",
            "-threads",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ]
        .map(str::to_owned);
        let (_stop, stopped) = watch::channel(false);
        let limits = ToolLimits {
            duration_ms: 0,
            staging: 0,
            file: 0,
            pcm_bytes: Some(pcm_bytes),
        };
        if self.tool_with_stop(&input, &args, limits, stopped).await? != pcm_bytes {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        Ok(())
    }

    async fn seal_part(
        &self,
        path: PathBuf,
        data: &[u8],
        origin: i64,
        limit: u64,
    ) -> Result<VerifiedFile> {
        let id = Uuid::new_v4();
        tokio::fs::rename(path, self.dir.join(id.to_string())).await?;
        let verified = self
            .verify(id, "segments", None, origin, limit as i64)
            .await?;
        if verified.digest.as_slice() != Sha256::digest(data).as_slice() {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        Ok(verified)
    }

    async fn snapshot(
        &self,
        stream: &mut Stream,
        version: Uuid,
        origin: i64,
        limits: (i64, u32),
        finished: bool,
    ) -> Result<Option<Publication>> {
        let (expected, target) = limits;
        let Some(list) = Playlist::read(&self.dir).await? else {
            return if finished {
                Err(Failure("DERIVED_INVALID_OUTPUT"))
            } else {
                Ok(None)
            };
        };
        if list.durations.len() < stream.segments.len()
            || !stream
                .segments
                .iter()
                .zip(&list.durations)
                .all(|((_, duration), actual)| duration == actual)
            || (finished && (!list.sealed || list.durations.is_empty()))
        {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        if !finished && (list.durations.len() == stream.segments.len() || list.sealed) {
            return Ok(None);
        }
        let mut files = Vec::new();
        if stream.init.is_none() {
            let path = self.dir.join("init.mp4");
            let data = crate::local_file::read_async(&path, INIT_LIMIT as usize).await?;
            validate_init(&data)?;
            let verified = self.seal_part(path, &data, origin, INIT_LIMIT).await?;
            stream.init = Some(Init {
                id: verified.id,
                data,
            });
            files.push(verified);
        }
        let init = stream.init.as_ref().unwrap();
        for (index, &duration) in list
            .durations
            .iter()
            .enumerate()
            .skip(stream.segments.len())
        {
            let path = self.dir.join(segment_name(index));
            let data = crate::local_file::read_async(&path, PART_LIMIT as usize).await?;
            let (next, packets) = validate_fragment(&data, stream.next_tick, duration)?;
            // Each AAC-LC access unit from the fixed encoder decodes to
            // 1024 mono PCM samples at 16 bits, including the final frame.
            self.validate_audio(&init.data, &data, packets * 1024 * 2)
                .await?;
            let verified = self
                .seal_part(path, &data, origin + stream.duration_us / 1000, PART_LIMIT)
                .await?;
            stream.segments.push((verified.id, duration));
            files.push(verified);
            stream.duration_us += duration;
            stream.next_tick = next;
        }
        let coverage = stream.duration_us / 1000;
        if coverage > expected + 120 || (finished && (coverage - expected).abs() > 120) {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        let mut manifest = String::new();
        manifest.push_str(&format!("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-START:TIME-OFFSET=0,PRECISE=YES\n"));
        let init = init.id;
        manifest.push_str(&format!(
            "#EXT-X-MAP:URI=\"/api/v1/media/{version}/segments/{init}\"\n"
        ));
        for (id, us) in &stream.segments {
            manifest.push_str(&format!(
                "#EXTINF:{}.{:06},\n/api/v1/media/{version}/segments/{id}\n",
                us / 1_000_000,
                us % 1_000_000
            ));
        }
        if finished {
            manifest.push_str("#EXT-X-ENDLIST\n");
        }
        let id = Uuid::new_v4();
        tokio::fs::write(self.dir.join(id.to_string()), &manifest).await?;
        files.push(
            self.verify(id, "manifests", None, origin, 512 * 1024)
                .await?,
        );
        Ok(Some(Publication {
            files,
            snapshot: Some(id),
            coverage: if finished { expected } else { coverage },
            ..Publication::default()
        }))
    }
}

fn boxes(mut data: &[u8]) -> Result<Vec<(&[u8], &[u8])>> {
    let mut result = Vec::new();
    while !data.is_empty() {
        let header = data.get(..8).ok_or(Failure("DERIVED_INVALID_OUTPUT"))?;
        let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        if !(8..=data.len()).contains(&length) || result.len() >= 128 {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        result.push((&header[4..8], &data[8..length]));
        data = &data[length..];
    }
    Ok(result)
}

fn find<'a>(data: &'a [u8], name: &[u8]) -> Result<&'a [u8]> {
    boxes(data)?
        .into_iter()
        .find(|(kind, _)| *kind == name)
        .map(|(_, data)| data)
        .ok_or(Failure("DERIVED_INVALID_OUTPUT"))
}

fn validate_init(data: &[u8]) -> Result<()> {
    find(data, b"ftyp")?;
    let moov = find(data, b"moov")?;
    find(moov, b"mvex")?;
    let mdia = find(find(moov, b"trak")?, b"mdia")?;
    let handler = find(mdia, b"hdlr")?;
    let header = find(mdia, b"mdhd")?;
    let table = find(find(find(mdia, b"minf")?, b"stbl")?, b"stsd")?;
    let audio = find(
        table.get(8..).ok_or(Failure("DERIVED_INVALID_OUTPUT"))?,
        b"mp4a",
    )?;
    if handler.get(8..12) != Some(b"soun")
        || be32(header, 12)? != 48000
        || be32(audio, 24)? != 48000 << 16
    {
        return Err(Failure("DERIVED_INVALID_OUTPUT"));
    }
    Ok(())
}

fn be32(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or(Failure("DERIVED_INVALID_OUTPUT"))?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

fn validate_fragment(data: &[u8], expected_tick: u64, duration_us: i64) -> Result<(u64, u64)> {
    let moof = find(data, b"moof")?;
    let mdat = find(data, b"mdat")?;
    let traf = find(moof, b"traf")?;
    let tfhd = find(traf, b"tfhd")?;
    let tfdt = find(traf, b"tfdt")?;
    let trun = find(traf, b"trun")?;
    let start = if tfdt.first() == Some(&1) {
        (u64::from(be32(tfdt, 4)?) << 32) | u64::from(be32(tfdt, 8)?)
    } else {
        u64::from(be32(tfdt, 4)?)
    };
    let count = be32(trun, 4)? as usize;
    let flags = be32(trun, 0)?;
    let header_flags = be32(tfhd, 0)?;
    if start != expected_tick
        || !(1..=600).contains(&count)
        || flags & 1 == 0
        || header_flags & 1 != 0
        || header_flags & 0x020000 == 0
    {
        return Err(Failure("DERIVED_INVALID_OUTPUT"));
    }
    let moof_start = moof.as_ptr() as usize - data.as_ptr() as usize - 8;
    let mdat_start = mdat.as_ptr() as usize - data.as_ptr() as usize;
    if moof_start + be32(trun, 8)? as usize != mdat_start {
        return Err(Failure("DERIVED_INVALID_OUTPUT"));
    }
    let default_offset = 8 + 4 * usize::from(header_flags & 2 != 0);
    let default_duration = if header_flags & 8 != 0 {
        be32(tfhd, default_offset)?
    } else {
        0
    };
    let default_size = if header_flags & 16 != 0 {
        be32(
            tfhd,
            default_offset + 4 * usize::from(header_flags & 8 != 0),
        )?
    } else {
        0
    };
    let mut offset = 12 + 4 * usize::from(flags & 4 != 0);
    let mut ticks = 0u64;
    let mut length = 0u64;
    for _ in 0..count {
        let (duration, size) = (
            sample_field(trun, &mut offset, flags & 0x100 != 0, default_duration)?,
            sample_field(trun, &mut offset, flags & 0x200 != 0, default_size)?,
        );
        if duration == 0 || size == 0 {
            return Err(Failure("DERIVED_INVALID_OUTPUT"));
        }
        ticks += u64::from(duration);
        length += u64::from(size);
        offset += 4 * (usize::from(flags & 0x400 != 0) + usize::from(flags & 0x800 != 0));
    }
    if offset != trun.len()
        || length != mdat.len() as u64
        || (ticks as i64 * 1_000_000 / 48000 - duration_us).abs() > 45_000
    {
        return Err(Failure("DERIVED_INVALID_OUTPUT"));
    }
    Ok((start + ticks, count as u64))
}

fn sample_field(data: &[u8], offset: &mut usize, explicit: bool, default: u32) -> Result<u32> {
    if !explicit {
        return Ok(default);
    }
    let value = be32(data, *offset)?;
    *offset += 4;
    Ok(value)
}
