//! Read local companion files, in increasing default precedence. All file
//! opens use the pinned root; saved stamps are rechecked before publication.
mod abs_json;
mod opf;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde::Deserialize;
use tokio::sync::watch;

use super::{Metadata, genres, list, names, nonempty, series, text};
use crate::{
    pg::catalog::{self, Fields},
    scan::{
        Settings, Verified,
        files::{self, Inventory, Stamp},
        media::Chapter,
        store::Prepared,
    },
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Native {
    #[serde(default)]
    metadata: Fields,
    chapters: Option<Vec<Chapter>>,
}

#[derive(Default)]
struct Source {
    data: Metadata,
    chapters: Option<Vec<Chapter>>,
    invalid_chapters: bool,
}

// The directory credits are explicit roles. Artist / AlbumArtist and
// Composer are only fallbacks, even when the album title comes from tags.
// Resolve them after reading the probe cache so a rescan or move suffices.
fn resolve_audio_credits(tags: &mut Fields, folder: &Fields, layers: &[(&str, Source)]) {
    if folder.narrators.is_some() {
        tags.narrators = None;
    }
    if folder.authors.is_some() {
        tags.authors = None;
        return;
    }

    // Without an author directory, exclude known cast members from a mixed
    // Artist list. Keep explicit double credits and uncorroborated tags intact.
    let Some(artists) = &mut tags.authors else {
        return;
    };
    let cast: BTreeSet<_> = layers
        .iter()
        .flat_map(|(_, s)| s.data.fields.narrators.iter().flatten())
        .map(|name| catalog::normalized(name))
        .collect();
    if cast.is_empty() {
        return;
    }
    artists.retain(|name| {
        let key = catalog::normalized(name);
        // Compare whole names, including the last name in "甲、乙等".
        !cast.contains(&key)
            && !key
                .strip_suffix("等人")
                .or_else(|| key.strip_suffix('等'))
                .is_some_and(|base| cast.contains(base.trim_end()))
    });
    if artists.is_empty() {
        tags.authors = None;
    }
}

#[derive(Default)]
pub(in crate::scan) struct Sidecars {
    stamps: Vec<(PathBuf, Option<Stamp>)>,
    layers: Vec<(&'static str, Source)>,
    covers: Vec<PathBuf>,
    invalid: bool,
}

impl Sidecars {
    pub async fn read(
        root: &File,
        book: &Inventory,
        settings: &Settings,
        stop: &watch::Receiver<bool>,
    ) -> Result<Self> {
        let root = root.try_clone()?;
        let single = book.single();
        let group = PathBuf::from(&book.group);
        let directories: Vec<PathBuf> = book.directories.iter().map(|(d, _)| d.into()).collect();
        let mut budget = settings.scan_entries;
        let stop = stop.clone();
        let limit = settings.max_chapters;
        tokio::task::spawn_blocking(move || {
            let mut side = Self::default();
            if single {
                // A library-level file cannot supply metadata to all root books.
                for suffix in ["jpg", "jpeg", "png", "webp"] {
                    side.covers.push(group.with_extension(suffix));
                }
                side.load(&root, &group.with_extension("book.json"), "sidecar", limit)?;
                return Ok(side);
            }
            let mut possible = BTreeMap::new();
            // Keep the best candidates bounded even with large artwork folders.
            let mut covers = BTreeSet::new();
            for dir in directories {
                let handle = files::relative(&root, &dir, true)?;
                if files::ignored(&handle)? {
                    continue;
                }
                for entry in fs::read_dir(format!("/proc/self/fd/{}", handle.as_raw_fd()))? {
                    ensure!(!*stop.borrow(), "cancelled discovery");
                    budget = budget
                        .checked_sub(1)
                        .ok_or_else(|| anyhow::anyhow!("changed inventory"))?;
                    let entry = entry?;
                    if !entry.file_type()?.is_file() {
                        continue;
                    }
                    let filename = entry.file_name();
                    if files::hidden(&filename) {
                        continue;
                    }
                    let lower = filename.to_string_lossy().to_ascii_lowercase();
                    let path = dir.join(&filename);
                    let depth = path.components().count();
                    let source = match lower.as_str() {
                        "desc.txt" => "desc_txt",
                        "reader.txt" => "reader_txt",
                        "metadata.json" => "abs_metadata",
                        _ if lower.ends_with(".opf") => "opf",
                        _ if lower.ends_with(".nfo") => "nfo",
                        _ => {
                            if let Some((base, ext)) = lower.rsplit_once('.') {
                                let rank = match ext {
                                    "jpg" => 0,
                                    "jpeg" => 1,
                                    "png" => 2,
                                    "webp" => 3,
                                    _ => continue,
                                };
                                covers.insert((base != "cover", depth, rank, path));
                                if covers.len() > 8 {
                                    covers.pop_last();
                                }
                            }
                            continue;
                        }
                    };
                    let key = (depth, path);
                    let slot = possible.entry(source).or_insert_with(|| key.clone());
                    if key < *slot {
                        *slot = key;
                    }
                }
            }
            side.covers = covers.into_iter().map(|(_, _, _, p)| p).collect();
            for source in ["nfo", "desc_txt", "reader_txt", "opf", "abs_metadata"] {
                if let Some((_, path)) = possible.get(source) {
                    side.load(&root, path, source, limit)?;
                }
            }
            side.load(&root, &group.join("book.json"), "sidecar", limit)?;
            Ok(side)
        })
        .await?
    }

    fn load(&mut self, root: &File, path: &Path, source: &'static str, limit: usize) -> Result<()> {
        let file = match files::relative(root, path, false) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.stamps.push((path.to_owned(), None));
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        // A chapter file scales with book length. Decode directly from the
        // pinned file, never from a second copy of the whole JSON document.
        let stamp = Stamp::from(file.metadata()?);
        let mut reader = BufReader::new((&file).take(stamp.size()));
        if reader.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
            reader.consume(3);
        }
        let parsed = parse(source, reader, limit)?;
        ensure!(
            stamp == Stamp::from(file.metadata()?),
            "sidecar changed while reading"
        );
        self.stamps.push((path.to_owned(), Some(stamp)));
        if let Some(layer) = parsed.filter(|l| l.data.fields.valid()) {
            self.layers.push((source, layer));
        } else {
            self.invalid = true;
        }
        Ok(())
    }

    pub fn apply(
        mut self,
        prepared: &mut Prepared,
        known: &[(&String, Verified)],
        diagnostic: &mut Option<&'static str>,
        limit: usize,
        order: &[String],
    ) -> Result<(Metadata, i64, Vec<PathBuf>), &'static str> {
        prepared.sidecars = self.stamps;
        if self.invalid {
            diagnostic.get_or_insert("INVALID_SIDECAR");
        }
        self.layers.push((
            "directory",
            Source {
                data: prepared.metadata.clone(),
                ..Default::default()
            },
        ));
        let priority = |name: &str| {
            let handler = match name {
                "directory" => "folderStructure",
                "audio_tag" => "audioMetatags",
                "nfo" => "nfoFile",
                "desc_txt" | "reader_txt" => "txtFiles",
                "opf" => "opfFile",
                "abs_metadata" => "absMetadata",
                _ => return order.len(), // Audnext's own book.json always wins.
            };
            order.iter().position(|v| v == handler).unwrap_or_default()
        };
        self.layers.sort_by_key(|(name, _)| priority(name));

        // ABS passes the current book title to the audio scanner before
        // applying Album/Title. A lower-priority OPF or NFO may already
        // have supplied it. A later source must not rename chapter labels.
        let audio_priority = priority("audio_tag");
        let at = self
            .layers
            .partition_point(|(name, _)| priority(name) < audio_priority);
        let prior_title = self.layers[..at]
            .iter()
            .rev()
            .find_map(|(_, layer)| layer.data.fields.title.as_deref());
        let (mut tags, duration) = super::audio::timeline(prior_title, known, prepared, limit)?;
        resolve_audio_credits(&mut tags.fields, &prepared.metadata.fields, &self.layers);
        self.layers.insert(
            at,
            (
                "audio_tag",
                Source {
                    data: tags,
                    chapters: nonempty(std::mem::take(&mut prepared.chapters)),
                    invalid_chapters: false,
                },
            ),
        );
        let mut metadata = Metadata::default();
        for (source, layer) in self.layers {
            metadata.overlay_scan(layer.data, source);
            if layer.invalid_chapters {
                diagnostic.get_or_insert("INVALID_SIDECAR_CHAPTERS");
            }
            if let Some(chapters) = layer.chapters {
                if source == "audio_tag"
                    || chapters.len() <= limit
                        && chapters.iter().all(|chapter| {
                            catalog::valid_text(&chapter.title, 256)
                                && chapter.start_ms >= 0
                                && chapter.start_ms < chapter.end_ms
                                && chapter.end_ms <= duration
                        })
                {
                    prepared.chapters = chapters;
                } else {
                    diagnostic.get_or_insert("INVALID_SIDECAR_CHAPTERS");
                }
            }
        }
        // ABS treats tags and genres as independent fields. Preserve our
        // native tag-based filtering only when no source supplied tags.
        if metadata.fields.tags.is_none()
            && let Some(source) = metadata.sources.get("genres").cloned()
        {
            metadata.fields.tags = Some(metadata.bibliography.genres.clone());
            metadata.sources.insert("tags".into(), source);
        }
        Ok((metadata, duration, self.covers))
    }
}

