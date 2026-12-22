import { useEffect, useRef } from "react";
import type { usePlayer } from "@/contexts/PlayerContext";
import { chapterTargetAt } from "@/lib/position";
import { chapterStart } from "@/lib/chapterSkip";

type Player = ReturnType<typeof usePlayer>;

export function chapterTarget(player: Player, direction: -1 | 1) {
  let at = player.position?.book_ms ?? 0;
  const chapter = player.chapterProgress.chapter;
  if (direction === -1 && chapter) {
    const start = chapterStart(player.chapters, chapter.start_ms, player.skipSettings);
    if (at <= start + 1200) at = chapter.start_ms;
  }
  return chapterTargetAt(player.chapters, at, direction);
}

export function useMediaControls(player: Player) {
  const latest = useRef(player);
  latest.current = player;
  const { book, rate, isPlaying, chapterProgress } = player;
  const { chapter, elapsedMs, durationMs } = chapterProgress;
  const seconds = Math.floor(elapsedMs / 1000);
  const audioTitle = player.favorites ? chapter?.title : undefined;

  useEffect(() => {
    if (!book) return;
    const skipChapter = (direction: 1 | -1) => {
      const order = latest.current.favorites;
      if (order) {
        latest.current.selectFavorite(Math.max(0, order.index + direction));
        return;
      }
      const ms = chapterTarget(latest.current, direction);
      if (ms !== undefined) latest.current.seekTo({ chapter: ms });
    };
    const shortcuts = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey
      )
        return;
      if (document.querySelector("dialog[open]:not(.player-dialog), .player-sheet")) return;
      const el = event.target as Element;
      if (
        el.closest?.(
          'input,textarea,select,button,a,summary,[contenteditable="true"],[role="textbox"],[role="slider"]',
        )
      )
        return;
      if (event.code === "Space" && !event.repeat) latest.current.togglePlay();
      else if (event.code === "ArrowLeft") latest.current.skip(-15_000);
      else if (event.code === "ArrowRight") latest.current.skip(30_000);
      else return;
      event.preventDefault();
    };
    document.addEventListener("keydown", shortcuts);
    const media = navigator.mediaSession;
    if (!media) return () => document.removeEventListener("keydown", shortcuts);
    try {
      media.metadata = new MediaMetadata({
        title: audioTitle || book.title,
        artist: book.authorLine,
        album: audioTitle ? book.title : "Audnext",
        artwork: book.coverUrl ? [{ src: book.coverUrl + "/360" }] : [],
      });
    } catch {
      /* Some engines implement actions without metadata. */
    }
    const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
      [
        "play",
        () => {
          if (!latest.current.isPlaying) latest.current.togglePlay();
        },
      ],
      [
        "pause",
        () => {
          if (latest.current.isPlaying) latest.current.togglePlay();
        },
      ],
      ["stop", () => latest.current.stop()],
      ["seekbackward", ({ seekOffset }) => latest.current.skip(-(seekOffset ?? 15) * 1000)],
      ["seekforward", ({ seekOffset }) => latest.current.skip((seekOffset ?? 30) * 1000)],
      [
        "seekto",
        ({ seekTime }) => {
          const current = latest.current;
          if (seekTime != null) current.seekTo(current.chapterProgress.toBookMs(seekTime * 1000));
        },
      ],
      ["previoustrack", () => skipChapter(-1)],
      ["nexttrack", () => skipChapter(1)],
    ];
    for (const [action, handler] of actions) {
      try {
        media.setActionHandler(action, handler);
      } catch {
        /* Unsupported action. */
      }
    }
    return () => {
      document.removeEventListener("keydown", shortcuts);
      for (const [action] of actions) {
        try {
          media.setActionHandler(action, null);
        } catch {
          /* Unsupported action. */
        }
      }
      media.metadata = null;
      media.playbackState = "none";
      try {
        media.setPositionState?.();
      } catch {
        /* Optional. */
      }
    };
  }, [book, audioTitle]);

  useEffect(() => {
    if (!book || !navigator.mediaSession || !durationMs) return;
    navigator.mediaSession.playbackState = isPlaying ? "playing" : "paused";
    try {
      navigator.mediaSession.setPositionState?.({
        duration: durationMs / 1000,
        position: Math.min(seconds, durationMs / 1000),
        playbackRate: rate,
      });
    } catch {
      /* Browser does not expose a seekable lock screen. */
    }
  }, [book, chapter?.chapter_id, durationMs, isPlaying, rate, seconds]);
}
