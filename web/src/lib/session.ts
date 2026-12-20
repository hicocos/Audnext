import { randomUUID } from "./browser.ts";
import { anySignal, timeoutSignal, checkAbort } from "./abort";
import { authorized } from "./api";
import { supportsHls } from "./hls";
import { delay, retryMediaRequest } from "./mediaRequest";
import type { Identity, Position, Timeline } from "./types";

export type BranchMode = "progress" | "history_only";

export interface Session {
  session_id: string;
  branch_id: string;
  branch_mode: BranchMode;
  track_selection?: boolean;
  item_id: string;
  device_id: string;
  media_version_id: string;
  initial_base_revision: number;
  start_position: Position;
  state: "active" | "suspended" | "closed";
  active_until: string;
  sync_deadline_at: string;
}

export interface MediaResource {
  kind: "tracks" | "artifacts" | "manifests";
  track_id: string | null;
  url: string;
  etag?: string | null;
  time_origin_ms: number;
  window_end_ms?: number;
}

interface PlaybackTarget {
  session: Session;
  target_id: string;
  timeline: Timeline;
  position: Position;
  mode: "direct" | "remux" | "transcode";
}

export interface Playback extends PlaybackTarget {
  state: "ready";
  resources: MediaResource[];
}

export type PlaybackReceipt =
  | Playback
  | (PlaybackTarget & {
      state: "preparing";
      job_id: string;
      retry_after_seconds: number;
    });

export function mediaFor(playback: Playback, position: Position): MediaResource | undefined {
  return (
    playback.resources.find((resource) => resource.track_id === position.track_id) ??
    (playback.position.track_id === position.track_id
      ? playback.resources.find((resource) => resource.track_id === null)
      : undefined)
  );
}

export function capabilities(audio: HTMLAudioElement): {
  formats: { container: string; codec: string }[];
  hls: boolean;
} {
  const supported = [
    ["mp3", "mp3", "audio/mpeg"],
    ["mp4", "aac", 'audio/mp4; codecs="mp4a.40.2"'],
    ["mp4", "alac", 'audio/mp4; codecs="alac"'],
    ["flac", "flac", "audio/flac"],
    ["ogg", "opus", 'audio/ogg; codecs="opus"'],
    ["ogg", "vorbis", 'audio/ogg; codecs="vorbis"'],
    ...["pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le", "pcm_u8"].map((codec) => [
      "wav",
      codec,
      "audio/wav",
    ]),
  ];
  return {
    formats: supported
      .filter(([, , m]) => audio.canPlayType(m) !== "")
      .map(([container, codec]) => ({ container, codec })),
    hls: supportsHls(audio),
  };
}

interface CreateSession {
  device_id: string;
  item_id: string;
  capabilities: ReturnType<typeof capabilities>;
  preference: "auto";
  start_position?: Position;
  media_version_id?: string;
}

export interface SessionCreation {
  key: string;
  body: CreateSession;
}

export class Sessions {
  constructor(private readonly identity: Identity) {}

  creation(item: string, start?: Position, version = start?.media_version_id): SessionCreation {
    return {
      key: randomUUID(),
      body: {
        device_id: this.identity.device.device_id,
        item_id: item,
        capabilities: capabilities(document.createElement("audio")),
        preference: "auto",
        ...(start ? { start_position: start } : {}),
        ...(version ? { media_version_id: version } : {}),
      },
    };
  }

  create(command: SessionCreation, signal?: AbortSignal): Promise<PlaybackReceipt> {
    return authorized(this.identity, "/playback/sessions", "POST", command.body, command.key, signal);
  }

  cancelCreation(command: SessionCreation, signal: AbortSignal): Promise<void> {
    return authorized(
      this.identity,
      "/playback/sessions/cancel-creation",
      "POST",
      command.body,
      command.key,
      signal,
    );
  }

  get(session: Session, signal?: AbortSignal): Promise<Session> {
    return authorized(
      this.identity,
      `/playback/sessions/${session.session_id}`,
      "GET",
      undefined,
      undefined,
      signal,
    );
  }

  renew(session: Session, key: string, signal?: AbortSignal): Promise<Session> {
    return authorized(
      this.identity,
      `/playback/sessions/${session.session_id}/renew`,
      "POST",
      undefined,
      key,
      signal,
    );
  }

  select(session: Session, position: Position, key: string, signal?: AbortSignal): Promise<PlaybackReceipt> {
    return authorized(
      this.identity,
      `/playback/sessions/${session.session_id}/playback`,
      "POST",
      { position },
      key,
      signal,
    );
  }

  async ready(receipt: PlaybackReceipt, signal: AbortSignal): Promise<Playback> {
    const deadline = anySignal([signal, timeoutSignal(120_000)]);
    let current = receipt;
    const url = `/playback/sessions/${receipt.session.session_id}/playback?target_id=${receipt.target_id}`;
    while (current.state === "preparing") {
      await delay(current.retry_after_seconds * 1000, deadline);
      current = await retryMediaRequest(
        () => authorized<PlaybackReceipt>(this.identity, url, "GET", undefined, undefined, deadline),
        deadline,
      );
    }
    checkAbort(deadline);
    if (current.target_id !== receipt.target_id) throw new Error("播放位置已经变更");
    return current;
  }

  close(session: Session, signal?: AbortSignal): Promise<Session> {
    return authorized(
      this.identity,
      `/playback/sessions/${session.session_id}/close`,
      "POST",
      undefined,
      undefined,
      signal,
    );
  }
}
