//! Display names are projections of published metadata. Do not rewrite
//! immutable media versions, scan signatures, chapter boundaries or IDs.
use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, sync::LazyLock};

fn placeholder(value: &str) -> bool {
    static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:(?:chapter|track|audio|untitled|unknown|未命名(?:音轨|章节)?|章节)[ _.-]*[0-9]*|[a-f0-9]{32,64}|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$"
    ).unwrap()
    });
    value.is_empty()
        || value.contains('�')
        || value.chars().any(char::is_control)
        || value.starts_with(['/', '\\'])
        || value.contains(":/")
        || value.contains(":\\")
        || value.contains("../")
        || value.contains("..\\")
        || GENERIC.is_match(value)
}

pub(crate) fn track(raw: Option<&str>, ordinal: i32) -> Cow<'_, str> {
    let value = raw.unwrap_or_default().trim();
    let stem = value
        .rsplit_once('.')
        .filter(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "m4a"
                    | "m4b"
                    | "mp3"
                    | "aac"
                    | "flac"
                    | "wav"
                    | "ogg"
                    | "opus"
                    | "mka"
                    | "aiff"
                    | "wma"
                    | "caf"
            )
        })
        .map_or(value, |(stem, _)| stem.trim());
    if placeholder(stem) || !stem.chars().any(char::is_alphanumeric) {
        format!("第{ordinal}集").into()
    } else {
        Cow::Borrowed(stem)
    }
}

// Single-chapter files often have the same embedded "Chapter 1" for
// thousands of consecutive tracks. Use the corresponding track only when
// the boundaries agree. Multiple chapters in one file retain their titles.
pub(crate) fn chapter<'a, T>(
    title: &'a str,
    number: usize,
    start: i64,
    end: i64,
    tracks: &'a [T],
    span: impl Fn(&'a T) -> (i64, i64, Option<&'a str>),
) -> Cow<'a, str> {
    let value = title.trim();
    if !placeholder(value) && value.chars().any(char::is_alphanumeric) {
        return value.into();
    }
    if let Ok(i) = tracks.binary_search_by_key(&start, |t| span(t).0) {
        let (_, duration, label) = span(&tracks[i]);
        if (start + duration).abs_diff(end) <= 120 {
            return track(label, i as i32 + 1);
        }
    }
    format!("第{number}章").into()
}

impl super::Timeline {
    pub(crate) fn display_names(mut self) -> Self {
        for (i, c) in self.chapters.iter_mut().enumerate() {
            let title = chapter(&c.title, i + 1, c.start_ms, c.end_ms, &self.tracks, |t| {
                (t.offset_ms, t.duration_ms, t.label.as_deref())
            });
            if title != c.title {
                c.title = title.into_owned();
            }
        }
        for t in &mut self.tracks {
            let label = track(t.label.as_deref(), t.ordinal);
            if Some(label.as_ref()) != t.label.as_deref() {
                t.label = Some(label.into_owned());
            }
        }
        self
    }
}

pub(crate) fn catalog(item: &mut Value) {
    let Some(timeline) = item.get_mut("timeline").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(tracks) = timeline.get_mut("tracks").and_then(Value::as_array_mut) {
        for (i, t) in tracks.iter_mut().enumerate() {
            let raw = t["label"].as_str();
            let name = track(raw, i as i32 + 1);
            if Some(name.as_ref()) != raw {
                t["label"] = Value::String(name.into_owned());
            }
        }
    }
    // Keep the projected label borrow independent of the chapter array.
    let Some(mut chapters) = timeline.remove("chapters") else {
        return;
    };
    if let (Some(items), Some(tracks)) = (
        chapters.as_array_mut(),
        timeline.get("tracks").and_then(Value::as_array),
    ) {
        for (i, c) in items.iter_mut().enumerate() {
            let raw = c["title"].as_str().unwrap_or_default();
            let name = chapter(
                raw,
                i + 1,
                c["start_ms"].as_i64().unwrap_or_default(),
                c["end_ms"].as_i64().unwrap_or_default(),
                tracks,
                |t| {
                    (
                        t["offset_ms"].as_i64().unwrap_or_default(),
                        t["duration_ms"].as_i64().unwrap_or_default(),
                        t["label"].as_str(),
                    )
                },
            );
            if name != raw {
                c["title"] = Value::String(name.into_owned());
            }
        }
    }
    timeline.insert("chapters".into(), chapters);
}

/// A portable filename component independent of physical paths and UUIDs.
/// A leading track number also disambiguates duplicate titles after cleanup.
pub(crate) fn filename(raw: Option<&str>, ordinal: i32, ext: &str) -> String {
    let title = track(raw, ordinal);
    let mut stem = title
        .chars()
        .map(|c| match c {
            '/' => '／',
            '\\' => '＼',
            ':' => '：',
            '*' => '＊',
            '?' => '？',
            '"' => '＂',
            '<' => '＜',
            '>' => '＞',
            '|' => '｜',
            c if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') => {
                ' '
            }
            c => c,
        })
        .collect::<String>();
    stem.truncate(stem.floor_char_boundary(200));
    let stem = stem.trim_matches([' ', '.']);
    let number = stem
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or_default();
    if number.parse::<i32>() == Ok(ordinal) || stem == format!("第{ordinal}集") {
        format!("{stem}{ext}")
    } else {
        format!("{ordinal:04} {stem}{ext}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readable_portable_names() {
        assert_eq!(filename(Some("0001 礼物"), 1, ".m4a"), "0001 礼物.m4a");
        assert_eq!(
            filename(Some("0002 黑色卡片.m4a"), 2, ".m4a"),
            "0002 黑色卡片.m4a"
        );
        assert_eq!(
            filename(Some("人间/故事:一"), 5, ".mp3"),
            "0005 人间／故事：一.mp3"
        );
        for bad in [
            None,
            Some(""),
            Some("Chapter 1"),
            Some("bad�"),
            Some("9c099f38-e62c-45f4-9b40-c6c30c961022"),
            Some("../secret"),
        ] {
            assert_eq!(filename(bad, 4, ".mp3"), "第4集.mp3");
        }
        assert!(filename(Some(&"书".repeat(255)), 88, ".flac").len() <= 255);
        let tracks = [
            (0, 1000, Some("0001 礼物")),
            (1000, 500, Some("0002 黑色卡片")),
        ];
        assert_eq!(
            chapter("Chapter 1", 2, 1000, 1500, &tracks, |r| *r),
            "0002 黑色卡片"
        );
        assert_eq!(
            chapter("原有标题", 2, 1000, 1500, &tracks, |r| *r),
            "原有标题"
        );
        assert_eq!(
            chapter("Chapter 1", 3, 1350, 1500, &tracks, |r| *r),
            "第3章"
        );
    }
}
