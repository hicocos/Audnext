import { lazy, Suspense, useEffect } from "react";
import { AudioLines, ChevronUp, Moon, X } from "lucide-react";
import { usePlayer } from "@/contexts/PlayerContext";
import { BookCover, GlassButton, GlassModal } from "@/components/glass";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { progressPercent } from "@/lib/books";
import { loadModuleOnce } from "@/lib/assets";
import { formatClock } from "@/lib/format";
import { chapterIndexAt } from "@/lib/position";
import { PlayToggle, SeekBar, Skip, type Player } from "./PlaybackControls";
import { useMediaControls } from "./useMediaControls";
import "@/styles/player.css";

const loadPanel = loadModuleOnce(() => import("./ExpandedPlayer"));
const ExpandedPlayer = lazy(loadPanel);

function PanelStatus({ player, failed }: { player: Player; failed?: boolean }) {
  return (
    <GlassModal open size="sm" title="播放器" onClose={() => player.setExpanded(false)}>
      <p role={failed ? "alert" : "status"}>
        {failed ? "播放器面板加载失败。你仍可使用迷你播放器，稍后请重新加载页面。" : "正在加载播放面板…"}
      </p>
      <div className="mt-4 flex items-center justify-between gap-3">
        <PlayToggle player={player} />
        <GlassButton onClick={player.stop}>结束播放</GlassButton>
      </div>
    </GlassModal>
  );
}

export function PlayerDock() {
  const player = usePlayer();
  useMediaControls(player);
  const { book, isPlaying, isBusy, statusMessage, state, expanded } = player;
  // Keep the transport and OS media controls available even when the
  // full panel is still downloading or its chunk is no longer available.
  useEffect(() => {
    if (book) void loadPanel().catch(() => undefined);
  }, [book]);
  if (!book) return null;
  const current = player.position?.book_ms ?? 0;
  const chapter = player.chapters[chapterIndexAt(player.chapters, current)];
  const status =
    state === "failed" || isBusy || state === "buffering" || state === "ended" ? statusMessage : "";
  return (
    <>
      <aside className="player-dock" aria-label="迷你播放器">
        <div className="player-strip">
          <button
            type="button"
            className="mini-info"
            onClick={() => player.setExpanded(true)}
            title={status || book.title}
          >
            <span className="sr-only">展开播放器，</span>
            <BookCover url={book.coverUrl} title={book.title} size="xs" />
            <span className="min-w-0 flex-1">
              <strong className="flex items-center gap-1.5">
                {isPlaying && <AudioLines size={14} />}
                <span className="truncate">{book.title}</span>
                {player.sleepArmed && <Moon size={12} />}
              </strong>
              <span className="mini-subtitle" role={state === "failed" ? "alert" : undefined}>
                {status ||
                  [chapter?.title, formatClock(current) + " / " + formatClock(player.durationMs)]
                    .filter(Boolean)
                    .join(" · ")}
              </span>
            </span>
          </button>
          <div className="mini-controls">
            <Skip player={player} direction={-1} />
            <PlayToggle player={player} />
            <Skip player={player} direction={1} />
          </div>
          <SeekBar player={player} compact key={book.item_id} />
          <button
            type="button"
            className="mini-expand"
            aria-label="展开播放面板"
            onClick={() => player.setExpanded(true)}
          >
            <ChevronUp size={19} />
          </button>
          <button type="button" aria-label="结束播放" title="结束播放" onClick={player.stop}>
            <X size={18} />
          </button>
          <div className="mini-progress">
            <span style={{ transform: `scaleX(${progressPercent(current, player.durationMs) / 100})` }} />
          </div>
        </div>
      </aside>
      {expanded && (
        <ErrorBoundary fallback={<PanelStatus player={player} failed />}>
          <Suspense fallback={<PanelStatus player={player} />}>
            <ExpandedPlayer player={player} key={book.item_id} chapter={chapter?.title} />
          </Suspense>
        </ErrorBoundary>
      )}
    </>
  );
}
