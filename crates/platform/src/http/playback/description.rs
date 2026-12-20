//! Playback receipts keep the original session/target and derived job state.
//! The edition, track formats and chapters are append-only. Referencing the
//! original version avoids storing a multi-megabyte copy on every seek.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    MEDIA_UNAVAILABLE, Position, Problem, Receipt, Session, Timeline, media, require_snapshot,
    store,
};

#[derive(Serialize)]
pub(super) struct Description {
    #[serde(flatten)]
    fields: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeline: Option<Timeline>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<Vec<DirectResource>>,
}

#[derive(Serialize)]
struct DirectResource {
    kind: &'static str,
    resource_id: Uuid,
    track_id: Uuid,
    url: String,
    content_type: Option<String>,
    time_origin_ms: i64,
    etag: String,
    length_bytes: i64,
}

#[derive(Serialize, Deserialize)]
struct LayoutReference {
    tracks: usize,
    chapters: usize,
    // All originals in a version share one validator. Store it once rather
    // than writing thousands of identical keys to every playback receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_key: Option<Uuid>,
    // Snapshot repair can rotate a source validator. Preserve the sparse
    // set of non-default keys, including the absence of a key at commit.
    cache_keys: BTreeMap<Uuid, Uuid>,
}

#[derive(Serialize)]
struct Saved<'a> {
    #[serde(flatten)]
    fields: &'a Value,
    layout_v1: LayoutReference,
}

fn resource(version: Uuid, track: &store::Track) -> DirectResource {
    let id = track.track_id;
    DirectResource {
        kind: "tracks",
        resource_id: id,
        track_id: id,
        url: format!("/api/v1/media/{version}/tracks/{id}"),
        content_type: track.content_type.clone(),
        time_origin_ms: track.offset_ms,
        etag: media::source_etag(id, &track.sha256, track.snapshot_cache_key),
        length_bytes: track.size_bytes,
    }
}

pub(super) fn direct(
    session: &Session,
    target: Uuid,
    position: Position,
    layout: &Timeline,
) -> Value {
    let mut fields = json!({
        "session": session.value(), "target_id": target,
        "position": position, "mode": "direct", "state": "ready", "job_id": null,
    });
    // In a mixed edition never advertise an incompatible original. Older
    // players request a fresh target when the next track isn't listed.
    if let Some(formats) = &session.playback_formats
        && !layout.tracks.iter().all(|t| super::direct(formats, t))
    {
        fields["resources"] = json!([resource(
            layout.media_version_id,
            super::selected_track(layout, position)
        )]);
    }
    fields
}

pub(super) async fn save(
    receipt: &Receipt<'_>,
    conn: &mut PgConnection,
    fields: &Value,
    layout: &Timeline,
) -> Result<(), crate::pg::Error> {
    let cache_keys = if fields["mode"] == "direct" && fields.get("resources").is_none() {
        layout
            .tracks
            .iter()
            .filter(|t| t.source_key.is_none())
            .filter_map(|t| t.snapshot_cache_key.map(|key| (t.track_id, key)))
            .collect()
    } else {
        BTreeMap::new()
    };
    let saved = Saved {
        fields,
        layout_v1: LayoutReference {
            tracks: layout.tracks.len(),
            chapters: layout.chapters.len(),
            source_key: layout.tracks.first().and_then(|t| t.source_key),
            cache_keys,
        },
    };
    receipt.save(conn, &saved).await
}

impl Description {
    pub(super) fn new(fields: Value, timeline: Timeline) -> Self {
        let version = timeline.media_version_id;
        let resources =
            (fields["mode"] == "direct" && fields.get("resources").is_none()).then(|| {
                timeline
                    .tracks
                    .iter()
                    .map(|track| resource(version, track))
                    .collect()
            });
        Self {
            fields,
            timeline: Some(timeline.display_names()),
            resources,
        }
    }

    /// The caller has already checked current play permission and the
    /// request digest. A retry must identify the original edition even if
    /// the item now has a different current version.
    pub(super) async fn replay(
        conn: &mut PgConnection,
        item: Uuid,
        mut fields: Value,
    ) -> Result<Self, Problem> {
        let invalid = Problem::Unavailable("invalid_playback_receipt");
        let version: Uuid = serde_json::from_value(fields["session"]["media_version_id"].clone())
            .map_err(|_| invalid)?;
        if fields.get("timeline").is_some() {
            // Complete receipts written by earlier releases.
            require_snapshot(conn, version).await?;
            return Ok(Self {
                fields,
                timeline: None,
                resources: None,
            });
        }
        let reference = fields
            .as_object_mut()
            .and_then(|object| object.remove("layout_v1"))
            .ok_or(invalid)?;
        let mut reference: LayoutReference =
            serde_json::from_value(reference).map_err(|_| invalid)?;
        let mut layout = store::timeline(conn, item, version).await?;
        if layout.has_unavailable_snapshot() {
            return Err(MEDIA_UNAVAILABLE);
        }
        if layout.tracks.len() != reference.tracks || layout.chapters.len() != reference.chapters {
            return Err(invalid);
        }
        for track in &mut layout.tracks {
            track.snapshot_cache_key = reference
                .source_key
                .or_else(|| reference.cache_keys.remove(&track.track_id));
        }
        if !reference.cache_keys.is_empty() {
            return Err(invalid);
        }
        Ok(Self::new(fields, layout))
    }
}
