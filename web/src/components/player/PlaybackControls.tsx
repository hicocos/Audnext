import { useRef, useState, type CSSProperties } from "react";
import { Pause, Play, RefreshCw, RotateCcw, RotateCw } from "lucide-react";
import { GlassButton } from "@/components/glass";
import type { usePlayer } from "@/contexts/PlayerContext";
import { progressPercent } from "@/lib/books";
import { formatClock, formatDuration } from "@/lib/format";

export type Player = ReturnType<typeof usePlayer>;

export function barStyle(pct: number) {
  return { "--progress": pct + "%" } as CSSProperties;
}

export function SeekBar({ player, compact = false }: { player: Player; compact?: boolean }) {
  // Hold the original chapter while dragging, even if playback advances to the next one.
  const [preview, setPreview] = useState<Player["chapterProgress"]>();
  const [remaining, setRemaining] = useState(false);
  const pointer = useRef<number | null>(null);
  const progress = preview ?? player.chapterProgress;
  const { elapsedMs: position, durationMs: total } = progress;
  const left = Math.max(0, Math.ceil((total - position) / (player.rate * 1000))) * 1000;
  const seek = (ms: number) => {
    setPreview(undefined);
    player.seekTo(progress.toBookMs(ms));
  };
  return (
    <div className={compact ? "seek-area compact-seek" : "seek-area"}>
      <input
        type="range"
        min={0}
        max={total}
        step={1}
        value={position}
        className="glass-slider"
        style={barStyle(progressPercent(position, total))}
        aria-label="播放进度"
        aria-valuetext={formatDuration(position) + "，共 " + formatDuration(total)}
        onPointerDown={(e) => {
          if (!e.isPrimary || e.button !== 0) return;
          pointer.current = e.pointerId;
          setPreview(progress);
          e.currentTarget.setPointerCapture(e.pointerId);
        }}
        onChange={(e) => {
          const value = Number(e.currentTarget.value);
          if (pointer.current === null) seek(value);
          else setPreview({ ...progress, elapsedMs: value });
        }}
        onPointerUp={(e) => {
          if (pointer.current !== e.pointerId) return;
          pointer.current = null;
          seek(Number(e.currentTarget.value));
        }}
        onLostPointerCapture={(e) => {
          if (e.pointerId === pointer.current) {
            pointer.current = null;
            setPreview(undefined);
          }
        }}
        onKeyDown={(e) => {
          const deltas: Record<string, number> = {
            ArrowLeft: -5000,
            ArrowDown: -5000,
            ArrowRight: 5000,
            ArrowUp: 5000,
            PageDown: -30000,
            PageUp: 30000,
          };
          if (Object.hasOwn(deltas, e.key)) {
            e.preventDefault();
            seek(position + deltas[e.key]);
          }
        }}
      />
      <span>{formatClock(position)}</span>
      {compact ? (
        <span>{formatClock(total)}</span>
      ) : (
        <button
          type="button"
          className="duration-toggle"
          aria-label={
            remaining
              ? "按 " + player.rate + " 倍速剩余 " + formatDuration(left) + "，显示总时长"
              : "总时长 " + formatDuration(total) + "，显示剩余时间"
          }
          title={remaining ? "显示总时长" : "按当前倍速显示剩余时间"}
          onClick={() => setRemaining(!remaining)}
        >
          {remaining ? "剩余 " + formatClock(left) : "共 " + formatClock(total)}
        </button>
      )}
    </div>
  );
}

export function PlayToggle({ player }: { player: Player }) {
  const retry = player.state === "failed";
  const Icon = retry ? RefreshCw : player.isPlaying ? Pause : Play;
  const label = retry
    ? "重试播放"
    : player.isPlaying
      ? "暂停"
      : player.state === "ended"
        ? "重新播放"
        : "播放";
  return (
    <GlassButton
      variant="tinted"
      size="icon"
      className="play-toggle"
      aria-label={label}
      title={label}
      loading={player.isBusy}
      onClick={player.togglePlay}
    >
      <Icon fill={retry ? "none" : "currentColor"} size={20} />
    </GlassButton>
  );
}

export function Skip({ player, direction }: { player: Player; direction: 1 | -1 }) {
  const Icon = direction === 1 ? RotateCw : RotateCcw;
  const seconds = direction === 1 ? 30 : 15;
  const label = (direction === 1 ? "快进 " : "后退 ") + seconds + " 秒";
  return (
    <button
      className="play-skip"
      type="button"
      onClick={() => player.skip(seconds * direction * 1000)}
      aria-label={label}
      title={label}
    >
      <Icon size={28} strokeWidth={1.6} />
      <span aria-hidden="true">{seconds}</span>
    </button>
  );
}
