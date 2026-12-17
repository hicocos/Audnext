use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::LazyLock,
};

use regex::Regex;

use super::{Metadata, disc_folder, genres, list, names, naming::stem, series, text};
use crate::{
    pg::catalog::MAX_SAFE,
    scan::{
        Verified,
        media::{Audio, Chapter, Probe},
        store::{Prepared, Track},
    },
};

static DISC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)\b(?:disc|disk|cd)[ \t]*([0-9]{1,3})\b").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());

fn index(value: Option<&str>) -> Option<u32> {
    let n: f64 = value?.split('/').next()?.trim().parse().ok()?;
    (0.0..=u32::MAX as f64).contains(&n).then_some(n as u32)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::scan) struct Numbers {
    pub track: Option<u32>,
    pub disc: Option<u32>,
}

/// Keep tag aliases in ABS order. Preserve the track title separately
/// from the album for the chapter selection pass.
pub(in crate::scan) fn audio_tags(
    tags: &BTreeMap<String, String>,
) -> (Metadata, Option<String>, Numbers) {
    let tag = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| tags.get(*k).map(|v| v.trim()).filter(|v| !v.is_empty()))
    };
    let mut data = Metadata::default();
    let label = tag(&["title", "tit2", "tt2"]).and_then(|v| text(v, 256));
    data.fields.title = tag(&["album", "talb", "tal"]).and_then(|v| text(v, 512));
    data.fields.authors = tag(&[
        "artist",
        "tpe1",
        "tp1",
        "albumartist",
        "album_artist",
        "album-artist",
        "album artist",
        "tpe2",
    ])
    .and_then(names);
    data.fields.narrators = tag(&["composer", "tcom", "tcm", "narrator"]).and_then(names);
    data.fields.description = tag(&["description", "desc", "comment", "comm", "com"])
        .and_then(|v| text(v, 8192))
        .map(Some);
    data.bibliography.subtitle = tag(&["subtitle", "tit3", "tt3"]).and_then(|v| text(v, 512));
    if let Some(value) = tag(&["genre", "tcon", "tco"]) {
        genres(&mut data, list(value.split(['/', ';', '；']), 128));
    }
    if let Some(value) = tag(&["series", "show", "mvnm", "movementname"]) {
        let numbers = tag(&["series-part", "episode_id", "mvin", "part", "movement"]);
        if let Some(numbers) = numbers
            && value.contains(';')
            && value.split(';').count() == numbers.split(';').count()
        {
            for (name, number) in value.split(';').zip(numbers.split(';')) {
                series(&mut data, name, Some(number));
            }
        } else {
            series(&mut data, value, numbers);
        }
    } else if let Some(grouping) = tag(&["grouping", "grp1"]) {
        for name in grouping.split(';') {
            series(&mut data, name, None);
        }
    }
    (
        data,
        label,
        Numbers {
            track: index(tag(&["track", "trck", "trk", "tracknumber"])),
            disc: index(tag(&["discnumber", "disc", "disk", "tpos", "tpa"])),
        },
    )
}

fn folder_prefix<'a>(group: &'a str, book: &Metadata) -> Option<&'a str> {
    let title = book.fields.title.as_deref()?;
    let (prefix, _) = group.rsplit('/').next()?.split_once(title)?;
    let token = prefix
        .strip_suffix(" - ")?
        .rsplit(" - ")
        .next()?
        .trim_matches(['(', ')']);
    // One- to three-digit prefixes are series volumes and can also be track numbers.
    (token.len() == 4).then_some(token)
}

fn path_numbers(path: &str, data: &Metadata, prefix: Option<&str>) -> Numbers {
    let dir_disc = Path::new(path)
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .and_then(disc_folder);
    let name = stem(path);
    let mut rest = name.to_owned();
    for token in data
        .fields
        .title
        .iter()
        .chain(data.fields.authors.iter().flatten())
        .chain(data.fields.series.iter().flatten())
    {
        // A book called "1" or "1984" can still have a track called "1".
        if rest.len() > token.len()
            && let Some(at) = rest.find(token)
        {
            rest.replace_range(at..at + token.len(), "");
        }
    }
    let mut disc = dir_disc;
    if let Some(m) = DISC.captures(&rest) {
        disc = disc.or_else(|| m[1].parse().ok());
        rest.replace_range(m.get(0).unwrap().range(), "");
    }
    // A numeric directory prefix is sometimes repeated before the actual
    // track number. Only skip an exact match when another number follows.
    let mut numbers = NUMBER.find_iter(&rest);
    let track = numbers.next().and_then(|first| {
        if prefix == Some(first.as_str())
            && let Some(next) = numbers.next()
        {
            return next.as_str().parse().ok();
        }
        first.as_str().parse().ok()
    });
    Numbers { track, disc }
}

