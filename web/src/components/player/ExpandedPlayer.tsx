import { randomUUID } from "@/lib/browser";
import { TrailPager } from "@/components/Pager";
import { RibbonMark } from "@/components/glass/SaveMark";
import { useActionResult } from "@/hooks/useActionResult";
import { CopyButton } from "@/components/glass";
import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router";
import {
  Clock3,
  ChevronDown,
  Ellipsis,
  Flag,
  Gauge,
  ListMusic,
  ListPlus,
  Moon,
  Play,
  RefreshCw,
  Scissors,
  SkipBack,
  SkipForward,
  Volume1,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { barStyle, PlayToggle, SeekBar, Skip, type Player } from "./PlaybackControls";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { formatClock } from "@/lib/format";
import { bookLink, chapterIndexAt } from "@/lib/position";
import { favoriteDirectory } from "@/lib/favoritePlayback";
import { sleepLabel, type SleepPlan } from "@/lib/sleep";
import { useAccountData } from "@/hooks/useAccountData";
import { useTrackFavoriteChanges } from "@/hooks/useTrackFavorites";
import { type FavoriteTracks, withTrackFavorite } from "@/lib/trackFavorites";
import { CollectionPicker } from "@/components/book/CollectionPicker";
import { TrackFavoriteButton } from "@/components/book/FavoriteButton";
import { Waveform } from "@/components/Waveform";
import { LoadError } from "@/components/ReaderState";
import type { Bookmark, Page, Position, Track } from "@/lib/types";
import { BookCover, Dialog, GlassButton, GlassInput } from "@/components/glass";
import { ProgressChoiceForm } from "@/components/book/ProgressChoiceForm";
import { ChapterList } from "@/components/book/ChapterList";
import { chapterTarget } from "./useMediaControls";
import { SleepControls, SleepStatus } from "./SleepControls";
import { RateControls } from "./RateControls";
import { ChapterSkipControls } from "./ChapterSkipControls";
import { usePlayerPull } from "./usePlayerPull";
import "@/styles/player-sheet.css";

const modes = { direct: "原音频", remux: "转封装", transcode: "转码音频" };
type Panel = "chapters" | "rate" | "sleep" | "skip" | "bookmark" | "more";
const panelNames: Record<Panel, string> = {
  chapters: "章节目录",
  sleep: "睡眠定时",
  rate: "播放速度",
  skip: "跳过片头片尾",
  bookmark: "书签",
  more: "更多选项",
};
export default function ExpandedPlayer({ player, chapter }: { player: Player; chapter?: string }) {
  const book = player.book!;
  const { site } = useApp();
  const [panel, setPanel] = useState<Panel>();
  const trigger = useRef<HTMLButtonElement | null>(null);
  const { notify } = useToast();
  const sleepNotice = useRef<(() => void) | undefined>(undefined);
  const hide = () => player.setExpanded(false);
  const { surface } = usePlayerPull(hide, "player");
  const { surface: sheet, dismiss: closeSheet } = usePlayerPull(
    () => setPanel(undefined),
    panel ? "sheet" : null,
  );
  useLayoutEffect(() => {
    if (!panel) {
      trigger.current?.focus({ preventScroll: true });
      trigger.current = null;
      return;
    }
    const body = sheet.current?.querySelector<HTMLElement>(".player-subpanel");
    if (!body) return;
    if (!body.contains(document.activeElement)) {
      // Don't open the software keyboard until the reader taps a field.
      sheet.current?.focus({ preventScroll: true });
    }
    // On phones the keyboard can resize the sheet after the browser has
    // already scrolled to the field. Keep its submit button with it if it fits.
    const resize = new ResizeObserver(() => {
      const input = document.activeElement;
      if (!(input instanceof HTMLInputElement) || !body.contains(input) || input.type === "range") return;
      const form = input.form;
      const room = body.clientHeight - parseFloat(getComputedStyle(body).scrollPaddingTop) - 8;
      const target = form && form.offsetHeight <= room ? form : input;
      target.scrollIntoView({ block: "nearest" });
    });
    resize.observe(body);
    return () => resize.disconnect();
  }, [panel, sheet]);
  const startSleep = (plan: SleepPlan) => {
    const timer = player.startSleep(plan);
    if (!timer) return;
    sleepNotice.current = notify(sleepLabel(timer), "success");
    closeSheet();
  };
  const [savedMark, markSaved] = useActionResult();
  const [marked, setMarked] = useState<Position>();
  const [markTitle, setMarkTitle] = useState("");
  const order = player.favorites;
  const entries = order?.entries;
  const directory = useMemo(() => entries && favoriteDirectory(entries), [entries]);
  const next = chapterTarget(player, 1);
  const current = player.position?.book_ms || 0;
  const { seekTo } = player;
  const playChapter = useCallback(
    (ms: number) => {
      seekTo({ chapter: ms }, "play");
      closeSheet();
    },
    [seekTo, closeSheet],
  );
  const settings = player.skipSettings;
  const skipping = settings && (settings.intro_seconds > 0 || settings.outro_seconds > 0);
  const button = (mode: Panel, icon: ReactNode, label: string) => (
    <button
      type="button"
      key={mode}
      aria-label={
        mode === "skip" ? panelNames.skip : mode === "bookmark" && savedMark ? "已存书签" : undefined
      }
      title={
        mode === "skip"
          ? skipping
            ? `片头 ${settings.intro_seconds} 秒 · 片尾 ${settings.outro_seconds} 秒`
            : panelNames.skip
          : undefined
      }
      aria-haspopup="dialog"
      disabled={mode === "bookmark" && !player.position}
      aria-expanded={panel === mode}
      aria-controls={panel === mode ? "listening-options" : undefined}
      className={(mode === "sleep" && player.sleep) || (mode === "skip" && skipping) ? "armed" : undefined}
      onClick={(event) => {
        trigger.current = event.currentTarget;
        // Reopening a tool should not leave the previous confirmation over it.
        sleepNotice.current?.();
        sleepNotice.current = undefined;
        if (mode === "bookmark" && player.position) {
          markSaved();
          setMarked(player.position);
          setMarkTitle(chapter || book.title);
        }
        setPanel(mode);
      }}
    >
      {icon}
      <span>{label}</span>
    </button>
  );
  return (
    <Dialog open title="播放器" onClose={panel ? closeSheet : hide} className="player-dialog">
      <div className="player-shade" aria-hidden="true" />
      <div ref={surface} className="dialog-panel player-panel" inert={!!panel}>
        <div className="player-light" aria-hidden="true">
          {book.coverUrl && <BookCover url={book.coverUrl} title={book.title} size="lg" />}
          <Waveform />
        </div>
        <header className="player-header">
          <GlassButton variant="ghost" size="icon" aria-label="收起播放器" onClick={hide}>
            <ChevronDown size={22} />
          </GlassButton>
          <div className="min-w-0 text-center">
            <div className="truncate text-sm font-medium">
              {player.state === "failed" ? "播放异常" : player.statusMessage}
            </div>
            {player.sleep && (
              <p className="text-xs text-[var(--accent)]">
                <SleepStatus timer={player.sleep} />
              </p>
            )}
          </div>
          <GlassButton
            variant="ghost"
            size="icon"
            aria-label="结束播放"
            title="结束播放"
            onClick={player.stop}
          >
            <X size={18} />
            <span className="stop-label">结束</span>
          </GlassButton>
        </header>
        <div className="player-scroll glass-scroll">
          <div className="playing">
            <div className="player-art">
              <BookCover url={book.coverUrl} title={book.title} size="lg" priority />
            </div>
            <div className="playing-info">
              <div className="playing-heading">
                <div className="min-w-0 flex-1">
                  <Link
                    to={"/reader/book/" + book.item_id}
                    onClick={hide}
                    className="playing-title"
                    title={book.title}
                  >
                    {book.title}
                  </Link>
                  <p className="playing-byline">
                    {chapter ? chapter + " · " : ""}
                    {book.authorLine}
                  </p>
                </div>
                {site?.track_favorites && <PlayingFavorite itemId={book.item_id} position={player.position} />}
              </div>
              <SeekBar player={player} />
              <div className="play-controls">
                <GlassButton
                  size="icon"
                  variant="ghost"
                  aria-label={order?.list ? "上一条书单音频" : order ? "上一条收藏音频" : "上一章或回到本章开头"}
                  onClick={() =>
                    order ? player.selectFavorite(Math.max(0, order.index - 1))
                      : player.seekTo({ chapter: chapterTarget(player, -1) || 0 })
                  }
                >
                  <SkipBack size={19} fill="currentColor" />
                </GlassButton>
                <Skip player={player} direction={-1} />
                <PlayToggle player={player} />
                <Skip player={player} direction={1} />
                <GlassButton
                  size="icon"
                  variant="ghost"
                  disabled={order ? order.index + 1 >= order.entries.length : next === undefined}
                  aria-label={order?.list ? "下一条书单音频" : order ? "下一条收藏音频" : "下一章"}
                  onClick={() =>
                    order ? player.selectFavorite(order.index + 1)
                      : next !== undefined && player.seekTo({ chapter: next })
                  }
                >
                  <SkipForward size={19} fill="currentColor" />
                </GlassButton>
              </div>
            </div>
          </div>
          {player.state === "failed" && (
            <p className="player-error" role="alert">
              {player.statusMessage}
              <button type="button" onClick={() => player.seekTo(0)}>
                从头播放
              </button>
              <button type="button" onClick={player.reportPlaybackFeedback}>
                反馈问题
              </button>
            </p>
          )}
          {order && !order.list && (
            <div className="sequence-note">
              <span>收藏连播 · {order.index + 1} / {order.entries.length}</span>
              <button type="button" onClick={player.stop}>结束连播</button>
            </div>
          )}
          {player.sequence && (
            <div className="sequence-note">
              <span className="truncate">正在连播 · {player.sequence.name}</span>
              <button type="button" onClick={player.endSequence}>
                关闭连播
              </button>
            </div>
          )}
          <div className="player-tools" data-glint="">
            {button("chapters", <ListMusic size={19} />, "目录")}
            {button("rate", <Gauge size={19} />, player.rate + "×")}
            {button("sleep", <Moon size={18} />, "定时")}
            {button("skip", <Scissors size={18} />, "跳过")}
            {button("bookmark", <RibbonMark saved={!!savedMark} size={19} />, savedMark ? "已存" : "书签")}
            {button("more", <Ellipsis size={19} />, "更多")}
          </div>
        </div>
      </div>
      {panel && (
        <div className="player-sheet-layer">
          <div className="player-sheet-shade" aria-hidden="true" onClick={closeSheet} />
          <div
            ref={sheet}
            id="listening-options"
            className="player-sheet"
            tabIndex={-1}
            role="dialog"
            aria-modal="true"
            aria-label={panelNames[panel]}
            onKeyDown={(event) => {
              if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing) return;
              event.preventDefault();
              closeSheet();
            }}
          >
            <div className="player-sheet-grip" aria-hidden="true" />
            <div className={"player-subpanel glass-scroll player-" + panel}>
              {(panel === "bookmark" || panel === "more" || panel === "skip") && (
                <div className="player-option-title">
                  <h2>{panelNames[panel]}</h2>
                  <GlassButton
                    variant="ghost"
                    size="icon"
                    aria-label={panel === "bookmark" ? "关闭书签面板" : "关闭" + panelNames[panel]}
                    onClick={closeSheet}
                  >
                    <X size={19} />
                  </GlassButton>
                </div>
              )}
              {panel === "chapters" && (
                order && directory ? (
                  <ChapterList
                    chapters={directory}
                    current={directory[order.index].start_ms}
                    label={order.list ? "书单选集" : "收藏连播"}
                    onSelect={(ms) => {
                      player.selectFavorite(chapterIndexAt(directory, ms));
                      closeSheet();
                    }}
                    onClose={closeSheet}
                  />
                ) : (
                  <ChapterList
                    chapters={player.chapters}
                    current={current}
                    onSelect={playChapter}
                    onClose={closeSheet}
                  />
                )
              )}
              {panel === "sleep" && <SleepControls player={player} start={startSleep} close={closeSheet} />}
              {panel === "skip" && (
                <ChapterSkipControls itemId={book.item_id} title={book.title} close={closeSheet} />
              )}
              {panel === "rate" && (
                <RateControls rate={player.rate} setRate={player.setRate} close={closeSheet} />
              )}
              {panel === "bookmark" && marked && (
                <>
                  <AddBookmark
                    position={marked}
                    title={markTitle}
                    itemId={book.item_id}
                    close={() => {
                      markSaved("success");
                      closeSheet();
                    }}
                  />
                  <ListeningBookmarks player={player} close={closeSheet} />
                </>
              )}
              {panel === "more" && <More player={player} close={closeSheet} />}
            </div>
          </div>
        </div>
      )}
    </Dialog>
  );
}

