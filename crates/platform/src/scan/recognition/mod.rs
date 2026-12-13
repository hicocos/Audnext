//! Local audiobook recognition. The defaults follow Audiobookshelf 2.38
//! (scandir, AudioFileScanner, BookScanner). Native overrides remain separate.
mod audio;
mod naming;
pub(super) mod overdrive;
mod sidecars;

use std::collections::BTreeSet;

use crate::pg::catalog::Metadata;

use super::media::clean;

pub(super) use audio::{audio_tags, order_tracks};
pub(super) use naming::{book_metadata, disc_folder};
pub(super) use sidecars::Sidecars;

fn text(value: &str, limit: usize) -> Option<String> {
    let value = clean(value.trim(), limit);
    (!value.trim().is_empty()).then_some(value)
}

fn list<'a>(input: impl IntoIterator<Item = &'a str>, limit: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    input
        .into_iter()
        .filter_map(|s| text(s, limit))
        .filter(|s| seen.insert(s.clone()))
        .take(64)
        .collect()
}

fn nonempty<T>(values: Vec<T>) -> Option<Vec<T>> {
    (!values.is_empty()).then_some(values)
}

fn names(value: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for segment in value
        .split(" and ")
        .flat_map(|s| s.split([';', '&', '；', '、', '，', '＆', '\n']))
    {
        let parts: Vec<_> = segment
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        // Family, Given is common for western author directories. CJK commas
        // separate people, including when there are exactly two of them.
        let inverted = parts.len() >= 2 && parts.len().is_multiple_of(2)
            && !segment.chars().any(|c| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{3040}'..='\u{31ff}' | '\u{ac00}'..='\u{d7af}' | '\u{20000}'..='\u{323af}'))
            && parts.chunks_exact(2).all(|pair| !pair[0].contains(' '));
        if inverted {
            names.extend(parts.chunks_exact(2).map(|p| format!("{} {}", p[1], p[0])));
        } else {
            names.extend(parts.into_iter().map(str::to_owned));
        }
        if names.len() >= 64 {
            break;
        }
    }
    nonempty(list(names.iter().map(String::as_str), 256))
}

fn series(data: &mut Metadata, raw: &str, sequence: Option<&str>) {
    let raw = raw.trim();
    let (name, number) = raw
        .rsplit_once(" #")
        .filter(|(name, n)| !name.trim().is_empty() && !n.is_empty() && !n.contains([' ', '#']))
        .map_or((raw, None), |(name, n)| (name, Some(n)));
    let Some(name) = text(name, 256) else { return };
    let entries = data.fields.series.get_or_insert_default();
    if entries.len() < 64 && !entries.contains(&name) {
        if let Some(number) = sequence.or(number).and_then(|n| text(n, 64)) {
            data.sequences.insert(name.clone(), number);
        }
        entries.push(name);
    }
}

fn genres(data: &mut Metadata, genres: Vec<String>) {
    if !genres.is_empty() {
        data.bibliography.genres = genres;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_people_without_inverting_chinese_names() {
        for (input, expected) in [
            ("许甲,许乙 & 许甲", vec!["许甲", "许乙"]),
            (
                "许甲、许乙，许丙；许丁",
                vec!["许甲", "许乙", "许丙", "许丁"],
            ),
            (
                "Kishimi, Ichiro, Koga, Fumitake",
                vec!["Ichiro Kishimi", "Fumitake Koga"],
            ),
            (
                "Kishimi, Ichiro & Koga, Fumitake",
                vec!["Ichiro Kishimi", "Fumitake Koga"],
            ),
            (
                "Jane Smith, Bob Jones and Grace Ng",
                vec!["Jane Smith", "Bob Jones", "Grace Ng"],
            ),
        ] {
            assert_eq!(names(input).unwrap(), expected);
        }
        assert_eq!(names(" , ; & "), None);
    }
}
