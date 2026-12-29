//! The ABS library item and session use distinct track shapes. Keep a single
//! library file list even when the protocol requires it under two keys.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::media::seconds;
use crate::{
    http::Problem,
    pg::playback::{self, Timeline, names},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Detail {
    #[serde(flatten)]
    pub fields: Value,
    pub media: Media,
    library_files: Vec<LibraryFile>,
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
    container: Option<String>,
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
            container: t.container.clone(),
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
    mime_type: &'static str,
    metadata: Arc<Metadata>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryFile {
    ino: Uuid,
    file_type: &'static str,
    is_supplementary: bool,
    metadata: Arc<Metadata>,
    added_at: i64,
    updated_at: i64,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    filename: String,
    ext: &'static str,
    path: &'static str,
    rel_path: &'static str,
    size: i64,
    // Use the same unknown-time sentinel as the parent ABS item, without
    // exposing timestamps or paths from the host filesystem.
    birthtime_ms: i64,
    mtime_ms: i64,
    ctime_ms: i64,
}

impl From<FileRow> for AudioFile {
    fn from(row: FileRow) -> Self {
        // Downloaders use this extension when storing a file locally. Never
        // publish the operator's original filename, directory or object key.
        let (mime_type, ext) = crate::http::media::downloads::abs_format(row.container.as_deref());
        let title = names::track(row.label.as_deref(), row.ordinal).into_owned();
        let filename = names::filename(Some(&title), row.ordinal, ext);
        Self {
            index: row.ordinal,
            ino: row.track_id,
            title,
            content_url: "",
            start_offset: seconds(row.offset_ms),
            duration: seconds(row.duration_ms),
            mime_type,
            metadata: Arc::new(Metadata {
                filename,
                ext,
                size: row.size_bytes,
                ..Default::default()
            }),
        }
    }
}

#[test]
fn file_metadata_includes_times_but_no_source_paths() {
    let file = AudioFile::from(FileRow {
        ordinal: 1,
        track_id: Uuid::new_v4(),
        label: None,
        offset_ms: 0,
        duration_ms: 1000,
        size_bytes: 1234,
        container: Some("mp4".into()),
    });
    let metadata = serde_json::to_value(file.metadata).unwrap();
    for field in ["birthtimeMs", "mtimeMs", "ctimeMs"] {
        assert_eq!(metadata[field], 0);
    }
    assert_eq!(metadata["path"], "");
    assert_eq!(metadata["relPath"], "");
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
        let added_at = fields["addedAt"].as_i64().unwrap_or_default();
        let updated_at = fields["updatedAt"].as_i64().unwrap_or_default();
        let chapters = chapters
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let title =
                    names::chapter(&c.title, i + 1, c.start_ms, c.end_ms, &audio_files, |f| {
                        (
                            (f.start_offset * 1000.).round() as i64,
                            (f.duration * 1000.).round() as i64,
                            Some(f.title.as_str()),
                        )
                    });
                Chapter {
                    id: i,
                    title: title.into_owned(),
                    start: seconds(c.start_ms),
                    end: seconds(c.end_ms),
                }
            })
            .collect();
        let library_files = audio_files
            .iter()
            .map(|file| LibraryFile {
                ino: file.ino,
                file_type: "audio",
                is_supplementary: false,
                metadata: file.metadata.clone(),
                added_at,
                updated_at,
            })
            .collect();
        let media = Media {
            fields: media_fields,
            chapters,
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
            library_files,
        })
    }
}