#[derive(Default)]
struct Evidence {
    discs: BTreeSet<u32>,
    tracks: BTreeSet<u32>,
    missing_disc: bool,
}

impl Evidence {
    fn add(&mut self, n: Numbers) {
        self.missing_disc |= n.disc.is_none();
        self.discs.extend(n.disc);
        self.tracks.extend(n.track);
    }

    fn sequential(&self) -> bool {
        !self.missing_disc
            && self
                .discs
                .first()
                .zip(self.discs.last())
                .is_some_and(|(first, last)| (last - first) as usize == self.discs.len() - 1)
    }
}

/// Sort the file together with its snapshot and probe. A stable sort retains
/// the inventory's natural path order when neither source can break a tie.
pub(in crate::scan) fn order_tracks(
    book: &Metadata,
    group: &str,
    tracks: &mut [(&String, Verified)],
) {
    if tracks.len() < 2 {
        return;
    }
    let prefix = folder_prefix(group, book);
    let mut paths = Evidence::default();
    let mut tags = Evidence::default();
    let mut keys = BTreeMap::new();
    for (path, file) in tracks.iter() {
        let from_path = path_numbers(path, book, prefix);
        let from_tags = match &file.probe {
            Probe::Valid(audio) => Numbers {
                track: audio.track_number,
                disc: audio.disc_number,
            },
            _ => Numbers::default(),
        };
        paths.add(from_path);
        tags.add(from_tags);
        keys.insert(path.as_str(), (from_path, from_tags));
    }
    let tag_discs = tags.sequential();
    let path_discs = paths.sequential();
    let tag_tracks = tags.tracks.len() >= paths.tracks.len();
    tracks.sort_by_cached_key(|(path, _)| {
        let (p, t) = keys[path.as_str()];
        let disc = if tag_discs {
            t.disc
        } else if path_discs {
            p.disc
        } else {
            None
        };
        let track = if tag_tracks { t.track } else { p.track };
        (disc.unwrap_or_default(), track.unwrap_or_default())
    });
}

fn unique_labels(files: &[(&str, &Audio)], title: Option<&str>) -> bool {
    let mut seen = BTreeSet::new();
    files.iter().all(|(_, a)| {
        a.label
            .as_deref()
            .is_some_and(|s| Some(s) != title && seen.insert(s))
    })
}

fn label(path: &str) -> String {
    text(stem(path), 256).unwrap_or_else(|| "未命名音轨".into())
}

