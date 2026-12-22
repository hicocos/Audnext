import { useMemo, useState } from "react";
import { Check } from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { matchesEpisode } from "@/lib/collections";
import { trackLabel } from "@/lib/trackFavorites";
import { formatClock } from "@/lib/format";
import type { Book, BookDetail, Track } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";
import "@/styles/episode-picker.css";

const pageSize = 60;

export function EpisodePicker({ book, existing, initial = [], wholeAdded, onPick, onBack }: {
  book: Book;
  existing?: Set<string>;
  wholeAdded?: boolean;
  initial?: Track[];
  onPick: (tracks: Track[]) => void;
  onBack: () => void;
}) {
  const detail = useAccountData<BookDetail>("timeline" in book ? null : "/items/" + book.item_id);
  const tracks = (("timeline" in book ? book as BookDetail : detail.data)?.timeline?.tracks) || [];
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [chosen, setChosen] = useState(() => new Set(initial.map((t) => t.track_id)));
  const matching = useMemo(() => tracks.filter((t) => matchesEpisode(t, query)), [tracks, query]);
  const available = matching.filter((t) => !existing?.has(t.track_id));
  const selected = tracks.filter((t) => chosen.has(t.track_id) && !existing?.has(t.track_id));
  const all = available.length > 0 && available.every((t) => chosen.has(t.track_id));
  const change = (rows: Track[], add: boolean) => {
    const next = new Set(chosen);
    for (const row of rows) {
      if (add) next.add(row.track_id);
      else next.delete(row.track_id);
    }
    setChosen(next);
  };
  const offset = page * pageSize;
  return (
    <GlassModal
      open
      title="选择单集"
      subtitle={book.title}
      className="episode-picker"
      onClose={onBack}
      footer={
        <>
          <GlassButton variant="ghost" onClick={onBack}>返回</GlassButton>
          <GlassButton variant="subtle" disabled={wholeAdded} onClick={() => onPick([])}>
            {wholeAdded ? "已加整本" : "选整本"}
          </GlassButton>
          <GlassButton variant="tinted" disabled={!selected.length} onClick={() => onPick(selected)}>
            <Check size={16} /> 确定{selected.length ? " · " + selected.length + " 集" : ""}
          </GlassButton>
        </>
      }
    >
      <GlassInput
        type="search" aria-label="搜索单集" placeholder="集数、标题或范围，如 5-12" value={query}
        onChange={(e) => { setPage(0); setQuery(e.target.value); }}
      />
      <div className="episode-actions">
        <span role="status">{query ? "找到 " : "共 "}{matching.length} 集 · 已选 {selected.length}</span>
        <button type="button" className="text-link" disabled={!available.length}
          onClick={() => change(available, !all)}>
          {all ? "取消全选" : query.trim() ? "全选结果" : "全选"}
        </button>
        <button type="button" className="text-link" disabled={!selected.length} onClick={() => setChosen(new Set())}>
          清空
        </button>
      </div>
      <div key={query + "/" + page} className="episode-rows glass-scroll">
        {detail.error && <LoadError message={detail.error} retry={detail.reload} />}
        {detail.loading && <p role="status">正在读取专辑…</p>}
        {!detail.loading && !detail.error && !matching.length && (
          <p className="py-6 text-center text-sm text-[var(--ink-muted)]">
            {tracks.length ? "没有匹配的单集" : "这张专辑暂无可选音频"}
          </p>
        )}
        {matching.slice(offset, offset + pageSize).map((track) => {
          const saved = !!existing?.has(track.track_id);
          const checked = chosen.has(track.track_id);
          return (
            <label key={track.track_id} className="episode-row">
              <input type="checkbox" checked={checked || saved} disabled={saved}
                onChange={() => change([track], !checked)} />
              {trackLabel(track).replace(/\s/g, "") === "第" + track.ordinal + "集" ? (
                <span className="col-span-2">{trackLabel(track)}</span>
              ) : (
                <>
                  <span className="tabular-nums text-[var(--ink-muted)]">{track.ordinal}</span>
                  <span className="line-clamp-2">{trackLabel(track)}</span>
                </>
              )}
              <span className="text-xs tabular-nums text-[var(--ink-muted)]">
                {saved ? "已加入" : formatClock(track.duration_ms)}
              </span>
            </label>
          );
        })}
      </div>
      {matching.length > pageSize && (
        <div className="episode-actions">
          <GlassButton size="sm" disabled={!page} onClick={() => setPage(page - 1)}>上一页</GlassButton>
          <span>{page + 1} / {Math.ceil(matching.length / pageSize)}</span>
          <GlassButton size="sm" disabled={offset + pageSize >= matching.length}
            onClick={() => setPage(page + 1)}>下一页</GlassButton>
        </div>
      )}
    </GlassModal>
  );
}
