import type { Book, Timeline, Track } from "./types";

export interface TrackFavorite {
  item: Book;
  track: Track;
  playable: boolean;
  media_version_id: string;
  added_at: string;
}

export interface TrackFavoriteAlbum {
  item: Book;
  track_count: number;
  last_added_at: string;
}

export interface FavoriteTracks {
  media_version_id: string | null;
  track_ids: string[];
}

export interface TrackChange {
  itemId: string;
  version: string;
  trackId: string;
  saved: boolean;
}

export function trackLabel(track: Track) {
  return track.label?.trim() || "第 " + track.ordinal + " 集";
}

export function withTrackFavorite(index: FavoriteTracks, change: TrackChange): FavoriteTracks {
  if (index.media_version_id !== change.version || index.track_ids.includes(change.trackId) === change.saved)
    return index;
  return {
    ...index,
    track_ids: change.saved
      ? [...index.track_ids, change.trackId]
      : index.track_ids.filter((id) => id !== change.trackId),
  };
}

// A fresh detail may contain a different edition than the open favorites page.
// Never pass an old whole-book offset to the new timeline.
export function favoriteTrackStart(
  entry: Pick<TrackFavorite, "track" | "media_version_id">,
  timeline: Timeline | null,
) {
  if (!timeline || entry.media_version_id !== timeline.media_version_id) return;
  const track = timeline.tracks[entry.track.ordinal - 1];
  if (
    track?.track_id !== entry.track.track_id ||
    track.offset_ms !== entry.track.offset_ms ||
    track.duration_ms !== entry.track.duration_ms
  ) return;
  return track.offset_ms;
}