function PlayingFavorite({ itemId, position }: { itemId: string; position: Position | null }) {
  const { data, loading, error, reload, update } = useAccountData<FavoriteTracks>(
    "/me/track-favorites/" + itemId,
  );
  const { notify } = useToast();
  useTrackFavoriteChanges(reload, (change) => {
    if (change.itemId === itemId) update((current) => withTrackFavorite(current, change));
  });
  if (!position || !data || data.media_version_id !== position.media_version_id) {
    const message = error || (data && position ? "音频版本已更新，请从专辑页重新播放" : "");
    return (
      <GlassButton
        size="icon"
        loading={loading}
        disabled={!message}
        title={message || "正在读取音频收藏"}
        aria-label={message ? "重新读取音频收藏" : "正在读取音频收藏"}
        onClick={() => {
          if (message) notify(message, "info");
          reload();
        }}
      >
        <RefreshCw size={17} />
      </GlassButton>
    );
  }
  return (
    <TrackFavoriteButton
      itemId={itemId}
      version={position.media_version_id}
      trackId={position.track_id}
      saved={data.track_ids.includes(position.track_id)}
    />
  );
}

function AddBookmark({
  position,
  itemId,
  title,
  close,
}: {
  position: Position;
  itemId: string;
  title: string;
  close: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const form = useRef<HTMLFormElement>(null);
  const [note, setNote] = useState(title.slice(0, 1024));
  const [pending, setPending] = useState(false);
  const [key, setKey] = useState(() => randomUUID());
  const save = async () => {
    if (pending || !note.trim()) return;
    setPending(true);
    try {
      const bookmark = await accountRequest<Bookmark>(
        "/items/" + itemId + "/bookmarks",
        "POST",
        { position, note: note.trim() },
        key,
      );
      window.dispatchEvent(new CustomEvent("audnext:bookmark", { detail: bookmark }));
      notify("书签已保存至 " + formatClock(position.book_ms), "success");
      // A late response must not dismiss another tool opened in the meantime.
      if (form.current) close();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setPending(false);
    }
  };
  return (
    <form
      ref={form}
      className="flex flex-wrap items-end gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="min-w-[min(10rem,100%)] flex-1">
        <GlassInput
          label={"书签备注 · " + formatClock(position.book_ms)}
          required
          maxLength={2048}
          value={note}
          disabled={pending}
          onChange={(e) => {
            setNote(e.target.value);
            setKey(randomUUID());
          }}
        />
      </div>
      <GlassButton
        type="submit"
        variant="tinted"
        loading={pending}
        pendingLabel="正在保存"
        disabled={!note.trim()}
      >
        <RibbonMark size={17} />
        保存书签
      </GlassButton>
    </form>
  );
}

function More({ player, close }: { player: Player; close: () => void }) {
  const conflict = player.conflict;
  const { site } = useApp();
  // Capture the exact pair on tap. Playback can advance while a list is chosen.
  const [target, setTarget] = useState<{ item_id: string; title: string; track: Track }>();
  const current = player.book?.timeline.tracks.find((row) => row.track_id === player.position?.track_id);
  const [shareUrl, setShareUrl] = useState("");
  const [volumeSupported] = useState(() => {
    try {
      const el = new Audio();
      el.volume = 0.35;
      return Math.abs(el.volume - 0.35) < 0.01;
    } catch {
      return false;
    }
  });
  const [beforeMute, setBeforeMute] = useState(1);
  const Volume = player.volume === 0 ? VolumeX : player.volume < 0.5 ? Volume1 : Volume2;
  return (
    <div className="space-y-3 text-sm text-[var(--ink-secondary)]">
      {volumeSupported && (
        <div className="flex items-center gap-3">
          <GlassButton
            variant="ghost"
            size="icon"
            aria-label={player.volume ? "静音" : "取消静音"}
            onClick={() => {
              if (player.volume) {
                setBeforeMute(player.volume);
                player.setVolume(0);
              } else player.setVolume(beforeMute);
            }}
          >
            <Volume size={19} />
          </GlassButton>
          <input
            type="range"
            className="glass-slider h-10 min-w-0 flex-1"
            aria-label="音量"
            min={0}
            max={100}
            value={Math.round(player.volume * 100)}
            style={barStyle(player.volume * 100)}
            onChange={(e) => player.setVolume(Number(e.currentTarget.value) / 100)}
          />
          <span className="w-11 text-right text-xs tabular-nums">{Math.round(player.volume * 100)}%</span>
        </div>
      )}
      <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
        {[player.playbackMode && modes[player.playbackMode], player.syncMessage].filter(Boolean).join(" · ")}
      </p>
      {target && <CollectionPicker book={target} current={target.track} onClose={() => setTarget(undefined)} />}
      <div className="player-more-actions">
        {site?.collection_tracks && (
          <GlassButton size="sm" disabled={!current} onClick={() => {
            if (current && player.book) setTarget({ item_id: player.book.item_id, title: player.book.title, track: current });
          }} title="仅加入当前单集">
            <ListPlus size={15} /> 加入书单
          </GlassButton>
        )}
        <GlassButton size="sm" onClick={() => player.seekTo(0)}>
          <SkipBack size={14} />
          {player.favorites ? "回到本集开头" : "回到书首"}
        </GlassButton>
        <CopyButton
          size="sm"
          kind="link"
          onManual={setShareUrl}
          onCopied={() => setShareUrl("")}
          fallback="请手动选择并复制收听链接"
          confirmation={
            player.position ? "已复制 " + formatClock(player.position.book_ms) + " 的收听链接" : undefined
          }
          value={
            player.position && player.book
              ? bookLink(window.location, player.book.item_id, player.position)
              : ""
          }
          disabled={!player.position || player.position.book_ms >= player.durationMs}
        >
          复制此刻链接
        </CopyButton>
        <GlassButton size="sm" onClick={player.checkConflicts}>
          <RefreshCw size={14} />
          检查同步
        </GlassButton>
        <GlassButton size="sm" onClick={player.reportPlaybackFeedback}>
          <Flag size={14} />
          播放反馈
        </GlassButton>
      </div>
      {!player.favorites && <TimeJump player={player} close={close} />}
      {shareUrl && (
        <GlassInput
          label="复制后分享给有书库权限的读者"
          value={shareUrl}
          readOnly
          onFocus={(e) => e.target.select()}
        />
      )}
      {player.conflictStatus && <p role="status">{player.conflictStatus}</p>}
      {conflict && (
        <ProgressChoiceForm
          key={conflict.conflict_id + ":" + conflict.current.revision}
          record={conflict}
          timeline={player.book?.timeline}
          refresh={player.checkConflicts}
        />
      )}
    </div>
  );
}

function ListeningBookmarks({ player, close }: { player: Player; close: () => void }) {
  const [trail, setTrail] = useState<string[]>([]);
  const after = trail.at(-1);
  const { data, loading, error, reload } = useAccountData<Page<Bookmark>>(
    "/items/" + player.book!.item_id + "/bookmarks?include_total=true" + (after ? "&cursor=" + encodeURIComponent(after) : ""),
  );
  return (
    <section className="mt-4 border-t border-[var(--glass-border-subtle)] pt-3">
      <h3 className="mb-1 text-[.8125rem] font-semibold text-[var(--ink-muted)]">已存书签</h3>
      {loading && (
        <p role="status" className="py-2 text-sm">
          正在读取书签…
        </p>
      )}
      {error && <LoadError message={error} retry={reload} />}
      {data && !data.items.length && (
        <p className="py-1 text-sm leading-relaxed text-[var(--ink-muted)]">
          保存当前位置后，可以从这里跳回。
        </p>
      )}
      <ul className="bookmark-jumps">
        {data?.items.map((mark) => {
          const current = mark.position.media_version_id === player.book?.timeline.media_version_id;
          const order = player.favorites;
          const otherTrack = order && mark.position.track_id !== order.entries[order.index].track.track_id;
          return (
            <li key={mark.bookmark_id}>
              <button
                type="button"
                className="flex min-h-11 w-full items-center gap-3 text-left text-sm"
                onClick={() => {
                  player.seekTo(mark.position.book_ms);
                  close();
                }}
                disabled={!current || !!otherTrack}
              >
                <span className="min-w-0 flex-1 truncate" title={mark.note}>
                  {mark.note}
                </span>
                {current && !otherTrack ? (
                  <span className="flex items-center gap-2 text-xs tabular-nums text-[var(--accent)]">
                    {formatClock(mark.position.book_ms)}
                    <Play size={14} />
                  </span>
                ) : (
                  <span className="text-xs text-[var(--ink-muted)]">{current ? "其他音频" : "旧版本"}</span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
      <TrailPager
        label="书签翻页"
        trail={trail}
        setTrail={setTrail}
        busy={loading}
        next={data?.next_cursor}
        current={data?.current_page}
        total={data?.total_pages}
      />
    </section>
  );
}

function TimeJump({ player, close }: { player: Player; close: () => void }) {
  const [parts, setParts] = useState(["0", "0", "0"]);
  const hours = player.durationMs >= 3600000;
  const [h, m, s] = parts.map(Number);
  const ms = ((h * 60 + m) * 60 + s) * 1000;
  const valid =
    ms >= 0 && ms < player.durationMs && parts.every((v, i) => /^\d+$/.test(v) && (!i || Number(v) < 60));
  return (
    <details
      className="time-jump"
      onToggle={(e) => {
        if (!e.currentTarget.open) return;
        const details = e.currentTarget;
        // The form expands below the fold on short screens. Reveal its
        // controls without moving the audio timeline or opening the keyboard.
        requestAnimationFrame(() => {
          if (details.open && details.isConnected)
            details.querySelector("form")?.scrollIntoView({ block: "nearest" });
        });
      }}
    >
      <summary
        onClick={(event) => {
          // Initialize synchronously for pointer and keyboard activation. A deferred
          // toggle handler can otherwise overwrite the reader's first keystroke.
          if (event.currentTarget.closest("details")?.open) return;
          const at = Math.floor((player.position?.book_ms || 0) / 1000);
          setParts([Math.floor(at / 3600), Math.floor(at / 60) % 60, at % 60].map(String));
        }}
        className="flex min-h-11 cursor-pointer items-center gap-2 font-medium text-[var(--accent)]"
      >
        <Clock3 size={16} />
        按全书时间跳转
        <ChevronDown className="ml-auto" size={16} />
      </summary>
      <form
        className="mt-1 flex flex-wrap items-end gap-2 pb-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid) {
            player.seekTo(ms);
            close();
          }
        }}
      >
        {["时", "分", "秒"].map(
          (unit, i) =>
            (hours || i > 0) && (
              <div className="min-w-14 flex-1" key={unit}>
                <GlassInput
                  type="number"
                  inputMode="numeric"
                  label={unit}
                  min={0}
                  required
                  max={i === 0 ? Math.floor(player.durationMs / 3600000) : 59}
                  value={parts[i]}
                  onFocus={(e) => e.target.select()}
                  onChange={(e) => {
                    const next = [...parts];
                    next[i] = e.target.value;
                    setParts(next);
                  }}
                />
              </div>
            ),
        )}
        <GlassButton type="submit" variant="tinted" disabled={!valid}>
          跳转
        </GlassButton>
        {!valid && (
          <p role="status" className="basis-full text-xs text-[var(--ink-muted)]">
            请填写早于 {formatClock(player.durationMs)} 的时间。
          </p>
        )}
      </form>
    </details>
  );
}
