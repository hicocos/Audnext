//! OverDrive MP3s can carry an XML list of track-local chapter starts.
//! Only use this source when every track has a well-formed list.
use roxmltree::{Document, ParsingOptions};
use serde::{Deserialize, Serialize};

use super::text;
use crate::scan::media::{Audio, Chapter};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(in crate::scan) struct Marker {
    title: String,
    start_ms: i64,
}

fn time(value: &str) -> Option<i64> {
    let mut parts = value.trim().rsplit(':');
    let seconds: f64 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next().unwrap_or("0").parse().ok()?;
    let hours: u32 = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() || !(0.0..60.0).contains(&seconds) || minutes >= 60 {
        return None;
    }
    Some(
        i64::from(hours) * 3_600_000
            + i64::from(minutes) * 60_000
            + (seconds * 1000.0).round() as i64,
    )
}

pub(in crate::scan) fn parse(value: &str, limit: usize) -> Option<Vec<Marker>> {
    let doc = Document::parse_with_options(
        value,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: u32::try_from(limit.saturating_mul(10).saturating_add(16))
                .unwrap_or(u32::MAX),
            entity_resolver: None,
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "Markers" {
        return None;
    }
    let mut result = Vec::new();
    let mut seen = 0;
    for marker in root.children().filter(|n| n.tag_name().name() == "Marker") {
        seen += 1;
        if seen > limit {
            return None;
        }
        let field = |key| {
            marker
                .children()
                .find(|n| n.tag_name().name() == key)?
                .text()
        };
        let title = text(field("Name")?, 256)?;
        if title.to_ascii_lowercase().contains("continued")
            || title
                .as_bytes()
                .windows(2)
                .any(|p| p[0] == b'(' && p[1].is_ascii_digit())
        {
            continue;
        }
        let start_ms = time(field("Time")?)?;
        result.push(Marker { title, start_ms });
    }
    (seen > 0).then_some(result)
}

pub(super) fn chapters<'a>(tracks: impl Iterator<Item = &'a Audio>) -> Option<Vec<Chapter>> {
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut offset = 0i64;
    for track in tracks {
        for marker in track.markers.as_ref()? {
            if marker.start_ms >= track.duration_ms {
                return None;
            }
            let start_ms = offset.checked_add(marker.start_ms)?;
            if let Some(previous) = chapters.last_mut() {
                if previous.start_ms >= start_ms {
                    return None;
                }
                previous.end_ms = start_ms;
            }
            chapters.push(Chapter {
                title: marker.title.clone(),
                start_ms,
                end_ms: 0,
            });
        }
        offset = offset.checked_add(track.duration_ms)?;
    }
    chapters.last_mut()?.end_ms = offset;
    Some(chapters)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_valid_overdrive_markers_are_used() {
        let markers = parse("<Markers><Marker><Time>0:00.500</Time><Name>前言</Name></Marker><Marker><Time>1:02:03.4</Time><Name>正文</Name></Marker><Marker><Name>正文 (1)</Name></Marker><Marker><Name>Chapter continued</Name></Marker></Markers>",4).unwrap();
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].start_ms, 500);
        assert_eq!(markers[1].start_ms, 3_723_400);
        assert!(
            parse(
                "<Markers><Marker><Time>-1</Time><Name>bad</Name></Marker></Markers>",
                1
            )
            .is_none()
        );
        assert!(parse("<!DOCTYPE x><Markers/>", 1).is_none());
    }
}
