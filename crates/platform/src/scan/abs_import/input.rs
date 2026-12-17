use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::{self, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::pg::catalog::{Fields, MAX_SAFE};

// Hash the exact input bytes while decoding. No second full-size byte buffer
// and no fixed byte quota on a local operator-provided migration bundle.
struct HashReader<R> {
    source: R,
    digest: Sha256,
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self.source.read(bytes)?;
        self.digest.update(&bytes[..n]);
        Ok(n)
    }
}

pub(super) fn read<T: serde::de::DeserializeOwned>(path: &str) -> Result<(T, String)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .context("open import input")?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "import input must be a regular file");
    let before = crate::scan::files::Stamp::from(meta);
    let mut reader = HashReader {
        source: (&file).take(before.size()),
        digest: Sha256::new(),
    };
    let value = serde_json::from_reader(BufReader::new(&mut reader)).map_err(|error| {
        anyhow::anyhow!(
            "invalid import JSON at line {}, column {}",
            error.line(),
            error.column()
        )
    })?;
    ensure!(
        reader.source.limit() == 0 && before == crate::scan::files::Stamp::from(file.metadata()?),
        "import input changed during read"
    );
    Ok((value, hex(&reader.digest.finalize())))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    crate::scan::cover::path_hash(bytes)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Bundle {
    pub format: u8,
    pub server_version: String,
    pub source_instance: Uuid,
    pub libraries: Vec<Library>,
    pub items: Vec<Book>,
    pub users: Vec<User>,
}

