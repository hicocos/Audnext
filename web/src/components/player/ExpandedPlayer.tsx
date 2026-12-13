import { RibbonMark } from "@/components/glass/SaveMark";
import { useActionResult } from "@/hooks/useActionResult";
import { CopyButton } from "@/components/glass";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router";
import {
  Clock3,
  ChevronDown,
  Ellipsis,
  Flag,
  Gauge,
  ListMusic,
  Moon,
  Play,
  RefreshCw,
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
import { bookLink } from "@/lib/position";
import { useAccountData } from "@/hooks/useAccountData";
import { Waveform } from "@/components/Waveform";
import { LoadError } from "@/components/ReaderState";
import type { Bookmark, Page, Position } from "@/lib/types";
import { BookCover, Dialog, GlassButton, GlassInput } from "@/components/glass";
import { ProgressChoiceForm } from "@/components/book/ProgressChoiceForm";
import { ChapterList } from "@/components/book/ChapterList";
import { chapterTarget } from "./useMediaControls";
import { usePlayerPull } from "./usePlayerPull";

const rates = [0.5, 0.75, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];
const modes = { direct: "原音频", remux: "转封装", transcode: "转码音频" };
type Panel = "chapters" | "rate" | "sleep" | "bookmark" | "more";
const panelNames: Record<Panel, string> = {
  chapters: "章节",
  sleep: "睡眠定时",
  rate: "播放速度",
  bookmark: "书签",
  more: "更多选项",
};
export default function ExpandedPlayer({ player, chapter }: { player: Player; chapter?: string }) {
  const book = player.book!;
  const [panel, setPanel] = useState<Panel>();
  const scroll = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const viewport = scroll.current;
    if (!viewport) return;
    // Full-screen players replace the cover with the selected tool. Only
    // the desktop dialog appends a panel below the playback controls.
    if (getComputedStyle(viewport).display !== "block") {
      viewport.scrollTop = 0;
      return;
    }
    const tools = viewport.querySelector(".player-tools");
    const top = tools
      ? tools.getBoundingClientRect().top - viewport.getBoundingClientRect().top + viewport.scrollTop
      : 0;
    viewport.scrollTop = panel ? Math.min(top, viewport.scrollHeight - viewport.clientHeight) : 0;
  }, [panel]);
  const [savedMark, markSaved] = useActionResult();
  const [marked, setMarked] = useState<Position>();
  const [markTitle, setMarkTitle] = useState("");
  const hide = () => player.setExpanded(false);
  const surface = usePlayerPull(hide);
  const next = chapterTarget(player, 1);
  const current = player.position?.book_ms || 0;
  const { seekTo } = player;
  const jump = useCallback(
    (ms: number) => {
      seekTo(ms);
      setPanel(undefined);
    },
    [seekTo],
  );
  const button = (mode: Panel, icon: ReactNode, label: string) => (
    <button
      type="button"
      key={mode}
      aria-label={mode === "bookmark" && savedMark ? "已存书签" : undefined}
      disabled={mode === "bookmark" && !player.position}
      aria-expanded={panel === mode}
      aria-controls={panel === mode ? "listening-options" : undefined}
      className={mode === "sleep" && player.sleepArmed ? "armed" : undefined}
      onClick={() => {
        if (mode === "bookmark" && player.position) {
          markSaved();
          setMarked(player.position);
          setMarkTitle(chapter || book.title);
        }
        setPanel(panel === mode ? undefined : mode);
      }}
    >
      {icon}
      <span>{label}</span>
    </button>
  );
  return (
    <Dialog open title="播放器" onClose={hide} className="player-dialog">
      <div className="player-shade" aria-hidden="true" />
      <div ref={surface} className={"dialog-panel player-panel" + (panel ? " has-panel" : "")}>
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
            {player.sleepArmed && (
              <p className="text-xs text-[var(--accent)]">
                <Timer player={player} />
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
        <div ref={scroll} className="player-scroll glass-scroll">
          <div className="playing">
            <div className="player-art">
              <BookCover url={book.coverUrl} title={book.title} size="lg" priority />
            </div>
            <div className="playing-info">
              <div>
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
              <SeekBar player={player} />
              <div className="play-controls">
                <GlassButton
                  size="icon"
                  variant="ghost"
                  aria-label="上一章或回到本章开头"
                  onClick={() => player.seekTo(chapterTarget(player, -1) || 0)}
                >
                  <SkipBack size={19} fill="currentColor" />
                </GlassButton>
                <Skip player={player} direction={-1} />
                <PlayToggle player={player} />
                <Skip player={player} direction={1} />
                <GlassButton
                  size="icon"
                  variant="ghost"
                  disabled={next === undefined}
                  aria-label="下一章"
                  onClick={() => next !== undefined && player.seekTo(next)}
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
            {button("bookmark", <RibbonMark saved={!!savedMark} size={19} />, savedMark ? "已存" : "书签")}
            {button("more", <Ellipsis size={19} />, "更多")}
          </div>
          {panel && (
            <div
              key={panel}
              className="player-subpanel"
              id="listening-options"
              role="region"
              aria-label={panelNames[panel]}
            >
              {panel !== "chapters" && (
                <div className="player-option-title">
                  <h2>{panelNames[panel]}</h2>
                  <GlassButton
                    variant="ghost"
                    size="icon"
                    aria-label="返回封面"
                    onClick={() => setPanel(undefined)}
                  >
                    <X size={17} />
                  </GlassButton>
                </div>
              )}
              {panel === "chapters" && (
                <ChapterList chapters={player.chapters} current={current} onSelect={jump} />
              )}
              {panel === "sleep" && <SleepControls player={player} close={() => setPanel(undefined)} />}
              {panel === "rate" && (
                <div className="player-rates">
                  {rates.map((r) => (
                    <button
                      key={r}
                      type="button"
                      aria-pressed={player.rate === r}
                      onClick={() => {
                        player.setRate(r);
                        setPanel(undefined);
                      }}
                    >
                      {r}×
                    </button>
                  ))}
                </div>
              )}
              {panel === "bookmark" && marked && (
                <>
                  <AddBookmark
                    position={marked}
                    title={markTitle}
                    itemId={book.item_id}
                    close={() => {
                      markSaved("success");
                      setPanel(undefined);
                    }}
                  />
                  <ListeningBookmarks player={player} jump={jump} />
                </>
              )}
              {panel === "more" && <More player={player} close={() => setPanel(undefined)} />}
            </div>
          )}
        </div>
      </div>
    </Dialog>
  );
}

function Timer({ player }: { player: Player }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!player.sleepDeadline) return;
    setNow(Date.now());
    const interval = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(interval);
  }, [player.sleepDeadline]);
  return player.sleepDeadline
    ? formatClock(Math.max(0, player.sleepDeadline - now + 999)) + " 后暂停"
    : player.sleepLabel;
}