pub(super) fn timeline(
    prior_title: Option<&str>,
    known: &[(&String, Verified)],
    prepared: &mut Prepared,
    limit: usize,
) -> Result<(Metadata, i64), &'static str> {
    let files: Vec<_> = known
        .iter()
        .filter_map(|(path, file)| match &file.probe {
            Probe::Valid(a) => Some((path.as_str(), a.as_ref())),
            _ => None,
        })
        .collect();
    let Some((_, first)) = files.first().copied() else {
        return Ok((Metadata::default(), 0));
    };
    // ABS checks the book title as it stands before applying audio tags.
    // Repeated or incomplete titles fall back to the full file stem, with
    // the number intact, for every track in the book.
    let book_title = prior_title.or(prepared.metadata.fields.title.as_deref());
    let use_titles = unique_labels(&files, book_title);
    let mut tags = first.tags.clone();
    if tags.fields.title.is_none() {
        tags.fields.title.clone_from(&first.label);
    }

    let markers = super::overdrive::chapters(files.iter().map(|(_, a)| *a));
    let repeated = !first.chapters.is_empty()
        && files.len() > 1
        && files.iter().skip(1).all(|(_, a)| {
            a.chapters.len() == first.chapters.len()
                && a.chapters
                    .iter()
                    .zip(first.chapters.iter())
                    .all(|(a, b)| a.title == b.title && a.start_ms == b.start_ms)
        });
    let mut duration = 0i64;
    for (path, file) in known {
        let Probe::Valid(audio) = &file.probe else {
            continue;
        };
        let next = duration
            .checked_add(audio.duration_ms)
            .filter(|ms| *ms <= MAX_SAFE)
            .ok_or("DURATION_LIMIT")?;
        let title = if use_titles || files.len() == 1 {
            audio.label.clone().unwrap_or_else(|| label(path))
        } else {
            label(path)
        };
        if !repeated || duration == 0 {
            let before = prepared.chapters.len();
            for c in audio.chapters.iter() {
                if prepared.chapters.len() > limit {
                    break;
                }
                if c.end_ms > audio.duration_ms
                    || (!repeated && files.len() > 1 && c.end_ms - c.start_ms < 100)
                {
                    continue;
                }
                prepared.chapters.push(Chapter {
                    title: c.title.clone(),
                    start_ms: duration + c.start_ms,
                    end_ms: duration + c.end_ms,
                });
            }
            // Files in a series may have been tagged by different tools.
            // A track without usable chapter markers still needs an entry,
            // irrespective of whether the first track supplied markers.
            if files.len() > 1 && before <= limit && prepared.chapters.len() == before {
                prepared.chapters.push(Chapter {
                    title: title.clone(),
                    start_ms: duration,
                    end_ms: next,
                });
            }
        }
        prepared.tracks.push(Track {
            sha: file.hash.clone(),
            size: file.size,
            snapshot: file.snapshot.clone(),
            stream: audio.stream,
            offset_ms: duration,
            duration_ms: audio.duration_ms,
            label: Some(title),
        });
        duration = next;
    }
    if let Some(markers) = markers {
        prepared.chapters = markers;
    }
    Ok((tags, duration))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abs_tag_aliases_prefer_artist_and_composer() {
        let map = [
            ("tt2", "开篇"),
            ("talb", "书名"),
            ("tpe1", "作者甲,作者乙"),
            ("album_artist", "不应使用"),
            ("tcom", "播者 & 播者乙"),
            ("narrator", "次选"),
            ("description", "说明"),
            ("comment", "备注"),
            ("genre", "悬疑//推理;悬疑"),
            ("mvnm", "故事;长篇"),
            ("mvin", "1a;2"),
            ("trck", " 12/24"),
            ("tpos", "02/04"),
            ("audible_asin", "ABCDEFGHIJ"),
            ("lang", "zh"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
        let (book, label, numbers) = audio_tags(&map);
        assert!(book.fields.valid());
        assert_eq!(book.fields.title.unwrap(), "书名");
        assert_eq!(book.fields.authors.unwrap(), ["作者甲", "作者乙"]);
        assert_eq!(book.fields.narrators.unwrap(), ["播者", "播者乙"]);
        assert_eq!(book.fields.description.unwrap().unwrap(), "说明");
        assert_eq!(book.bibliography.genres, ["悬疑", "推理"]);
        assert_eq!(book.sequences["故事"], "1a");
        assert_eq!(book.sequences["长篇"], "2");
        assert_eq!(label.as_deref(), Some("开篇"));
        assert_eq!(
            numbers,
            Numbers {
                track: Some(12),
                disc: Some(2)
            }
        );
        assert_eq!(
            serde_json::to_value(&book.bibliography).unwrap(),
            serde_json::json!({"genres": ["悬疑", "推理"]})
        );
    }

    #[test]
    fn disc_numbers_are_independent_from_track_numbers() {
        let volume = "作者/合集/1 - 北方";
        let first = super::super::book_metadata(volume, false, false);
        assert_eq!(folder_prefix(volume, &first), None);
        let group = "作者/合集/2020 - 1984";
        let book = super::super::book_metadata(group, false, false);
        for (path, track, disc) in [
            ("1984 Disc 2 - 0010.mp3", 10, Some(2)),
            ("作者 1984 2020 CD12 0003.m4b", 3, Some(12)),
            ("合集/1984/Disk 003/CD2 03.mp3", 3, Some(3)),
            ("刘慈欣/三体{张三}/0001 科学边界.mp3", 1, None),
            ("刘慈欣/三体{张三}/0010 第5天.mp3", 10, None),
            ("书/CD1/标题 125.mp3", 125, Some(1)),
            ("2020 - 1984 - 0000.mp3", 0, None),
            ("2020.mp3", 2020, None),
            ("2021 第3幕.mp3", 2021, None),
        ] {
            assert_eq!(
                path_numbers(path, &book, folder_prefix(group, &book)),
                Numbers {
                    track: Some(track),
                    disc
                },
                "{path}"
            );
        }
        for (value, n) in [
            ("CD001", Some(1)),
            ("dISk 2", Some(2)),
            ("CD1000", None),
            ("CD", None),
            ("CD1 Extra", None),
        ] {
            assert_eq!(disc_folder(value), n);
        }
        assert_eq!(index(Some("1.5/2")), Some(1));
        assert_eq!(index(Some("-1")), None);
        assert_eq!(index(Some("one")), None);
    }

    #[test]
    fn only_a_complete_disc_sequence_can_reorder_a_book() {
        for (numbers, expected) in [
            (vec![Some(2), Some(1), Some(2)], true),
            (vec![Some(2), Some(4)], false),
            (vec![Some(2), None], false),
            (vec![None], false),
        ] {
            let mut evidence = Evidence::default();
            for disc in numbers {
                evidence.add(Numbers { disc, track: None });
            }
            assert_eq!(evidence.sequential(), expected);
        }
    }
}
