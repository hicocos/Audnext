//! Read local companion files, in increasing default precedence. All file
//! opens use the pinned root; saved stamps are rechecked before publication.
mod abs_json;
mod opf;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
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
        let max_bytes = match source {
            "abs_metadata" => 4 * 1024 * 1024,
            "opf" => 1024 * 1024,
            _ => 65_536,
        };
        let file = files::read_small(root, path, max_bytes)?;
        self.stamps
            .push((path.to_owned(), file.as_ref().map(|f| f.stamp.clone())));
        let Some(file) = file else { return Ok(()) };
        let parsed = std::str::from_utf8(&file.bytes)
            .ok()
            .map(|s| s.trim_start_matches('\u{feff}'))
            .and_then(|s| parse(source, s, limit));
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
        let (tags, duration) = super::audio::timeline(prior_title, known, prepared, limit)?;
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

fn parse(source: &str, value: &str, limit: usize) -> Option<Source> {
    let mut layer = Source::default();
    match source {
        "sidecar" => {
            let native: Native = serde_json::from_str(value).ok()?;
            layer.data.fields = native.metadata;
            layer.chapters = native.chapters;
        }
        "abs_metadata" => return abs_json::parse(value, limit),
        "desc_txt" => layer.data.fields.description = text(value, 8192).map(Some),
        "reader_txt" => layer.data.fields.narrators = value.lines().next().and_then(names),
        "nfo" => layer.data = nfo(value),
        "opf" => layer.data = opf::parse(value)?,
        _ => return None,
    }
    Some(layer)
}

fn nfo(value: &str) -> Metadata {
    let mut data = Metadata::default();
    let mut lines = value.lines();
    let mut collection = None;
    let mut number = None;
    let mut tags = None;
    while let Some(line) = lines.next() {
        if line.trim().eq_ignore_ascii_case("book description") {
            let description = lines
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
            "series name" => collection = Some(value),
            "position in series" => number = Some(value),
            "genre" => genres(&mut data, list(value.split(','), 128)),
            "tags" => tags = nonempty(list(value.split(','), 128)),
            "publisher" => data.bibliography.publisher = text(value, 256),
            "isbn" | "isbn-10" | "isbn-13" => data.bibliography.isbn = text(value, 64),
            "asin" => data.bibliography.asin = text(value, 64),
            "language" | "lang" => data.bibliography.language = text(value, 64),
            "unabridged" => data.bibliography.abridged = Some(!value.eq_ignore_ascii_case("yes")),
            "abridged" => data.bibliography.abridged = Some(!value.eq_ignore_ascii_case("no")),
            "copyright"
            | "audible.com release"
            | "audiobook copyright"
            | "recording copyright"
            | "book copyright"
            | "release date"
            | "date" => {
                data.bibliography.published_year = value
                    .split(|c: char| !c.is_ascii_digit())
                    .rfind(|s| s.len() == 4)
                    .map(str::to_owned)
            }
            _ => {}
        }
    }
    if let Some(name) = collection {
        series(&mut data, name, number);
    }
    if tags.is_some() {
        data.fields.tags = tags;
    }
    data
}