function SleepControls({ player, close }: { player: Player; close: () => void }) {
  const [value, setValue] = useState("30");
  return (
    <div className="space-y-3">
      <div className="timer-presets flex flex-wrap gap-2">
        {[15, 30, 45, 60].map((minutes) => (
          <GlassButton
            size="sm"
            key={minutes}
            onClick={() => {
              player.startSleep(minutes);
              close();
            }}
          >
            {minutes} 分钟
          </GlassButton>
        ))}
        <GlassButton
          size="sm"
          onClick={() => {
            player.sleepAtChapter();
            close();
          }}
          disabled={player.state === "ended"}
        >
          本章结束
        </GlassButton>
      </div>
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          player.startSleep(Number(value));
          close();
        }}
      >
        <div className="w-24 flex-1">
          <GlassInput
            label="自定义分钟数"
            type="number"
            inputMode="numeric"
            min={1}
            max={360}
            required
            value={value}
            onChange={(e) => setValue(e.target.value)}
          />
        </div>
        <GlassButton type="submit" variant="tinted">
          设置定时
        </GlassButton>
        {player.sleepArmed && (
          <GlassButton
            variant="danger"
            onClick={() => {
              player.cancelSleep();
              close();
            }}
          >
            取消定时
          </GlassButton>
        )}
      </form>
    </div>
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
  const [note, setNote] = useState(title.slice(0, 1024));
  const [pending, setPending] = useState(false);
  const [key, setKey] = useState(() => crypto.randomUUID());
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
      close();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setPending(false);
    }
  };
  return (
    <form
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
            setKey(crypto.randomUUID());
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
      <div className="player-more-actions">
        <GlassButton size="sm" onClick={() => player.seekTo(0)}>
          <SkipBack size={14} />
          回到开头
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
      <TimeJump player={player} close={close} />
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

function ListeningBookmarks({ player, jump }: { player: Player; jump: (ms: number) => void }) {
  const [trail, setTrail] = useState<string[]>([]);
  const after = trail.at(-1);
  const { data, loading, error, reload } = useAccountData<Page<Bookmark>>(
    "/items/" + player.book!.item_id + "/bookmarks" + (after ? "?cursor=" + encodeURIComponent(after) : ""),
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
          return (
            <li key={mark.bookmark_id}>
              <button
                type="button"
                className="flex min-h-11 w-full items-center gap-3 text-left text-sm"
                onClick={() => jump(mark.position.book_ms)}
                disabled={!current}
              >
                <span className="min-w-0 flex-1 truncate" title={mark.note}>
                  {mark.note}
                </span>
                {current ? (
                  <span className="flex items-center gap-2 text-xs tabular-nums text-[var(--accent)]">
                    {formatClock(mark.position.book_ms)}
                    <Play size={14} />
                  </span>
                ) : (
                  <span className="text-xs text-[var(--ink-muted)]">旧版本</span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
      {(trail.length > 0 || data?.next_cursor) && (
        <div className="mt-2 flex gap-2">
          {trail.length > 0 && (
            <GlassButton size="sm" onClick={() => setTrail(trail.slice(0, -1))}>
              上一页
            </GlassButton>
          )}
          {data?.next_cursor && (
            <GlassButton size="sm" onClick={() => setTrail([...trail, data.next_cursor!])}>
              下一页
            </GlassButton>
          )}
        </div>
      )}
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
        按时间跳转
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
