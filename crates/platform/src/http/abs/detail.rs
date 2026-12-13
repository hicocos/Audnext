//! The ABS library item and session use distinct track shapes. Keep a single
//! library file list even when the protocol requires it under two keys.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::media::seconds;
use crate::{
    http::Problem,
    pg::playback::{self, Timeline},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Detail {
    #[serde(flatten)]
    pub fields: Value,
    pub media: Media,
    library_files: [(); 0],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Media {
    #[serde(flatten)]
    pub fields: Value,
    chapters: Vec<Chapter>,
    audio_files: Arc<[AudioFile]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracks: Option<Arc<[AudioFile]>>,
    ebook_file: (),
}

#[derive(Deserialize)]
pub(super) struct FileRow {
    ordinal: i32,
    track_id: Uuid,
    label: Option<String>,
    offset_ms: i64,
    duration_ms: i64,
    size_bytes: i64,
}

impl From<&playback::Track> for FileRow {
    fn from(t: &playback::Track) -> Self {
        Self {
            ordinal: t.ordinal,
            track_id: t.track_id,
            label: t.label.clone(),
            offset_ms: t.offset_ms,
            duration_ms: t.duration_ms,
            size_bytes: t.size_bytes,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioFile {
    index: i32,
    ino: Uuid,
    title: String,
    content_url: &'static str,
    start_offset: f64,
    duration: f64,
    metadata: Metadata,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    filename: &'static str,
    ext: &'static str,
    path: &'static str,
    rel_path: &'static str,
    size: i64,
}

impl From<FileRow> for AudioFile {
    fn from(row: FileRow) -> Self {
        Self {
            index: row.ordinal,
            ino: row.track_id,
            title: row.label.unwrap_or_default(),
            content_url: "",
            start_offset: seconds(row.offset_ms),
            duration: seconds(row.duration_ms),
            metadata: Metadata {
                size: row.size_bytes,
                ..Default::default()
            },
        }
    }
}

#[derive(Serialize)]
pub(super) struct Chapter {
    id: usize,
    title: String,
    start: f64,
    end: f64,
}

impl Chapter {
    pub fn from_tracklist(id: usize, chapter: &playback::Chapter) -> Self {
        Self {
            id,
            title: chapter.title.clone(),
            start: seconds(chapter.start_ms),
            end: seconds(chapter.end_ms),
        }
    }
}

impl Detail {
    pub fn new(
        mut fields: Value,
        expanded: bool,
        playable: bool,
        layout: Option<&Timeline>,
        files: Vec<FileRow>,
        chapters: Vec<playback::Chapter>,
    ) -> Result<Self, Problem> {
        let media_fields = fields
            .as_object_mut()
            .and_then(|object| object.remove("media"))
            .filter(Value::is_object)
            .ok_or(Problem::Unavailable("invalid_book_card"))?;
        let audio_files: Arc<[AudioFile]> = match layout {
            Some(timeline) => timeline
                .tracks
                .iter()
                .map(|t| AudioFile::from(FileRow::from(t)))
                .collect(),
            None => files.into_iter().map(AudioFile::from).collect(),
        };
        let chapters = layout.map_or(chapters.as_slice(), |t| &t.chapters);
        let media = Media {
            fields: media_fields,
            chapters: chapters
                .iter()
                .enumerate()
                .map(|(i, c)| Chapter::from_tracklist(i, c))
                .collect(),
            tracks: expanded.then(|| {
                if playable {
                    audio_files.clone()
                } else {
                    Arc::default()
                }
            }),
            audio_files,
            ebook_file: (),
        };
        Ok(Self {
            fields,
            media,
            library_files: [],
        })
    }
}