fn parse(source: &str, mut reader: impl BufRead, limit: usize) -> Result<Option<Source>> {
    let mut layer = Source::default();
    if matches!(source, "sidecar" | "abs_metadata") {
        let decoded = if source == "sidecar" {
            serde_json::from_reader::<_, Native>(reader).map(|native| {
                layer.data.fields = native.metadata;
                layer.chapters = native.chapters;
                layer
            })
        } else {
            abs_json::read(reader, limit)
        };
        return match decoded {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.is_io() => Err(error.into()),
            Err(_) => Ok(None),
        };
    }
    match source {
        "desc_txt" | "reader_txt" => {
            let Some(value) = text_prefix(&mut reader, source == "reader_txt")? else {
                return Ok(None);
            };
            if source == "desc_txt" {
                layer.data.fields.description = text(&value, 8192).map(Some);
            } else {
                layer.data.fields.narrators = names(&value);
            }
        }
        "nfo" => {
            let Some(data) = nfo(reader)? else {
                return Ok(None);
            };
            layer.data = data;
        }
        "opf" => {
            let Some(opf) = opf::read(reader)? else {
                return Ok(None);
            };
            layer.data = opf;
        }
        _ => return Ok(None),
    }
    Ok(Some(layer))
}

// Only a field prefix can reach the catalog (8192 characters for descriptions).
// Skip the tail of an unusually long NFO line before reading the next field.
fn text_prefix(reader: &mut impl BufRead, line: bool) -> io::Result<Option<String>> {
    const PREFIX: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    let mut bounded = reader.take(PREFIX);
    if line {
        bounded.read_until(b'\n', &mut bytes)?;
    } else {
        bounded.read_to_end(&mut bytes)?;
    }
    let clipped = bounded.limit() == 0 && !reader.fill_buf()?.is_empty();
    if clipped && line && !bytes.ends_with(b"\n") {
        reader.skip_until(b'\n')?;
    }
    if let Err(error) = std::str::from_utf8(&bytes) {
        if !clipped || error.error_len().is_some() {
            return Ok(None);
        }
        bytes.truncate(error.valid_up_to());
    }
    Ok(String::from_utf8(bytes).ok())
}

