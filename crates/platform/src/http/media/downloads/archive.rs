//! Stream only authorized audio tracks. Never walk a book's directory or
//! trust a client filename. No temporary archive or database connection is
//! retained while waiting on a slow client.
use super::*;
use axum::{
    body::{Body, Bytes},
    extract::{Query, rejection::QueryRejection},
};
use futures_util::StreamExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    sync::Mutex,
};
use tokio::sync::mpsc;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(serde::Deserialize)]
pub(in crate::http) struct Selection {
    ids: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Entry {
    version_id: Uuid,
    track_id: Uuid,
    source_key: Option<Uuid>,
    size_bytes: i64,
    sha256: Vec<u8>,
    snapshot_unavailable: bool,
    container: Option<String>,
    ordinal: i32,
    label: Option<String>,
    book: i64,
}

impl Entry {
    fn name(&self, multiple: bool) -> String {
        let extension = abs_format(self.container.as_deref()).1;
        let name = playback::names::filename(self.label.as_deref(), self.ordinal, extension);
        if multiple {
            format!("{:03}/{name}", self.book)
        } else {
            name
        }
    }

    async fn open(&self, api: &Api) -> Result<Body, Problem> {
        let (file, stamp) = if let Some(key) = self.source_key {
            open_original(api, self.track_id, key).await?
        } else {
            let path = objects::path(&media_dir(), &self.sha256, self.size_bytes);
            let size = self.size_bytes as u64;
            tokio::task::spawn_blocking(move || {
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(&path)
                    .map_err(|_| Problem::Gone)?;
                let meta = file.metadata().map_err(|_| Problem::Gone)?;
                if !meta.is_file() || meta.len() != size {
                    return Err(Problem::Gone);
                }
                Ok((file, crate::scan::files::Stamp::from(meta)))
            })
            .await
            .map_err(|_| Problem::Unavailable("track_store"))??
        };
        Ok(original_body(file, stamp, 0, self.size_bytes as u64))
    }
}

pub(in crate::http) async fn download(
    State(api): State<Api>,
    Extension(principal): Extension<pg::identity::Principal>,
    method: Method,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    Path(path): Path<BTreeMap<String, String>>,
    query: Result<Query<Selection>, QueryRejection>,
) -> Result<Response, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let library = path
        .get("library")
        .map(|s| uuid(s).map_err(|_| Problem::Missing))
        .transpose()?;
    let multiple = library.is_some();
    let ids = if let Some(item) = path.get("item") {
        vec![uuid(item).map_err(|_| Problem::Missing)?]
    } else {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        for raw in query.ids.ok_or(Problem::Invalid)?.split(',') {
            let id = uuid(raw.trim())?;
            if seen.insert(id) {
                ids.push(id);
            }
        }
        ids
    };
    let user = principal.user_id;
    let mut conn = api.runtime.pg().acquire().await?;
    Channel::Audiobookshelf.download(&mut conn).await?;
    let mut tx = pg::catalog::read_snapshot(&mut conn).await?;
    let books: Vec<(Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT i.version_id,d.user_id IS NOT NULL FROM catalog_items i
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
         LEFT JOIN library_downloaders d ON d.library_id=g.library_id AND d.user_id=g.user_id
         WHERE i.item_id=ANY($2) AND NOT i.hidden AND ($3::uuid IS NULL OR i.library_id=$3)
         ORDER BY array_position($2,i.item_id)",
    )
    .bind(user)
    .bind(&ids)
    .bind(library)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if ids.is_empty() || ids.len() != books.len() {
        return Err(Problem::Missing);
    }
    if books.iter().any(|b| !b.1) {
        return Err(Problem::Forbidden);
    }
    let versions = books
        .into_iter()
        .map(|b| b.0.ok_or(NOT_READY))
        .collect::<Result<Vec<_>, _>>()?;
    let files: Vec<Entry> = sqlx::query_as(
        "SELECT t.version_id,t.track_id,t.source_key,t.size_bytes,t.sha256,t.snapshot_unavailable,
            f.container,t.ordinal,t.label,v.book FROM unnest($1::uuid[]) WITH ORDINALITY v(version_id,book)
         JOIN media_track_access t USING(version_id)
         LEFT JOIN media_formats f USING(sha256,size_bytes,stream_index)
         ORDER BY v.book,t.ordinal",
    )
    .bind(&versions)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    if files
        .iter()
        .map(|f| f.version_id)
        .collect::<BTreeSet<_>>()
        .len()
        != versions.len()
    {
        return Err(NOT_READY);
    }
    if files
        .iter()
        .any(|f| f.snapshot_unavailable || f.size_bytes <= 0)
    {
        return Err(Problem::Gone);
    }
    if !multiple && files.len() == 1 {
        let file = &files[0];
        let response = Delivery {
            api,
            headers,
            client: Channel::Audiobookshelf,
            principal,
            method,
            request_id,
        }
        .send(
            conn,
            file.version_id,
            file.track_id,
            Some(abs_format(file.container.as_deref()).0),
        )
        .await?;
        return named(response, &file.name(false));
    }
    drop(conn);
    let size = archive_size(&files, multiple)?;
    let tracks = files
        .iter()
        .filter(|f| f.source_key.is_none())
        .map(|f| (f.sha256.as_slice(), f.size_bytes));
    if objects::first_missing(&media_dir(), tracks)
        .await
        .map_err(|_| Problem::Unavailable("track_store"))?
        .is_some()
    {
        return Err(Problem::Gone);
    }
    let first = files[0].open(&api).await?;
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        admit(
            &api,
            &headers,
            &principal,
            Channel::Audiobookshelf,
            &versions,
            Some(size),
        )
        .await?;
        stream(api, files, multiple, first)
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"audiobooks.zip\"",
        )
        .header(header::CONTENT_LENGTH, size)
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::ACCEPT_RANGES, "none")
        .header("x-accel-buffering", "no")
        .header("x-content-type-options", "nosniff")
        .body(body)
        .map_err(|_| Problem::Unavailable("archive"))
}

