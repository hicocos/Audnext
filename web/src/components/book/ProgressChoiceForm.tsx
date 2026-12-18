import { randomUUID } from "@/lib/browser";
import { useId, useRef, useState } from "react";
import { usePlayer } from "@/contexts/PlayerContext";
import { ApiError, describeError } from "@/lib/api";
import { formatClock, formatDuration } from "@/lib/format";
import { positionAt } from "@/lib/position";
import type { ProgressChoice, SyncConflict, Timeline } from "@/lib/types";
import { GlassButton } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

export function ProgressChoiceForm({
  record,
  timeline,
  refresh,
}: {
  record: SyncConflict;
  timeline?: Timeline | null;
  refresh: () => void;
}) {
  const name = useId();
  const player = usePlayer();
  const [choice, setChoice] = useState<ProgressChoice["choice"]>();
  const [time, setTime] = useState(record.current.position?.book_ms || 0);
  const [busy, setBusy] = useState(false);
  const [issue, setIssue] = useState("");
  const request = useRef<{ payload: string; key: string }>(undefined);
  const current = record.current.position;
  const manual =
    timeline?.tracks?.length && timeline.media_version_id === record.current_media_version_id
      ? timeline
      : null;
  const ms = manual ? Math.min(time, manual.duration_ms) : 0;
  const unmapped = record.reasons.includes("unmapped_media_version");
  const playing = player.book?.item_id === record.item_id && (player.isPlaying || player.isBusy);
  const submit = async () => {
    if (!choice || busy || playing || (choice === "position" && !manual)) return;
    setIssue("");
    setBusy(true);
    try {
      const selection: ProgressChoice =
        choice === "position" ? { choice, position: positionAt(manual!, ms) } : { choice };
      const payload = JSON.stringify([record.current.revision, record.current_media_version_id, selection]);
      if (request.current?.payload !== payload) request.current = { payload, key: randomUUID() };
      await player.resolveConflict(record, selection, request.current.key);
    } catch (e) {
      setIssue(
        e instanceof ApiError && e.status === 409
          ? "此书的进度或音频已更新，请刷新后重新选择。"
          : describeError(e),
      );
    } finally {
      setBusy(false);
    }
  };
  if (!record.current_media_version_id)
    return <p className="text-sm">此书暂无可用的音频版本，无法选择进度。</p>;
  const option = (id: ProgressChoice["choice"], label: string, value?: string) => (
    <label className="flex min-h-11 cursor-pointer flex-wrap items-center gap-x-2 gap-y-1 rounded-xl border border-[var(--glass-border-subtle)] px-3 py-2 has-checked:border-[var(--accent-border)] has-checked:bg-[var(--accent-soft)]">
      <input
        type="radio"
        name={name}
        value={id}
        checked={id === choice}
        onChange={() => setChoice(id)}
        className="size-4 accent-[var(--accent)]"
      />
      {label}
      <span className="ml-auto font-medium tabular-nums">{value}</span>
    </label>
  );
  return (
    <div className="space-y-3 text-sm text-[var(--ink-secondary)]">
      <fieldset className="min-w-0 space-y-2" disabled={busy}>
        <legend className="mb-2 leading-relaxed">
          {unmapped ? "音频版本已变化，旧位置无法直接沿用。" : "有两份进度，请选择下次从哪里继续。"}
        </legend>
        {option("current", "保留当前进度", current ? formatClock(current.book_ms) : "尚无")}
        {unmapped ? (
          <p className="text-xs">另一会话的旧位置为 {formatClock(record.branch_position.book_ms)}</p>
        ) : (
          option("branch", "使用另一会话进度", formatClock(record.branch_position.book_ms))
        )}
        {manual && option("position", "自选位置", choice === "position" ? formatClock(ms) : undefined)}
        {manual && choice === "position" && (
          <div>
            <input
              aria-label="自选续播位置"
              type="range"
              min={0}
              step={1000}
              max={manual.duration_ms}
              value={ms}
              className="h-10 w-full accent-[var(--accent)]"
              aria-valuetext={formatDuration(ms)}
              onChange={(event) => setTime(event.currentTarget.valueAsNumber)}
            />
            <p className="text-right text-xs text-[var(--ink-muted)]">
              总时长 {formatClock(manual.duration_ms)}
            </p>
          </div>
        )}
      </fieldset>
      {issue && <LoadError message={issue} retry={refresh} />}
      {playing ? (
        <GlassButton onClick={player.togglePlay} disabled={player.isBusy}>
          暂停播放后再保存
        </GlassButton>
      ) : (
        <GlassButton
          loading={busy}
          variant="tinted"
          onClick={submit}
          disabled={!choice || (choice === "position" && !manual)}
        >
          保存续播位置
        </GlassButton>
      )}
    </div>
  );
}