fn nfo(mut reader: impl BufRead) -> Result<Option<Metadata>> {
    let mut data = Metadata::default();
    let mut collection = None;
    let mut number = None;
    let mut tags = None;
    while !reader.fill_buf()?.is_empty() {
        let Some(line) = text_prefix(&mut reader, true)? else {
            return Ok(None);
        };
        if line.trim().eq_ignore_ascii_case("book description") {
            let Some(raw) = text_prefix(&mut reader, false)? else {
                return Ok(None);
            };
            let description = raw
                .lines()
                .filter(|line| !line.trim().chars().all(|c| c == '=') || line.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            data.fields.description = text(&description, 8192).map(Some);
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "title" => {
                let (title, subtitle) = value.split_once(": ").unwrap_or((value, ""));
                data.fields.title = text(title, 512);
                data.bibliography.subtitle = text(subtitle, 512);
            }
            "author" => data.fields.authors = nonempty(list(value.split(','), 256)),
            "narrator" | "read by" => data.fields.narrators = nonempty(list(value.split(','), 256)),
            "series name" => collection = Some(value.to_owned()),
            "position in series" => number = Some(value.to_owned()),
            "genre" => genres(&mut data, list(value.split(','), 128)),
            "tags" => tags = nonempty(list(value.split(','), 128)),
            _ => {}
        }
    }
    if let Some(name) = collection {
        series(&mut data, &name, number.as_deref());
    }
    if tags.is_some() {
        data.fields.tags = tags;
    }
    Ok(Some(data))
}