// Stored entries have a fixed wire length even before the CRC is known.
// Nginx reports bytes sent; only an exact match releases the reservation.
const ZIP32: u64 = u32::MAX as u64;
fn archive_size(files: &[Entry], multiple: bool) -> Result<i64, Problem> {
    let mut offset = 0u64;
    let mut directory = 0u64;
    for file in files {
        let name = file.name(multiple).len() as u64;
        let size = file.size_bytes as u64;
        let large = size >= ZIP32;
        let extra = if large { 16 } else { 0 } + if offset >= ZIP32 { 8 } else { 0 };
        directory += 46 + name + if extra > 0 { 4 + extra } else { 0 };
        // Local header, optional 20-byte ZIP64 field, data, signed descriptor.
        offset = offset
            .checked_add(30 + name + size + if large { 20 + 24 } else { 16 })
            .ok_or(Problem::TooLarge)?;
    }
    let end = if files.len() > u16::MAX as usize || directory.max(offset) > ZIP32 {
        22 + 76
    } else {
        22
    };
    offset
        .checked_add(directory + end)
        .and_then(|n| i64::try_from(n).ok())
        .ok_or(Problem::TooLarge)
}

#[derive(Default)]
struct Buffer(Mutex<Vec<u8>>);
impl Write for &Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Buffer {
    async fn send(&self, tx: &mpsc::Sender<io::Result<Bytes>>) -> io::Result<()> {
        let bytes = std::mem::take(&mut *self.0.lock().unwrap());
        tx.send(Ok(bytes.into()))
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}
async fn write_zip(
    api: Api,
    files: Vec<Entry>,
    multiple: bool,
    first: Body,
    tx: &mpsc::Sender<io::Result<Bytes>>,
) -> io::Result<()> {
    let buf = Buffer::default();
    let mut zip = ZipWriter::new_stream(&buf);
    let mut first = Some(first);
    for file in files {
        let body = match first.take() {
            Some(body) => body,
            None => file
                .open(&api)
                .await
                .map_err(|_| io::ErrorKind::InvalidData)?,
        };
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(file.size_bytes as u64 >= ZIP32);
        zip.start_file(file.name(multiple), options)?;
        let mut chunks = body.into_data_stream();
        while let Some(bytes) = chunks.next().await {
            zip.write_all(&bytes.map_err(io::Error::other)?)?;
            buf.send(tx).await?;
        }
    }
    zip.finish()?;
    buf.send(tx).await
}
fn stream(api: Api, files: Vec<Entry>, multiple: bool, first: Body) -> Body {
    let (tx, rx) = mpsc::channel(2);
    tokio::spawn(async move {
        if let Err(e) = write_zip(api, files, multiple, first, &tx).await {
            let _ = tx.send(Err(e)).await;
        }
    });
    Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(size_bytes: i64, ordinal: i32) -> Entry {
        Entry {
            version_id: Uuid::nil(),
            track_id: Uuid::nil(),
            source_key: None,
            size_bytes,
            sha256: vec![],
            snapshot_unavailable: false,
            container: Some("mp4".into()),
            ordinal,
            label: Some("黑色卡片".into()),
            book: 1,
        }
    }

    #[derive(Default)]
    struct Counter(u64);
    impl Write for &mut Counter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn zip64_lengths_match_streamed_headers_and_trailers() {
        // Exercise large-file and large-offset descriptors without disk
        // writes or allocating the audiobook in memory.
        let entries = [entry(ZIP32 as i64 + 1, 1), entry(120, 2)];
        let mut count = Counter::default();
        let mut zip = ZipWriter::new_stream(&mut count);
        let block = vec![0u8; 1024 * 1024];
        for file in &entries {
            let opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(file.size_bytes as u64 >= ZIP32);
            zip.start_file(file.name(true), opts).unwrap();
            let mut remaining = file.size_bytes as usize;
            while remaining > 0 {
                let n = remaining.min(block.len());
                zip.write_all(&block[..n]).unwrap();
                remaining -= n;
            }
        }
        zip.finish().unwrap();
        assert_eq!(archive_size(&entries, true).unwrap(), count.0 as i64);
    }
}