impl Bundle {
    pub fn validate_and_index(&mut self, map: &Mapping) -> Result<()> {
        ensure!(
            self.format == 1 && self.server_version == "2.38.0",
            "unsupported ABS bundle format/version"
        );
        ensure!(
            !self.source_instance.is_nil() && self.source_instance == map.source_instance,
            "source instance mismatch"
        );
        ensure!(!self.libraries.is_empty(), "missing source libraries");
        let mut libraries = BTreeSet::new();
        let mut folders = BTreeMap::new();
        for library in &self.libraries {
            ensure!(
                library.media_type == "book" && libraries.insert(library.id),
                "library identity is duplicated or not an audiobook library"
            );
            ensure!(
                map.libraries.contains_key(&library.id),
                "missing explicit target library"
            );
            for folder in &library.folders {
                ensure!(
                    folder.library_id == library.id
                        && folders.insert(folder.id, library.id).is_none()
                        && map.roots.contains_key(&folder.id),
                    "folder identity mismatch or missing root mapping"
                );
            }
        }
        let mut ids = BTreeSet::new();
        let mut media = BTreeMap::new();
        for book in &self.items {
            ensure!(
                ids.insert(book.id)
                    && media.insert(book.media.id, book.id).is_none()
                    && folders.get(&book.folder_id) == Some(&book.library_id),
                "duplicate item/media ID or inconsistent item folder"
            );
        }
        let mut users = BTreeSet::new();
        for user in &self.users {
            ensure!(users.insert(user.id), "duplicate source user");
        }
        ensure!(
            map.users.keys().all(|id| users.contains(id)),
            "mapping contains an unknown source user"
        );
        ensure!(
            map.users.values().collect::<BTreeSet<_>>().len() == map.users.len(),
            "target account mapped to multiple source users"
        );
        for user in &mut self.users {
            // Only absent item IDs can fall back to media IDs. Keep explicit
            // mismatches for the per-book identity check and preserve row order.
            for row in &mut user.media_progress {
                if row.library_item_id.is_none() {
                    row.library_item_id = media.get(&row.media_item_id).copied();
                }
            }
            user.media_progress.sort_by_key(|row| row.library_item_id);
            user.bookmarks.sort_by_key(|row| row.library_item_id);
            user.listening_sessions
                .sort_by_key(|row| row.library_item_id);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Mapping {
    pub source_instance: Uuid,
    pub libraries: BTreeMap<Uuid, Uuid>,
    pub roots: BTreeMap<Uuid, PathBuf>,
    pub users: BTreeMap<Uuid, Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Library {
    pub id: Uuid,
    pub media_type: String,
    pub last_scan: Option<i64>,
    pub folders: Vec<Folder>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Folder {
    pub id: Uuid,
    pub library_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Book {
    pub id: Uuid,
    pub library_id: Uuid,
    pub folder_id: Uuid,
    pub rel_path: String,
    pub is_file: bool,
    pub is_missing: bool,
    pub is_invalid: bool,
    pub media: Media,
}

impl Book {
    pub fn track_path(&self, track: &SourceTrack) -> Option<PathBuf> {
        let base = relative(&self.rel_path)?;
        let path = relative(&track.metadata.rel_path)?;
        if self.is_file {
            return (base.file_name() == path.file_name() && path.components().count() == 1)
                .then(|| base.to_owned());
        }
        Some(base.join(path))
    }
}

fn relative(value: &str) -> Option<&Path> {
    let path = Path::new(value);
    (!value.is_empty()
        && value.len() <= 4096
        && value
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
        && !value.contains('\0')
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_))))
    .then_some(path)
}

#[derive(Deserialize)]
pub(super) struct Media {
    pub id: Uuid,
    pub duration: Seconds,
    pub metadata: BookMetadata,
    pub tags: Vec<String>,
    pub tracks: Vec<SourceTrack>,
    pub chapters: Vec<SourceChapter>,
}

#[derive(Deserialize)]
pub(super) struct BookMetadata {
    pub title: String,
    pub description: Option<String>,
    pub authors: Vec<Name>,
    pub narrators: Vec<String>,
    pub series: Vec<Name>,
}

impl BookMetadata {
    pub fn fields(&self, tags: &[String]) -> Fields {
        Fields {
            title: Some(self.title.clone()),
            description: Some(self.description.clone()),
            authors: Some(self.authors.iter().map(|name| name.name.clone()).collect()),
            narrators: Some(self.narrators.clone()),
            series: Some(self.series.iter().map(|name| name.name.clone()).collect()),
            tags: Some(tags.to_vec()),
            ..Fields::default()
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SourceTrack {
    pub index: usize,
    pub start_offset: Seconds,
    pub duration: Seconds,
    pub metadata: TrackFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackFile {
    pub rel_path: String,
    pub size: i64,
}

#[derive(Deserialize)]
pub(super) struct SourceChapter {
    pub start: Seconds,
    pub end: Seconds,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct User {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub kind: String,
    pub is_active: bool,
    media_progress: Vec<Progress>,
    bookmarks: Vec<Bookmark>,
    #[serde(default)]
    listening_sessions: Vec<Session>,
}

pub(super) struct Records<'a> {
    pub progress: &'a [Progress],
    pub bookmarks: &'a [Bookmark],
    pub history: &'a [Session],
}

impl Records<'_> {
    pub fn len(&self) -> usize {
        self.progress.len() + self.bookmarks.len() + self.history.len()
    }
}

impl User {
    pub fn for_item(&self, item: Uuid) -> Records<'_> {
        fn group<T, K: Ord>(rows: &[T], id: K, key: impl Fn(&T) -> K) -> &[T] {
            let start = rows.partition_point(|row| key(row) < id);
            let rest = &rows[start..];
            &rest[..rest.partition_point(|row| key(row) == id)]
        }
        Records {
            progress: group(&self.media_progress, Some(item), |row| row.library_item_id),
            bookmarks: group(&self.bookmarks, item, |row| row.library_item_id),
            history: group(&self.listening_sessions, item, |row| row.library_item_id),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Progress {
    pub id: Option<Uuid>,
    pub user_id: Uuid,
    pub library_item_id: Option<Uuid>,
    pub media_item_id: Uuid,
    pub media_item_type: String,
    pub episode_id: Option<Uuid>,
    pub duration: Seconds,
    pub current_time: Seconds,
    pub is_finished: bool,
    pub last_update: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Bookmark {
    pub library_item_id: Uuid,
    pub time: Seconds,
    pub title: String,
    pub created_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Session {
    pub id: Uuid,
    pub user_id: Uuid,
    pub library_item_id: Uuid,
    pub book_id: Option<Uuid>,
    pub library_id: Uuid,
    pub media_type: String,
    pub time_listening: Option<Seconds>,
    pub updated_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(transparent)]
pub(in crate::scan) struct Seconds(Box<RawValue>);

impl Seconds {
    pub fn millis(&self) -> Option<i64> {
        let (whole, fraction) = self.decimal_parts()?;
        let whole = whole.parse::<i64>().ok()?.checked_mul(1000)?;
        let mut digits = fraction.bytes().chain(std::iter::repeat(b'0'));
        let truncated = (0..3).fold(0_i64, |ms, _| {
            ms * 10 + i64::from(digits.next().expect("padded digits") - b'0')
        });
        whole
            .checked_add(truncated + i64::from(digits.next().expect("rounding digit") >= b'5'))
            .filter(|ms| *ms <= MAX_SAFE)
    }

    pub fn bookmark_key(&self) -> Option<String> {
        let (whole, fraction) = self.decimal_parts()?;
        Some(if fraction.is_empty() {
            whole
        } else {
            format!("{whole}.{fraction}")
        })
    }

    // ABS geometry and v28 fingerprints use the decoded floating-point
    // values. New positions use the exact decimal values above.
    pub fn legacy_float(&self) -> Option<f64> {
        serde_json::from_str::<f64>(self.0.get()).ok()
    }

    pub fn legacy_millis(&self) -> Option<i64> {
        let seconds = self.legacy_float()?;
        let value = (seconds * 1000.0).round();
        (seconds >= 0.0 && value <= MAX_SAFE as f64).then_some(value as i64)
    }

    fn decimal_parts(&self) -> Option<(String, String)> {
        let raw = self.0.get();
        // These limits encompass finite JSON numbers emitted by ABS and
        // bound the zero padding needed for exponential notation.
        if raw.len() > 128 {
            return None;
        }
        let negative = raw.starts_with('-');
        let raw = raw.strip_prefix('-').unwrap_or(raw);
        let (mantissa, exponent) = match raw.split_once(['e', 'E']) {
            Some((mantissa, power)) => (mantissa, power.parse::<i32>().ok()?),
            None => (raw, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if whole.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            || !(-324..=324).contains(&exponent)
        {
            return None;
        }
        let digits = format!("{whole}{fraction}");
        if digits.bytes().all(|digit| digit == b'0') {
            return Some(("0".into(), String::new()));
        }
        if negative {
            return None;
        }
        let boundary = whole.len() as i32 + exponent;
        let (whole, fraction) = if boundary <= 0 {
            (
                "0".into(),
                format!("{}{digits}", "0".repeat((-boundary) as usize)),
            )
        } else {
            let boundary = boundary as usize;
            if boundary >= digits.len() {
                (
                    format!("{digits}{}", "0".repeat(boundary - digits.len())),
                    String::new(),
                )
            } else {
                (digits[..boundary].to_owned(), digits[boundary..].to_owned())
            }
        };
        let whole = whole.trim_start_matches('0');
        Some((
            if whole.is_empty() {
                "0".into()
            } else {
                whole.into()
            },
            fraction.trim_end_matches('0').into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Seconds;

    #[test]
    fn decimal_seconds_round_half_up_and_keep_exact_bookmark_identity() {
        for (raw, expected, key) in [
            ("0.5004", 500, "0.5004"),
            ("0.5005", 501, "0.5005"),
            ("0.50049999999999999", 500, "0.50049999999999999"),
            ("5.0050e-1", 501, "0.5005"),
            ("0.5006", 501, "0.5006"),
            ("15.0005", 15001, "15.0005"),
            ("-0e+15", 0, "0"),
            ("5e-324", 0, ""),
            (
                "9007199254740.991",
                9_007_199_254_740_991,
                "9007199254740.991",
            ),
        ] {
            let time: Seconds = serde_json::from_str(raw).unwrap();
            assert_eq!(time.millis(), Some(expected), "{raw}");
            if !key.is_empty() {
                assert_eq!(time.bookmark_key().as_deref(), Some(key), "{raw}");
            }
        }
        for raw in ["-0.1", "9007199254740.9915", "1e324", "null", "\"0.5005\""] {
            let time: Seconds = serde_json::from_str(raw).unwrap();
            assert_eq!(time.millis(), None, "{raw}");
        }
    }
}
