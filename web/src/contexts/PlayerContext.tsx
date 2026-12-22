import { listPlayback, type ListeningList } from "@/lib/listPlayback";
import { randomUUID } from "@/lib/browser";
import { anySignal, timeoutSignal, checkAbort } from "@/lib/abort";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ApiError, authorized, describeError } from "@/lib/api";
import { playbackBlock, sections } from "@/lib/books";
import { useChapterSkips } from "@/hooks/useChapterSkips";
import { chapterStart, crossedSkip, fitsChapter, type SkipSettings } from "@/lib/chapterSkip";
import { entryKey, isNamedList, nextPlayable, type Collections } from "@/lib/collections";
import {
  favoriteChapter,
  favoritePosition,
  loadFavoriteOrder,
  matchesFavorite,
  resolveFavorite,
  type FavoriteOrder,
} from "@/lib/favoritePlayback";
import { streamHls } from "@/lib/hls";
import { retryMediaRequest } from "@/lib/mediaRequest";
import {
  mediaFor,
  Sessions,
  type MediaResource,
  type PlaybackReceipt,
  type SessionCreation,
} from "@/lib/session";
import { chapterIndexAt, chapterProgressAt, positionAt } from "@/lib/position";
import { episodeTimer, readSleepPlan, validMinutes, type SleepPlan, type SleepTimer } from "@/lib/sleep";
import { maxRate, minRate, readPlaybackRate } from "@/lib/playbackRate";
import { seekAudio } from "@/lib/mediaSeek";
import { Branch, Sync, type SyncAction } from "@/lib/sync";
import type {
  BookDetail,
  Chapter,
  Page,
  Position,
  ProgressChoice,
  SyncConflict,
  Timeline,
  Track,
} from "@/lib/types";
import { useApp } from "./AppContext";
import { useToast } from "./ToastContext";

type PlayerLifecycleState =
  "idle" | "preparing" | "seeking" | "buffering" | "reconnecting" | "playing" | "paused" | "ended" | "failed";

export interface ActivePlayerBook {
  item_id: string;
  title: string;
  coverUrl: string | null;
  authorLine: string;
  timeline: Timeline;
}


type SeekAction = "preserve" | "play";
type PlaybackPoint = number | { chapter: number };

// Some browsers grant autoplay per element. Keep that element across tracks,
// but tie every listener and asynchronous continuation to a single source.
interface MediaBinding {
  audio: HTMLAudioElement;
  resource: MediaResource;
  endMs: number;
  stop: AbortController;
}

interface PlayerContextValue {
  book: ActivePlayerBook | null;
  state: PlayerLifecycleState;
  playbackMode: "direct" | "remux" | "transcode" | null;
  statusMessage: string;
  syncMessage: string;
  position: Position | null;
  durationMs: number;
  chapters: Chapter[];
  chapterProgress: ReturnType<typeof chapterProgressAt>;
  isPlaying: boolean;
  isBusy: boolean;
  rate: number;
  volume: number;
  setVolume: (volume: number) => void;
  sequence: ListeningList | null;
  endSequence: () => void;
  favorites: FavoriteOrder | null;
  playFavorites: (signal: AbortSignal, albumId?: string, trackId?: string) => Promise<void>;
  selectFavorite: (index: number) => void;
  sleep: SleepTimer | null;
  lastSleep: SleepPlan | null;
  conflict: SyncConflict | null;
  conflictStatus: string;
  expanded: boolean;
  setExpanded: (v: boolean) => void;
  skipSettings?: SkipSettings;
  acceptSkipSettings: (next: SkipSettings) => void;
  playBook: (detail: BookDetail, start?: PlaybackPoint, sequence?: ListeningList) => void;
  togglePlay: () => void;
  stop: () => void;
  seekTo: (point: PlaybackPoint, action?: SeekAction) => void;
  skip: (deltaMs: number) => void;
  setRate: (rate: number) => void;
  startSleep: (plan: SleepPlan) => SleepTimer | undefined;
  setFinishEpisode: (enabled: boolean) => void;
  cancelSleep: () => void;
  checkConflicts: () => Promise<void>;
  resolveConflict: (record: SyncConflict, selection: ProgressChoice, key: string) => Promise<void>;
  reportPlaybackFeedback: () => void;
  flushBeforeLogout: () => Promise<boolean>;
}

const PlayerContext = createContext<PlayerContextValue | null>(null);

// List rows, security settings and replay buttons do not need timeupdate events.
type PlayerControls = Pick<
  PlayerContextValue,
  "book" | "playBook" | "playFavorites" | "setExpanded" | "flushBeforeLogout"
>;
const PlayerControlsContext = createContext<PlayerControls | null>(null);

export function usePlayerControls(): PlayerControls {
  const controls = useContext(PlayerControlsContext);
  if (!controls) throw new Error("usePlayerControls must be used within PlayerProvider");
  return controls;
}

function autoplayBlocked(error: unknown): boolean {
  return error instanceof DOMException && error.name === "NotAllowedError";
}

function samePosition(a?: Position | null, b?: Position | null): boolean {
  return (
    a?.media_version_id === b?.media_version_id &&
    a?.track_id === b?.track_id &&
    a?.track_ms === b?.track_ms &&
    a?.book_ms === b?.book_ms
  );
}

export function PlayerProvider({ children }: { children: ReactNode }) {
  const { identity, openFeedback, accountRequest, site, profile, refreshSite } = useApp();
  const syncLimit = useRef(profile?.limits?.sync_batch);
  useEffect(() => {
    syncLimit.current = profile?.limits?.sync_batch;
  }, [profile?.limits?.sync_batch]);
  const { notify } = useToast();

  const [book, setBook] = useState<ActivePlayerBook | null>(null);
  const {
    current: skipRef,
    settings: skipSettings,
    initial: skipLoad,
    accept: acceptSkipSettings,
    open: loadSkipSettings,
  } = useChapterSkips(book?.item_id);
  const [state, setState] = useState<PlayerLifecycleState>("idle");
  const [playbackMode, setPlaybackMode] = useState<"direct" | "remux" | "transcode" | null>(null);
  const [statusMessage, setStatusMessage] = useState("未开始");
  const [syncMessage, setSyncMessage] = useState("");
  const [position, setPosition] = useState<Position | null>(null);
  const [timeline, setTimeline] = useState<Timeline | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const preferenceKey = "audnext:rate:" + identity?.user_id;
  const [rate, setRateState] = useState(() => readPlaybackRate(preferenceKey));
  const [volume, setVolumeState] = useState(1);
  const [sequence, setSequence] = useState<ListeningList | null>(null);
  const [favorites, setFavorites] = useState<FavoriteOrder | null>(null);
  const favoriteRef = useRef<FavoriteOrder | null>(null);
  const favoriteBook = useRef<BookDetail | null>(null);
  const favoriteStart = useRef<AbortController | null>(null);
  // A stopped timer resumes at the next favorite. After the last one, replay
  // starts at the front of the queue, never at the start of the album.
  const favoriteResume = useRef<number | null>(null);
  const selectFavoriteRef = useRef<(index: number) => void>(() => {});
  const finishFavoriteRef = useRef<(signal: AbortSignal, sleepHere: boolean) => Promise<void>>(async () => {});
  const sleepKey = "audnext:sleep:" + identity?.user_id;
  const [lastSleep, setLastSleep] = useState(() => readSleepPlan(sleepKey));
  const [sleep, setSleep] = useState<SleepTimer | null>(null);
  const [conflict, setConflict] = useState<SyncConflict | null>(null);
  const [conflictStatus, setConflictStatus] = useState("");
  const [expanded, setExpanded] = useState(false);

  // Imperative playback engine refs (mirrors all invariants from original player.ts)
  const syncRef = useRef<Sync | null>(null);
  const sessionsRef = useRef<Sessions | null>(null);
  const bookRef = useRef<ActivePlayerBook | null>(null);
  const timelineRef = useRef<Timeline | null>(null);
  const chaptersRef = useRef<Chapter[]>([]);
  const cursorRef = useRef<Position | null>(null);
  const playbackRef = useRef<PlaybackReceipt | undefined>(undefined);
  const elementRef = useRef<HTMLAudioElement | undefined>(undefined);
  const mediaRef = useRef<MediaBinding | undefined>(undefined);
  const branchRef = useRef<Branch | undefined>(undefined);
  const releasingRef = useRef<Promise<void> | undefined>(undefined);
  const lifecycleRef = useRef<AbortController>(new AbortController());
  const playbackWorkRef = useRef<
    { abort: AbortController; done: Promise<void>; seekAction?: SeekAction } | undefined
  >(undefined);
  const selectingRef = useRef<Promise<PlaybackReceipt> | undefined>(undefined);
  const pendingCreationRef = useRef<SessionCreation | undefined>(undefined);
  const pendingTargetRef = useRef<{ key: string; position: Position; session: string } | undefined>(
    undefined,
  );
  const renewalRef = useRef<{ branch: Branch; key: string; pending?: Promise<void> } | undefined>(undefined);
  const bufferedSeekRef = useRef<{ audio: HTMLAudioElement; previousTime: number } | undefined>(undefined);
  const intendedRef = useRef(false);
  const failedRef = useRef(false);
  const attemptedRecoveryRef = useRef(false);
  const sampleAtRef = useRef<number | undefined>(undefined);
  const rateRef = useRef(rate);
  const volumeRef = useRef(volume);
  const sleepRef = useRef<SleepTimer | null>(null);
  const naturalEndRef = useRef(false);
  const checkSkipRef = useRef<() => boolean>(() => false);
  const stallTimerRef = useRef<number | undefined>(undefined);
  const renewingRef = useRef(false);
  const nextRenewalAttemptRef = useRef(0);
  const feedbackErrorRef = useRef<{ error_code: string; related_request_id?: string } | undefined>(undefined);

  const updateStatus = useCallback((nextState: PlayerLifecycleState, msg: string) => {
    setState(nextState);
    setStatusMessage(msg);
  }, []);

  const displayPosition = useCallback((pos: Position) => {
    cursorRef.current = pos;
    setPosition(pos);
  }, []);

  const applyTimeline = useCallback((layout: Timeline) => {
    if (timelineRef.current !== layout || favoriteRef.current) {
      chaptersRef.current = favoriteRef.current ? [favoriteChapter(favoriteRef.current)] : sections(layout);
    }
    timelineRef.current = layout;
    setTimeline(layout);
  }, []);

  const replaceSleep = useCallback((timer: SleepTimer | null) => {
    sleepRef.current = timer;
    setSleep(timer);
  }, []);
  const clearSleepTimer = useCallback(() => replaceSleep(null), [replaceSleep]);

  const episodeLimit = useCallback((plan: SleepPlan, layout: Timeline, at: number) => {
    const order = favoriteRef.current;
    if (!order) return episodeTimer(plan, sections(layout), at, layout.duration_ms);
    const count = plan.mode === "episodes" ? plan.count : 1;
    const stop = Math.min(order.entries.length - 1, order.index + count - 1);
    return {
      phase: "episode" as const,
      plan,
      episode: stop + 1,
      favoriteStop: stop,
      endMs: order.index === stop ? favoriteChapter(order).end_ms : Infinity,
    };
  }, []);

  const computePosition = useCallback((): Position => {
    const media = mediaRef.current;
    const layout = timelineRef.current;
    if (!media || !layout) return cursorRef.current!;
    const { audio, resource, endMs } = media;
    return positionAt(layout, Math.min(endMs - 1, resource.time_origin_ms + audio.currentTime * 1000));
  }, []);

  const emitEvent = useCallback((action: SyncAction, pos: Position, elapsed?: number) => {
    try {
      const branch = branchRef.current;
      if (!branch || branch.historyOnly) return;
      branch.add(action, pos, elapsed);
      void branch.flush();
    } catch (error) {
      mediaRef.current?.audio.pause();
      setIsPlaying(false);
      sampleAtRef.current = undefined;
      intendedRef.current = false;
      setStatusMessage(error instanceof Error ? describeError(error) : "浏览器无法保存播放进度");
    }
  }, []);

  const capture = useCallback(
    (pos?: Position) => {
      const audio = mediaRef.current?.audio;
      if (!audio || sampleAtRef.current === undefined) return;
      const currentPos = pos ?? computePosition();
      const branch = branchRef.current;
      if (!branch) {
        emitEvent("listen", currentPos);
        sampleAtRef.current = performance.now();
        return;
      }
      const now = performance.now();
      const span = currentPos.book_ms - branch.last.book_ms;
      const elapsed = Math.min(120_000, now - sampleAtRef.current, span / audio.playbackRate);
      if (elapsed < 1) return;
      sampleAtRef.current = now;
      emitEvent("listen", currentPos, Math.round(elapsed));
    },
    [computePosition, emitEvent],
  );

  const cancelMedia = useCallback((switching = false) => {
    const old = mediaRef.current;
    mediaRef.current = undefined;
    old?.stop.abort();
    if (stallTimerRef.current !== undefined) {
      window.clearTimeout(stallTimerRef.current);
      stallTimerRef.current = undefined;
    }
    bufferedSeekRef.current = undefined;
    setIsPlaying(false);
    const audio = elementRef.current;
    if (!audio || switching || !audio.hasAttribute("src")) return;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
  }, []);

  const cancelCreation = useCallback(() => {
    const pending = pendingCreationRef.current;
    pendingCreationRef.current = undefined;
    if (pending && syncRef.current) {
      syncRef.current.cancelCreation(pending);
    }
  }, []);

  const cancelPlaybackWork = useCallback(() => {
    const work = playbackWorkRef.current;
    playbackWorkRef.current = undefined;
    setIsBusy(false);
    cancelCreation();
    work?.abort.abort();
  }, [cancelCreation]);

  const pauseAudio = useCallback(
    (record: boolean, boundary?: Position) => {
      const audio = mediaRef.current?.audio;
      if (!audio) return;
      capture(boundary);
      sampleAtRef.current = undefined;
      audio.pause();
      setIsPlaying(false);
      const pos = boundary ?? computePosition();
      if (boundary && mediaRef.current) {
        audio.currentTime = (boundary.book_ms - mediaRef.current.resource.time_origin_ms) / 1000;
      }
      displayPosition(pos);
      if (record) {
        emitEvent("pause", pos);
        updateStatus("paused", "已暂停");
      }
    },
    [capture, computePosition, displayPosition, emitEvent, updateStatus],
  );

  const finishSession = useCallback(() => {
    intendedRef.current = false;
    const branch = branchRef.current;
    const layout = timelineRef.current;
    if (branch && layout) {
      let pos = branch.last;
      const audio = mediaRef.current?.audio;
      if (
        audio &&
        !audio.ended &&
        audio.played.length > 0 &&
        cursorRef.current?.book_ms !== layout.duration_ms
      ) {
        if (bufferedSeekRef.current && cursorRef.current) pos = cursorRef.current;
        else if (!audio.seeking) pos = computePosition();
      }
      capture(pos);
      displayPosition(pos);
      if (branch.hasProgressEvents) emitEvent("stop", pos);
      releasingRef.current = branch.finish();
    }
    sampleAtRef.current = undefined;
    cancelMedia();
    branchRef.current = undefined;
    playbackRef.current = undefined;
    pendingTargetRef.current = undefined;
    renewalRef.current = undefined;
    failedRef.current = false;
    attemptedRecoveryRef.current = false;
    feedbackErrorRef.current = undefined;
  }, [cancelMedia, capture, computePosition, displayPosition, emitEvent]);

  const pauseForSleep = useCallback(() => {
    clearSleepTimer();
    naturalEndRef.current = false;
    intendedRef.current = false;
    if (playbackWorkRef.current) {
      // An optimistic buffered seek may already have moved the audio element.
      // Release it at the last confirmed cursor, ignoring a late selection.
      cancelPlaybackWork();
      finishSession();
    } else if (mediaRef.current && !mediaRef.current.audio.paused) {
      pauseAudio(true);
    }
    updateStatus("paused", "睡眠定时已到期");
    notify("睡眠定时已到期，播放已暂停", "info");
  }, [cancelPlaybackWork, clearSleepTimer, finishSession, notify, pauseAudio, updateStatus]);

  // A countdown runs in real time, independent of playback speed. Resolve
  // "finish this episode" at expiry, after any seeks and track changes.
  const checkSleepDeadline = useCallback(() => {
    const timer = sleepRef.current;
    if (timer?.phase !== "countdown" || Date.now() < timer.deadline) return false;
    const audio = mediaRef.current?.audio;
    const layout = timelineRef.current;
    // The final timeupdate precedes ended. Only ended knows the exact next
    // track/window position, even when the deadline coincides with that event.
    if (audio?.ended && intendedRef.current && !playbackWorkRef.current) return false;
    if (
      timer.plan.finishEpisode &&
      layout &&
      audio &&
      !audio.paused &&
      intendedRef.current &&
      !audio.seeking
    ) {
      const pos = computePosition();
      replaceSleep(episodeLimit(timer.plan, layout, pos.book_ms));
      return false;
    }
    pauseForSleep();
    return true;
  }, [computePosition, episodeLimit, pauseForSleep, replaceSleep]);

  useEffect(() => {
    if (sleep?.phase !== "countdown") return;
    let timeout: number;
    const check = () => {
      window.clearTimeout(timeout);
      if (sleepRef.current !== sleep) return;
      const delay = sleep.deadline - Date.now();
      if (delay > 0) timeout = window.setTimeout(check, delay);
      else checkSleepDeadline();
    };
    check();
    document.addEventListener("visibilitychange", check);
    return () => {
      window.clearTimeout(timeout);
      document.removeEventListener("visibilitychange", check);
    };
  }, [sleep, checkSleepDeadline]);

  const checkEpisodeEnd = useCallback(() => {
    const timer = sleepRef.current;
    if (timer?.phase !== "episode") return false;
    const end = timer.endMs;
    const audio = mediaRef.current?.audio;
    const layout = timelineRef.current;
    if (!audio || !layout || audio.paused || audio.seeking || playbackWorkRef.current) return false;
    if (computePosition().book_ms < end) return false;
    clearSleepTimer();
    intendedRef.current = false;
    pauseAudio(true, positionAt(layout, end));
    updateStatus("paused", "本集结束，已暂停");
    return true;
  }, [clearSleepTimer, computePosition, pauseAudio, updateStatus]);

  // Embedded episodes can end between two native timeupdate events, especially
  // at 2–3×. Schedule a closer check in the last second, keeping ended in
  // charge of actual track boundaries.
  useEffect(() => {
    const media = mediaRef.current;
    if (!isPlaying || isBusy || !position || !media) return;
    let boundary = sleep?.phase === "episode" ? sleep.endMs : media.endMs;
    if (skipSettings && (skipSettings.intro_seconds || skipSettings.outro_seconds)) {
      const chapters = chaptersRef.current;
      const chapter = chapters[chapterIndexAt(chapters, position.book_ms)];
      const { intro_seconds: intro, outro_seconds: outro } = skipSettings;
      if (chapter) {
        const length = chapter.end_ms - chapter.start_ms;
        const tail = chapter.end_ms - outro * 1000;
        if (outro && tail > position.book_ms && fitsChapter(length, intro, outro)) {
          boundary = Math.min(boundary, tail);
        } else if (intro) boundary = Math.min(boundary, chapter.end_ms);
      }
    }
    if (boundary >= media.endMs || boundary <= position.book_ms || boundary - position.book_ms > 1000 * rate)
      return;
    let timeout: number;
    const check = () => {
      if (sleepRef.current !== sleep || mediaRef.current !== media || media.audio.paused) return;
      const delay = (boundary - computePosition().book_ms) / rate;
      if (delay <= 0) {
        if (!checkSleepDeadline() && !checkEpisodeEnd()) checkSkipRef.current();
      } else timeout = window.setTimeout(check, Math.max(12, delay));
    };
    check();
    return () => window.clearTimeout(timeout);
  }, [
    checkEpisodeEnd,
    checkSleepDeadline,
    computePosition,
    isBusy,
    isPlaying,
    position,
    rate,
    sleep,
    skipSettings,
  ]);

  const showError = useCallback(
    (error: unknown) => {
      if (error instanceof ApiError && error.code === "MEDIA_CHANNEL_RESTRICTED") {
        void refreshSite();
      }
      if (!playbackRef.current && error instanceof ApiError && error.code === "MEDIA_UNAVAILABLE") {
        failedRef.current = true;
      }
      feedbackErrorRef.current = {
        error_code: error instanceof ApiError && error.code ? error.code : "PLAYER_ERROR",
        related_request_id: error instanceof ApiError ? error.requestId : undefined,
      };
      let msg = autoplayBlocked(error) ? "浏览器暂停了自动播放，请再次点击播放" : describeError(error);
      if (error instanceof ApiError && error.code === "RESUME_POSITION_REQUIRED") {
        msg += "。可拖动时间轴或从头播放";
      }
      updateStatus("failed", msg);
    },
    [updateStatus, refreshSite],
  );

  const runPlayback = useCallback(
    (command: (signal: AbortSignal) => Promise<void>, seekAction?: SeekAction) => {
      const lifecycle = lifecycleRef.current.signal;
      if (lifecycle.aborted) return;
      if (playbackWorkRef.current) {
        if (!seekAction) return;
        playbackWorkRef.current.abort.abort();
      }
      const abort = new AbortController();
      const signal = anySignal([lifecycle, abort.signal]);
      updateStatus(seekAction ? "seeking" : "preparing", seekAction ? "正在跳转…" : "正在准备音频…");
      setIsBusy(true);
      const done = Promise.resolve()
        .then(() => {
          checkAbort(signal);
          return command(signal);
        })
        .catch((error) => {
          if (!signal.aborted) showError(error);
        })
        .finally(() => {
          if (playbackWorkRef.current?.abort === abort) {
            playbackWorkRef.current = undefined;
            if (!lifecycle.aborted) setIsBusy(false);
          }
        });
      playbackWorkRef.current = { abort, done, seekAction };
    },
    [showError, updateStatus],
  );

  const renewBranch = useCallback(async (branch: Branch, signal: AbortSignal) => {
    const sessions = sessionsRef.current;
    if (!sessions) return;
    if (renewalRef.current?.branch !== branch) {
      renewalRef.current = { branch, key: randomUUID() };
    }
    const renewal = renewalRef.current;
    renewal.pending ??= sessions
      .renew(branch.session, renewal.key, lifecycleRef.current.signal)
      .then((session) => {
        branch.refresh(session);
        if (renewalRef.current === renewal) renewalRef.current = undefined;
      })
      .finally(() => {
        renewal.pending = undefined;
      });
    await renewal.pending;
    checkAbort(signal);
  }, []);

  const ensureActive = useCallback(
    async (branch: Branch, signal: AbortSignal): Promise<boolean> => {
      if (Date.parse(branch.session.active_until) - Date.now() > 30_000) return false;
      await renewBranch(branch, signal);
      return true;
    },
    [renewBranch],
  );

  const selectPosition = useCallback(
    async (branch: Branch, pos: Position, signal: AbortSignal): Promise<PlaybackReceipt> => {
      const sessions = sessionsRef.current!;
      await ensureActive(branch, signal);
      checkAbort(signal);
      const sessionId = branch.session.session_id;
      if (
        pendingTargetRef.current?.session !== sessionId ||
        !samePosition(pendingTargetRef.current.position, pos)
      ) {
        pendingTargetRef.current = { key: randomUUID(), position: pos, session: sessionId };
      }
      const key = pendingTargetRef.current.key;
      let description: PlaybackReceipt;
      try {
        description = await sessions.select(branch.session, pos, key, signal);
      } catch (error) {
        if (!(error instanceof ApiError) || error.code !== "SESSION_SUSPENDED") throw error;
        checkAbort(signal);
        await renewBranch(branch, signal);
        pendingTargetRef.current = { key: randomUUID(), position: pos, session: sessionId };
        description = await sessions.select(branch.session, pos, pendingTargetRef.current.key, signal);
      }
      checkAbort(signal);
      if (pendingTargetRef.current?.session === sessionId) pendingTargetRef.current = undefined;
      branch.refresh(description.session);
      return description;
    },
    [ensureActive, renewBranch],
  );

  const selectTarget = useCallback(
    async (branch: Branch, pos: Position, signal: AbortSignal): Promise<PlaybackReceipt> => {
      const previous = selectingRef.current;
      const task = (async () => {
        await previous?.catch(() => undefined);
        checkAbort(signal);
        if (branch !== branchRef.current && branchRef.current) {
          throw new DOMException("播放已切换", "AbortError");
        }
        // Finish any selection already sent before a newer seek can change the
        // server target. Cancel its retry as soon as this command is superseded.
        return retryMediaRequest(() => selectPosition(branch, pos, lifecycleRef.current.signal), signal);
      })();
      selectingRef.current = task;
      try {
        const result = await task;
        checkAbort(signal);
        return result;
      } finally {
        if (selectingRef.current === task) selectingRef.current = undefined;
      }
    },
    [selectPosition],
  );

  const playAudioElement = useCallback(async (media: MediaBinding, signal: AbortSignal) => {
    const { audio } = media;
    const deadline = anySignal([signal, timeoutSignal(10_000)]);
    checkAbort(deadline);
    let aborted = () => {};
    try {
      await Promise.race([
        audio.play(),
        new Promise<never>((_, reject) => {
          aborted = () => reject(deadline.reason);
          deadline.addEventListener("abort", aborted, { once: true });
        }),
      ]);
    } catch (error) {
      if (mediaRef.current === media && !signal.aborted) {
        // pause() dispatches asynchronously, after the command can have failed.
        // Never classify an internal timeout as a reader's pause or sync 0:00.
        const blocked = autoplayBlocked(error);
        if (blocked) intendedRef.current = false;
        failedRef.current = !blocked;
        audio.pause();
        setIsPlaying(false);
      }
      throw error;
    } finally {
      deadline.removeEventListener("abort", aborted);
    }
  }, []);

  // Forward declarations via refs for mutual recursion (apply <-> attach <-> recover)
  const applyRef = useRef<
    (receipt: PlaybackReceipt, pos: Position, seek: boolean, signal: AbortSignal) => Promise<void>
  >(async () => {});
  const recoverRef = useRef<(signal: AbortSignal) => Promise<void>>(async () => {});

  const afterPlayback = useCallback(
    async (media: MediaBinding, command: (signal: AbortSignal) => Promise<void>) => {
      const isCurrent = () =>
        !lifecycleRef.current.signal.aborted &&
        mediaRef.current === media &&
        !media.stop.signal.aborted &&
        intendedRef.current;
      while (isCurrent() && playbackWorkRef.current) {
        await playbackWorkRef.current.done;
      }
      if (isCurrent()) runPlayback(command);
    },
    [runPlayback],
  );

  const requestRecovery = useCallback(
    (media: MediaBinding) => {
      if (!failedRef.current || !intendedRef.current || attemptedRecoveryRef.current) return;
      void afterPlayback(media, async (signal) => {
        if (
          mediaRef.current === media &&
          intendedRef.current &&
          failedRef.current &&
          !attemptedRecoveryRef.current
        ) {
          await recoverRef.current(signal);
        }
      });
    },
    [afterPlayback],
  );

  const attachAudio = useCallback(
    (resource: MediaResource, track: Track, offset: number): MediaBinding => {
      cancelMedia(true);
      const audio = (elementRef.current ??= document.createElement("audio"));
      const stop = new AbortController();
      const media: MediaBinding = {
        audio,
        resource,
        endMs: resource.window_end_ms ?? track.offset_ms + track.duration_ms,
        stop,
      };
      // A mixed book may leave HLS at a track boundary. Drain the current
      // SourceBuffer before attaching the new progressive resource.
      let nextTrack: PlaybackReceipt | undefined;
      mediaRef.current = media;
      audio.preload = "auto";
      audio.defaultPlaybackRate = rateRef.current;
      audio.playbackRate = rateRef.current;
      audio.volume = volumeRef.current;

      const on = (eventName: string, cb: () => void) =>
        audio.addEventListener(
          eventName,
          () => {
            if (mediaRef.current === media && !lifecycleRef.current.signal.aborted) cb();
          },
          { signal: stop.signal },
        );

      on("timeupdate", () => {
        if (checkSleepDeadline() || checkEpisodeEnd() || checkSkipRef.current()) return;
        if (sampleAtRef.current !== undefined && performance.now() - sampleAtRef.current > 2000) {
          const pos = computePosition();
          if (branchRef.current && pos.book_ms > branchRef.current.last.book_ms) {
            attemptedRecoveryRef.current = false;
          }
          capture(pos);
        }
        if (!playbackWorkRef.current && !audio.seeking) displayPosition(computePosition());
        const branch = branchRef.current;
        if (
          !audio.paused &&
          intendedRef.current &&
          !playbackWorkRef.current &&
          !selectingRef.current &&
          branch &&
          !renewingRef.current &&
          Date.now() >= nextRenewalAttemptRef.current &&
          Date.parse(branch.session.active_until) - Date.now() <= 30_000
        ) {
          renewingRef.current = true;
          void ensureActive(branch, lifecycleRef.current.signal)
            .catch((error) => {
              nextRenewalAttemptRef.current = Date.now() + 5000;
              if (branchRef.current !== branch || lifecycleRef.current.signal.aborted) return;
              if (error instanceof ApiError && [401, 403, 404].includes(error.status)) {
                cancelPlaybackWork();
                finishSession();
                showError(error);
              }
            })
            .finally(() => {
              renewingRef.current = false;
            });
        }
      });

      on("playing", () => {
        if (audio.paused || bufferedSeekRef.current) return;
        if (stallTimerRef.current !== undefined) {
          window.clearTimeout(stallTimerRef.current);
          stallTimerRef.current = undefined;
        }
        failedRef.current = false;
        if (feedbackErrorRef.current?.error_code === "BUFFER_TIMEOUT") feedbackErrorRef.current = undefined;
        const resuming = sampleAtRef.current === undefined;
        sampleAtRef.current ??= performance.now();
        const pos = computePosition();
        if (branchRef.current && branchRef.current.last.book_ms !== pos.book_ms) {
          emitEvent("play", pos);
        } else if (branchRef.current && resuming) {
          emitEvent("play", branchRef.current.last);
        }
        setIsPlaying(true);
        updateStatus("playing", "正在播放");
      });

      on("waiting", () => {
        capture();
        sampleAtRef.current = undefined;
        if (!intendedRef.current || audio.paused) return;
        updateStatus("buffering", "正在缓冲…");
        if (stallTimerRef.current !== undefined) window.clearTimeout(stallTimerRef.current);
        stallTimerRef.current = window.setTimeout(() => {
          if (mediaRef.current !== media || audio.paused || !intendedRef.current) return;
          failedRef.current = true;
          feedbackErrorRef.current = { error_code: "BUFFER_TIMEOUT" };
          updateStatus("failed", "音频缓冲超时，可重试播放");
          requestRecovery(media);
        }, 12_000);
      });

      on("pause", () => {
        if (!audio.paused || audio.ended) return;
        if (intendedRef.current && !playbackWorkRef.current && !failedRef.current) {
          // A system media control or phone call can pause the element directly.
          intendedRef.current = false;
          pauseAudio(true);
        }
        setIsPlaying(false);
      });

      on("ended", () => {
        void afterPlayback(media, async (signal) => {
          const layout = timelineRef.current;
          if (!audio.ended || !playbackRef.current || !layout) return;
          const at = media.endMs;
          const timer = sleepRef.current;
          let end = timer?.phase === "episode" ? timer.endMs : undefined;
          if (timer?.phase === "countdown" && Date.now() >= timer.deadline) {
            if (timer.plan.finishEpisode) {
              const waiting = episodeLimit(timer.plan, layout, at - 1);
              replaceSleep(waiting);
              end = waiting.endMs;
            } else end = at;
          }
          const sleepHere = end !== undefined && at >= end;
          const order = favoriteRef.current;
          if (order && at >= favoriteChapter(order).end_ms) {
            await finishFavoriteRef.current(signal, sleepHere);
            return;
          }
          const boundary = positionAt(layout, Math.min(at, end ?? at));
          capture(boundary);
          sampleAtRef.current = undefined;
          displayPosition(boundary);
          if (branchRef.current && branchRef.current.last.book_ms !== boundary.book_ms) {
            emitEvent("play", boundary);
          }
          if (boundary.book_ms === layout.duration_ms) {
            naturalEndRef.current = !sleepHere;
            finishSession();
            updateStatus("ended", "已到书尾");
            if (sleepHere) clearSleepTimer();
          } else if (sleepHere) {
            clearSleepTimer();
            finishSession();
            displayPosition(boundary);
            updateStatus("paused", "本集结束，已暂停");
          } else if (intendedRef.current && branchRef.current) {
            // Retire the exhausted source *before* a fallible request. A retry
            // must use the confirmed boundary even if the response never arrives.
            cancelMedia(true);
            const next = positionAt(layout, chapterStart(chaptersRef.current, at, skipRef.current));
            const current = playbackRef.current;
            const following =
              nextTrack && samePosition(nextTrack.position, next)
                ? nextTrack
                : resource.kind !== "manifests" && current.state === "ready" && mediaFor(current, next)
                  ? current
                  : await selectTarget(branchRef.current, next, signal);
            await applyRef.current(following, next, next.book_ms !== at, signal);
          }
        });
      });

      on("error", () => {
        failedRef.current = true;
        feedbackErrorRef.current = { error_code: "MEDIA_ELEMENT_ERROR" };
        void refreshSite();
        updateStatus("failed", "媒体暂不可读，可重试播放");
        requestRecovery(media);
      });

      if (resource.kind === "manifests" && syncRef.current && sessionsRef.current) {
        // MSE can continue right across track boundaries just like any
        // other transcode window. Native HLS still ends at its own window.
        const layout = timelineRef.current!;
        streamHls(
          audio,
          resource,
          offset,
          favoriteRef.current
            ? favoriteChapter(favoriteRef.current).end_ms
            : resource.window_end_ms === undefined ? media.endMs : layout.duration_ms,
          syncRef.current.identity,
          stop.signal,
          {
            nextWindow: async (ms) => {
              const order = favoriteRef.current;
              if (order && ms >= favoriteChapter(order).end_ms) return null;
              const timer = sleepRef.current;
              if (timer?.phase === "episode" && timer.endMs <= ms) return null;
              // Let ended select the first audible position instead of
              // fetching an HLS window that starts inside the next intro.
              if (chapterStart(chaptersRef.current, ms, skipRef.current) !== ms) return null;
              const at = positionAt(layout, ms);
              const receipt = await selectTarget(branchRef.current!, at, stop.signal);
              const ready = await sessionsRef.current!.ready(receipt, stop.signal);
              checkAbort(stop.signal);
              const following = mediaFor(ready, at);
              if (!following) throw new Error("缺少后续播放窗口");
              if (following.kind !== "manifests") {
                nextTrack = ready;
                return null;
              }
              return following;
            },
            onAdvance: (endMs) => {
              media.endMs = endMs;
            },
            onError: (error) => {
              if (mediaRef.current !== media) return;
              failedRef.current = true;
              showError(error);
              requestRecovery(media);
            },
          },
        );
      } else if (resource.kind === "tracks" && resource.etag) {
        const source = new URL(resource.url, window.location.origin);
        source.searchParams.set("media_etag", resource.etag);
        audio.src = source.href;
      } else {
        audio.src = resource.url;
      }
      return media;
    },
    [
      afterPlayback,
      cancelMedia,
      cancelPlaybackWork,
      capture,
      checkEpisodeEnd,
      checkSleepDeadline,
      clearSleepTimer,
      computePosition,
      displayPosition,
      emitEvent,
      ensureActive,
      episodeLimit,
      finishSession,
      pauseAudio,
      replaceSleep,
      refreshSite,
      requestRecovery,
      selectTarget,
      skipRef,
      showError,
      updateStatus,
    ],
  );

  applyRef.current = async (receipt, pos, seek, signal) => {
    checkAbort(signal);
    const order = favoriteRef.current;
    if (order && (
      order.entries[order.index].track.track_id !== pos.track_id ||
      !matchesFavorite(order.entries[order.index], receipt.timeline)
    )) {
      throw new Error("音频版本已变化，请重新打开收藏列表");
    }
    playbackRef.current = receipt;
    setPlaybackMode(receipt.mode);
    applyTimeline(receipt.timeline);
    displayPosition(pos);
    // Commit a chapter's play request only after its seek is confirmed.
    // A cancelled selection must never start the old audio.
    const playFromHere = seek && playbackWorkRef.current?.seekAction === "play";
    if (playFromHere) intendedRef.current = true;
    if (seek) emitEvent("seek", pos);
    const timer = sleepRef.current;
    if (timer?.phase === "pending") {
      replaceSleep(episodeLimit(timer.plan, receipt.timeline, pos.book_ms));
    } else if (timer?.phase === "episode" && pos.book_ms >= timer.endMs) {
      clearSleepTimer();
      if (!playFromHere) intendedRef.current = false;
    }
    if (pos.book_ms === receipt.timeline.duration_ms) {
      clearSleepTimer();
      cancelMedia();
      intendedRef.current = false;
      updateStatus("ended", "已到书尾");
      return;
    }
    if (receipt.state === "preparing") {
      cancelMedia();
      updateStatus("preparing", "正在准备选中位置的音频…");
    }
    const description =
      receipt.state === "ready" ? receipt : await sessionsRef.current!.ready(receipt, signal);
    checkAbort(signal);
    playbackRef.current = description;
    const track = description.timeline.tracks.find((t) => t.track_id === pos.track_id)!;
    const resource = mediaFor(description, pos);
    if (!resource) throw new Error("选中位置缺少音频");
    const offset = (pos.book_ms - resource.time_origin_ms) / 1000;

    const inBuffer = (audio: HTMLAudioElement, at: number) => {
      for (let i = 0; i < audio.buffered.length; i++) {
        if (audio.buffered.start(i) <= at && at < audio.buffered.end(i)) return true;
      }
      return false;
    };

    const active = mediaRef.current;
    const sameResource =
      active &&
      !active.stop.signal.aborted &&
      active.resource.url === resource.url &&
      active.resource.etag === resource.etag &&
      !active.audio.error &&
      (resource.kind !== "manifests" || inBuffer(active.audio, offset));

    const media = sameResource ? active : attachAudio(resource, track, offset);
    failedRef.current = false;
    feedbackErrorRef.current = undefined;
    try {
      // At a fresh track start there is nothing to seek. Request playback in
      // the same turn as src, even if background preloading is delayed.
      if (sameResource || offset !== 0 || !intendedRef.current) {
        await seekAudio(media.audio, offset, signal);
      }
      checkAbort(signal);
      if (intendedRef.current) await playAudioElement(media, signal);
      else updateStatus("paused", "已暂停");
    } catch (error) {
      if (!signal.aborted && mediaRef.current === media && !autoplayBlocked(error)) {
        failedRef.current = true;
        requestRecovery(media);
      }
      throw error;
    }
  };

  recoverRef.current = async (signal) => {
    const branch = branchRef.current;
    const currentPlayback = playbackRef.current;
    if (!branch || !currentPlayback || !syncRef.current) return;
    attemptedRecoveryRef.current = true;
    pauseAudio(false);
    updateStatus("reconnecting", "正在重新连接…");
    const pos = branch.last;
    const res = currentPlayback.state === "ready" ? mediaFor(currentPlayback, pos) : undefined;
    if (res?.kind === "tracks") {
      await authorized(
        syncRef.current.identity,
        res.url.slice("/api/v1".length),
        "HEAD",
        undefined,
        undefined,
        signal,
      );
    }
    const description = await selectTarget(branch, pos, signal);
    checkAbort(signal);
    cancelMedia();
    await applyRef.current(description, pos, false, signal);
  };

  const openSession = useCallback(
    async (signal: AbortSignal, startPos?: Position) => {
      const currentBook = bookRef.current;
      const sync = syncRef.current;
      const sessions = sessionsRef.current;
      if (!currentBook || !sync || !sessions) return;

      const waitPrev = async (explicit: boolean) => {
        const conf = sync.waitForFinished(currentBook.item_id, signal, explicit);
        if (!conf) return;
        setStatusMessage("正在保存上一次播放进度…");
        await conf;
        checkAbort(signal);
      };

      await waitPrev(startPos !== undefined);
      checkAbort(signal);

      if (
        pendingCreationRef.current &&
        !samePosition(pendingCreationRef.current.body.start_position, startPos)
      ) {
        cancelCreation();
      }

      if (!startPos && !pendingCreationRef.current) {
        const saved = await sync.resume(currentBook.item_id);
        checkAbort(signal);
        if (saved) {
          const session = await sessions.get(saved.session, signal);
          checkAbort(signal);
          saved.refresh(session);
          if (session.state !== "closed" && !saved.historyOnly) {
            const layout = currentBook.timeline;
            const replay =
              saved.last.media_version_id === layout.media_version_id &&
              saved.last.book_ms >= layout.duration_ms;
            await skipLoad.current;
            checkAbort(signal);
            const at = replay ? 0 : saved.last.book_ms;
            const target =
              saved.last.media_version_id === layout.media_version_id
                ? chapterStart(chaptersRef.current, at, skipRef.current)
                : at;
            const description = await selectTarget(
              saved,
              target !== saved.last.book_ms ? positionAt(layout, target) : saved.last,
              signal,
            );
            checkAbort(signal);
            branchRef.current = saved;
            void saved.flush(true);
            await applyRef.current(description, description.position, target !== saved.last.book_ms, signal);
            return;
          }
          releasingRef.current = saved.finish();
          await waitPrev(false);
        }
      }

      // When the site permits a single playback session, switching books
      // must wait for the previous release, including a natural list advance.
      if (releasingRef.current) await releasingRef.current;
      checkAbort(signal);
      const command = (pendingCreationRef.current ??= sessions.creation(currentBook.item_id, startPos));
      let description: PlaybackReceipt;
      try {
        description = await sessions.create(command, signal);
      } catch (error) {
        if (!signal.aborted && error instanceof ApiError && error.status < 500 && error.status !== 429) {
          pendingCreationRef.current = undefined;
        }
        throw error;
      }
      checkAbort(signal);
      const branch = await sync.add(description.session);
      if (signal.aborted) {
        releasingRef.current = branch.finish();
        checkAbort(signal);
      }
      branchRef.current = branch;
      pendingCreationRef.current = undefined;
      // The service returns a completed book at its exact end. An implicit play
      // (including from a list) should replay it. Explicit seeks keep their target.
      let point = description.position;
      if (!startPos) {
        await skipLoad.current;
        checkAbort(signal);
        const layout = description.timeline;
        const at = point.book_ms >= layout.duration_ms ? 0 : point.book_ms;
        point = positionAt(layout, chapterStart(sections(layout), at, skipRef.current));
      }
      const moved = !samePosition(point, description.position);
      if (
        moved &&
        (description.state !== "ready" || description.mode === "transcode" || !mediaFor(description, point))
      ) {
        description = await selectTarget(branch, point, signal);
      }
      checkAbort(signal);
      await applyRef.current(description, point, moved || startPos !== undefined, signal);
    },
    [cancelCreation, selectTarget, skipLoad, skipRef],
  );

  const jumpTo = useCallback(
    async (pos: Position, signal: AbortSignal) => {
      const branch = branchRef.current;
      const layout = timelineRef.current;
      if (
        !branch ||
        !playbackRef.current ||
        layout?.media_version_id !== pos.media_version_id ||
        branch.conflict ||
        branch.historyOnly
      ) {
        // A sleep stop at a track boundary releases the session. Seeking
        // afterwards must preserve pause just as an in-session seek does.
        const resume = intendedRef.current;
        finishSession();
        intendedRef.current = resume;
        await openSession(signal, pos);
        return;
      }
      pauseAudio(false);
      updateStatus("seeking", "正在跳转…");
      const active = mediaRef.current;
      if (active?.resource.kind === "manifests") active.stop.abort();

      let prepared: { audio: HTMLAudioElement; previousTime: number } | undefined;
      const audio = mediaRef.current?.audio;
      if (
        audio &&
        active?.resource.kind !== "manifests" &&
        active?.resource.track_id === pos.track_id &&
        !audio.error &&
        audio.paused &&
        pos.book_ms !== layout.duration_ms &&
        Date.parse(branch.session.active_until) - Date.now() > 30_000
      ) {
        const t = (pos.book_ms - active.resource.time_origin_ms) / 1000;
        for (let i = 0; i < audio.buffered.length; i++) {
          if (audio.buffered.start(i) <= t && t < audio.buffered.end(i)) {
            prepared = { audio, previousTime: audio.currentTime };
            audio.currentTime = t;
            bufferedSeekRef.current = prepared;
            break;
          }
        }
      }

      let description: PlaybackReceipt;
      try {
        description = await selectTarget(branch, pos, signal);
      } catch (error) {
        if (prepared && bufferedSeekRef.current === prepared) {
          bufferedSeekRef.current = undefined;
          if (!signal.aborted) prepared.audio.currentTime = prepared.previousTime;
        }
        throw error;
      }
      checkAbort(signal);
      bufferedSeekRef.current = undefined;
      await applyRef.current(description, description.position, true, signal);
    },
    [finishSession, openSession, pauseAudio, selectTarget, updateStatus],
  );

  const startPlayback = useCallback(
    async (signal: AbortSignal) => {
      if (branchRef.current?.historyOnly) {
        finishSession();
        intendedRef.current = true;
      }
      if (!playbackRef.current) {
        const order = favoriteRef.current;
        const at = order && timelineRef.current && cursorRef.current
          ? positionAt(timelineRef.current, favoritePosition(order, cursorRef.current.book_ms))
          : undefined;
        await openSession(signal, at);
        return;
      }
      const media = mediaRef.current;
      if (!media || media.stop.signal.aborted || media.audio.ended || failedRef.current) {
        await recoverRef.current(signal);
        return;
      }
      if (branchRef.current && (await ensureActive(branchRef.current, signal))) {
        const pos = cursorRef.current!;
        await applyRef.current(await selectTarget(branchRef.current, pos, signal), pos, false, signal);
        return;
      }
      checkAbort(signal);
      if (cursorRef.current?.book_ms === timelineRef.current?.duration_ms) return;
      await playAudioElement(media, signal);
    },
    [ensureActive, finishSession, openSession, playAudioElement, selectTarget],
  );

  // The native timeupdate listener is installed once per source. Always use
  // the latest settings and stop before selecting media beyond a sleep limit.
  checkSkipRef.current = () => {
    const rule = skipRef.current;
    const layout = timelineRef.current;
    const cursor = cursorRef.current;
    const audio = mediaRef.current?.audio;
    if (
      !rule ||
      (!rule.intro_seconds && !rule.outro_seconds) ||
      !layout ||
      !cursor ||
      !audio ||
      audio.paused ||
      audio.ended ||
      audio.seeking ||
      !intendedRef.current ||
      playbackWorkRef.current ||
      failedRef.current
    )
      return false;
    const jump = crossedSkip(chaptersRef.current, cursor.book_ms, computePosition().book_ms, rule);
    if (!jump) return false;
    const timer = sleepRef.current;
    const sleepHere = timer?.phase === "episode" && timer.endMs <= jump.target;
    if (favoriteRef.current && jump.boundary >= favoriteChapter(favoriteRef.current).end_ms) {
      runPlayback((signal) => finishFavoriteRef.current(signal, sleepHere));
    } else if (sleepHere || jump.target >= layout.duration_ms) {
      const at = positionAt(layout, sleepHere ? timer.endMs : layout.duration_ms);
      pauseAudio(false);
      cancelMedia();
      emitEvent("seek", at);
      finishSession();
      displayPosition(at);
      naturalEndRef.current = !sleepHere;
      if (sleepHere) clearSleepTimer();
      if (at.book_ms === layout.duration_ms) updateStatus("ended", "已到书尾");
      else updateStatus("paused", "本集结束，已暂停");
    } else {
      runPlayback((signal) => jumpTo(positionAt(layout, jump.target), signal));
    }
    return true;
  };

  // Sync engine lifecycle tied to current identity
  useEffect(() => {
    if (!identity) {
      favoriteStart.current?.abort();
      favoriteRef.current = null;
      favoriteBook.current = null;
      favoriteResume.current = null;
      setFavorites(null);
      setSequence(null);
      clearSleepTimer();
      cancelPlaybackWork();
      capture();
      cancelMedia();
      syncRef.current?.dispose();
      syncRef.current = null;
      sessionsRef.current = null;
      branchRef.current = undefined;
      playbackRef.current = undefined;
      bookRef.current = null;
      setBook(null);
      setExpanded(false);
      setSyncMessage("");
      setConflict(null);
      setConflictStatus("");
      return;
    }

    const sync = new Sync(identity, (itemId, message) => {
      if (!itemId) {
        notify(message, "error");
        return;
      }
      if (itemId === bookRef.current?.item_id) {
        setSyncMessage(message);
        if (
          (branchRef.current?.historyOnly || branchRef.current?.conflict) &&
          mediaRef.current &&
          !mediaRef.current.audio.paused
        ) {
          intendedRef.current = false;
          pauseAudio(false);
          updateStatus("paused", "已暂停，续播位置需要确认");
        }
      }
    }, () => syncLimit.current);
    syncRef.current = sync;
    sessionsRef.current = new Sessions(identity);

    const onPageHide = () => {
      favoriteStart.current?.abort();
      // A hard navigation may drop the document permanently. Finish the
      // branch now. A restored page can start another session at its last point.
      naturalEndRef.current = false;
      clearSleepTimer();
      cancelPlaybackWork();
      finishSession();
      if (bookRef.current) updateStatus("paused", "已暂停");
    };
    const onOnline = () => {
      attemptedRecoveryRef.current = false;
      if (mediaRef.current) requestRecovery(mediaRef.current);
      else if (intendedRef.current && branchRef.current && playbackRef.current && !playbackWorkRef.current) {
        runPlayback(recoverRef.current);
      }
    };
    window.addEventListener("pagehide", onPageHide);
    window.addEventListener("online", onOnline);

    return () => {
      favoriteStart.current?.abort();
      window.removeEventListener("pagehide", onPageHide);
      window.removeEventListener("online", onOnline);
      clearSleepTimer();
      cancelPlaybackWork();
      capture();
      cancelMedia();
      lifecycleRef.current.abort();
      sync.dispose();
    };
  }, [identity]);

  const togglePlay = useCallback(() => {
    if (favoriteRef.current && favoriteResume.current !== null) {
      selectFavoriteRef.current(favoriteResume.current);
      return;
    }
    naturalEndRef.current = false;
    runPlayback(async (signal) => {
      if (!failedRef.current && mediaRef.current && !mediaRef.current.audio.paused) {
        intendedRef.current = false;
        pauseAudio(true);
      } else {
        intendedRef.current = true;
        const layout = timelineRef.current;
        if (layout && cursorRef.current?.book_ms === layout.duration_ms) {
          await jumpTo(positionAt(layout, chapterStart(chaptersRef.current, 0, skipRef.current)), signal);
        } else {
          await startPlayback(signal);
        }
      }
    });
  }, [jumpTo, pauseAudio, runPlayback, startPlayback, skipRef]);

  const seekTo = useCallback(
    (point: PlaybackPoint, action: SeekAction = "preserve") => {
      const layout = timelineRef.current;
      if (!layout) return;
      naturalEndRef.current = false;
      favoriteResume.current = null;
      runPlayback(async (signal) => {
        if (typeof point !== "number") await skipLoad.current;
        checkAbort(signal);
        const ms =
          typeof point === "number"
            ? point
            : chapterStart(chaptersRef.current, point.chapter, skipRef.current);
        const order = favoriteRef.current;
        await jumpTo(positionAt(layout, order ? favoritePosition(order, ms) : ms), signal);
      }, action);
    },
    [jumpTo, runPlayback, skipLoad, skipRef],
  );

  const playBook = useCallback(
    (
      detail: BookDetail,
      start?: PlaybackPoint,
      list?: ListeningList,
      autoAdvance = false,
      order: FavoriteOrder | null = list?.order ?? null,
    ) => {
      const reason = playbackBlock(detail, site);
      if (!identity || reason || !detail.timeline?.tracks?.length) {
        if (reason) notify(reason, "error");
        return;
      }
      naturalEndRef.current = false;
      if ((!order || list) && !autoAdvance) favoriteStart.current?.abort();
      if (order?.list) start = { chapter: favoriteChapter(order).start_ms };
      const changed =
        !!favoriteRef.current !== !!order ||
        bookRef.current?.item_id !== detail.item_id ||
        timelineRef.current?.media_version_id !== detail.timeline.media_version_id;
      if (changed || list || order) setSequence(list ?? null);
      favoriteRef.current = order;
      favoriteBook.current = order ? detail : null;
      favoriteResume.current = null;
      setFavorites(order);
      const timer = sleepRef.current;
      if (order && timer?.phase === "episode" && timer.favoriteStop !== undefined && autoAdvance) {
        if (order.index > timer.favoriteStop) clearSleepTimer();
        else replaceSleep({
          ...timer,
          endMs: order.index === timer.favoriteStop ? favoriteChapter(order).end_ms : Infinity,
        });
      } else if (order && !autoAdvance) clearSleepTimer();
      if (order) chaptersRef.current = [favoriteChapter(order)];
      else if (changed && timelineRef.current === detail.timeline) chaptersRef.current = sections(detail.timeline);
      if (changed) {
        cancelPlaybackWork();
        finishSession();
        if (!autoAdvance || (!order && sleepRef.current?.phase !== "countdown")) clearSleepTimer();
        lifecycleRef.current.abort();
        lifecycleRef.current = new AbortController();
        loadSkipSettings(detail.item_id, lifecycleRef.current.signal);

        const active: ActivePlayerBook = {
          item_id: detail.item_id,
          title: detail.title,
          coverUrl: detail.cover?.url ?? null,
          authorLine: detail.authors.map((a) => a.name).join("、") || "有声书",
          timeline: detail.timeline,
        };
        bookRef.current = active;
        setBook(active);
        applyTimeline(detail.timeline);
        displayPosition(positionAt(detail.timeline, order ? favoriteChapter(order).start_ms : 0));
        setSyncMessage("");
        setConflict(null);
        setConflictStatus("");
        updateStatus("idle", "未开始");

        setPlaybackMode(null);
      }
      if (start !== undefined) {
        if (order && !changed) {
          pauseAudio(false);
          cancelMedia();
          displayPosition(positionAt(detail.timeline, favoriteChapter(order).start_ms));
        }
        seekTo(start, "play");
      } else if (!playbackWorkRef.current && (!mediaRef.current || mediaRef.current.audio.paused)) {
        // Session creation already resolves server progress and local pending
        // changes. A second progress fetch races this authoritative position.
        togglePlay();
      }
    },
    [
      applyTimeline,
      cancelMedia,
      pauseAudio,
      replaceSleep,
      cancelPlaybackWork,
      clearSleepTimer,
      displayPosition,
      finishSession,
      identity,
      loadSkipSettings,
      notify,
      seekTo,
      site,
      togglePlay,
      updateStatus,
    ],
  );

  // Recheck membership before switching, including changes from another
  // device. Keep a single album's detail in memory for long serials.
  const openFavorite = useCallback(
    async (order: FavoriteOrder, direction: 1 | -1, signal: AbortSignal, initial = false, exact = false) => {
      if (order.list) {
        const result = await accountRequest<Collections>(
          "/me/collections?include_tracks=true&preview=true&collection_id=" + order.list.id,
          "GET", undefined, undefined, signal,
        );
        checkAbort(signal);
        const list = result.items.find((l) => l.collection_id === order.list?.id);
        const row = list?.items.find((entry) => entryKey(entry) === order.list?.keys[order.index]);
        if (!list || !isNamedList(list) || !row?.track) return false;
        const detail = await accountRequest<BookDetail>("/items/" + row.item_id, "GET", undefined, undefined, signal);
        checkAbort(signal);
        if (!checkSleepDeadline()) playBook(detail, undefined, listPlayback(list, row, detail), true);
        return true;
      }
      const target = await resolveFavorite(
        accountRequest, signal, site, order, direction, initial ? null : favoriteBook.current, exact,
      );
      checkAbort(signal);
      if (!target) return false;
      if (!initial && checkSleepDeadline()) return true;
      playBook(target.detail, { chapter: favoriteChapter(target.order).start_ms }, undefined, !initial, target.order);
      return true;
    },
    [accountRequest, checkSleepDeadline, playBook, site],
  );

  const playFavorites = useCallback(
    async (signal: AbortSignal, albumId?: string, trackId?: string) => {
      favoriteStart.current?.abort();
      const controller = new AbortController();
      favoriteStart.current = controller;
      const pending = anySignal([signal, controller.signal]);
      try {
        const order = await loadFavoriteOrder(accountRequest, pending, albumId, trackId);
        if (!await openFavorite(order, 1, pending, true, !!trackId)) {
          throw new Error("收藏已变化或暂不可播放，请刷新列表");
        }
        setExpanded(true);
      } finally {
        if (favoriteStart.current === controller) favoriteStart.current = null;
      }
    },
    [accountRequest, openFavorite],
  );

  const selectFavorite = useCallback((index: number) => {
    const order = favoriteRef.current;
    if (!order || index < 0 || index >= order.entries.length) return;
    runPlayback(async (signal) => {
      pauseAudio(true);
      intendedRef.current = false;
      if (!await openFavorite({ ...order, index }, index < order.index ? -1 : 1, signal)) {
        const message = order.list ? "书单已变化，请重新打开" : "没有可播放的收藏音频";
        updateStatus("paused", message);
        notify(message, "info");
      }
    }, "play");
  }, [notify, openFavorite, pauseAudio, runPlayback, updateStatus]);
  selectFavoriteRef.current = selectFavorite;

  finishFavoriteRef.current = async (signal, sleepHere) => {
    const order = favoriteRef.current;
    const layout = timelineRef.current;
    if (!order || !layout) return;
    // Cut the actual listening interval before any skipped outro. Do not
    // record a pause at the next (possibly unstarred) track's start.
    const last = positionAt(layout, favoriteChapter(order).end_ms - 1);
    capture();
    sampleAtRef.current = undefined;
    intendedRef.current = false;
    cancelMedia();
    emitEvent("pause", last);
    displayPosition(last);
    const next = order.index + 1;
    favoriteResume.current = next < order.entries.length ? next : 0;
    if (sleepHere) {
      finishSession();
      clearSleepTimer();
      updateStatus("paused", "本集结束，已暂停");
      return;
    }
    if (order.list) {
      // The sequence effect re-reads the list and can move on to an entire
      // book. Stopping continuous playback leaves the current track bounded.
      favoriteResume.current = order.index;
      naturalEndRef.current = true;
      finishSession();
      updateStatus("ended", "本集已播完");
      return;
    }
    if (next < order.entries.length) {
      updateStatus("preparing", "正在切换收藏音频…");
      if (await openFavorite({ ...order, index: next }, 1, signal)) return;
    }
    favoriteResume.current = 0;
    finishSession();
    clearSleepTimer();
    updateStatus("ended", "收藏音频已播完");
  };

  const endSequence = useCallback(() => setSequence(null), []);

  useEffect(() => {
    if (state !== "ended") return;
    if (!naturalEndRef.current || !book || !sequence) {
      clearSleepTimer();
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    // Re-read the list when a book actually ends. Never remove an entry, and
    // never start a different book because the user dragged to the end.
    void (async () => {
      const result = await accountRequest<Collections>(
        "/me/collections?include_tracks=true&preview=true&collection_id=" + sequence.id,
        "GET",
        undefined,
        undefined,
        signal,
      );
      const list = result.items.find((row) => row.collection_id === sequence.id);
      const next = list && isNamedList(list) && nextPlayable(list.items, sequence.key);
      if (signal.aborted || !naturalEndRef.current) return;
      if (!next) {
        endSequence();
        return;
      }
      const detail = await accountRequest<BookDetail>(
        "/items/" + next.item_id,
        "GET",
        undefined,
        undefined,
        signal,
      );
      if (signal.aborted || !naturalEndRef.current || bookRef.current !== book) return;
      const reason = playbackBlock(detail, site);
      if (reason) throw new Error(reason);
      if (!checkSleepDeadline())
        playBook(detail, undefined, listPlayback(list, next, detail), true);
    })().catch((error) => {
      if (signal.aborted) return;
      notify("连播已停止。" + describeError(error), "error");
      endSequence();
    });
    return () => controller.abort();
  }, [
    accountRequest,
    book,
    checkSleepDeadline,
    clearSleepTimer,
    endSequence,
    notify,
    playBook,
    sequence,
    site,
    state,
  ]);

  const stop = useCallback(() => {
    favoriteStart.current?.abort();
    favoriteRef.current = null;
    favoriteBook.current = null;
    favoriteResume.current = null;
    setFavorites(null);
    naturalEndRef.current = false;
    lifecycleRef.current.abort();
    setSequence(null);
    cancelPlaybackWork();
    finishSession();
    clearSleepTimer();
    updateStatus("idle", "已结束播放");
    bookRef.current = null;
    setBook(null);
    setExpanded(false);
  }, [cancelPlaybackWork, clearSleepTimer, finishSession, updateStatus]);

  useEffect(() => {
    if (!isPlaying) return;
    // A long, already-buffered track need not make another media request.
    const timer = window.setInterval(() => {
      if (navigator.onLine) void refreshSite();
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [isPlaying, refreshSite]);

  useEffect(() => {
    if (!bookRef.current || !site) return;
    if (!site.web_playback) {
      stop();
      notify(site.media_notice?.message || "站点已暂停网页播放", "info");
    } else if (site.maintenance && sequence) {
      // Maintenance blocks new sessions. Let an admitted session finish.
      endSequence();
      notify("站点维护中，本书结束后暂停连播", "info");
    }
  }, [site, sequence, endSequence, stop, notify]);

  const skip = useCallback(
    (deltaMs: number) => {
      const layout = timelineRef.current;
      const current = cursorRef.current;
      if (!layout || !current) return;
      seekTo(current.book_ms + deltaMs);
    },
    [seekTo],
  );

  const setRate = useCallback(
    (nextRate: number) => {
      if (
        !Number.isFinite(nextRate) ||
        nextRate < minRate ||
        nextRate > maxRate ||
        rateRef.current === nextRate
      )
        return;
      capture();
      rateRef.current = nextRate;
      try {
        localStorage.setItem(preferenceKey, String(nextRate));
      } catch {
        /* Optional. */
      }
      setRateState(nextRate);
      if (mediaRef.current) {
        mediaRef.current.audio.defaultPlaybackRate = nextRate;
        mediaRef.current.audio.playbackRate = nextRate;
      }
    },
    [capture, preferenceKey],
  );

  const setVolume = useCallback((next: number) => {
    if (next < 0 || next > 1 || !Number.isFinite(next)) return;
    volumeRef.current = next;
    setVolumeState(next);
    if (mediaRef.current) mediaRef.current.audio.volume = next;
  }, []);

  const rememberSleep = useCallback(
    (plan: SleepPlan) => {
      setLastSleep(plan);
      try {
        localStorage.setItem(sleepKey, JSON.stringify(plan));
      } catch {
        // Retain the choice for this session even if storage is unavailable.
      }
    },
    [sleepKey],
  );

  const startSleep = useCallback(
    (plan: SleepPlan) => {
      const layout = timelineRef.current;
      const current = cursorRef.current;
      if (!layout || !current || current.book_ms >= layout.duration_ms) return;
      if (plan.mode === "time" && !validMinutes(plan.minutes)) return;
      let timer: SleepTimer;
      if (plan.mode === "time") {
        timer = { phase: "countdown", plan, deadline: Date.now() + plan.minutes * 60_000 };
      } else if (playbackWorkRef.current && (!playbackRef.current || pendingTargetRef.current)) {
        // Until the initial session or seek resolves, the displayed cursor
        // can still be a placeholder for a different episode.
        timer = { phase: "pending", plan };
      } else {
        const at = mediaRef.current && !mediaRef.current.audio.paused ? computePosition() : current;
        timer = episodeLimit(plan, layout, at.book_ms);
      }
      rememberSleep(plan);
      replaceSleep(timer);
      return timer;
    },
    [computePosition, episodeLimit, rememberSleep, replaceSleep],
  );

  const setFinishEpisode = useCallback(
    (enabled: boolean) => {
      const timer = sleepRef.current;
      if (timer?.plan.mode !== "time") return;
      const plan = { ...timer.plan, finishEpisode: enabled };
      rememberSleep(plan);
      if (timer.phase === "countdown") replaceSleep({ ...timer, plan });
      else if (!enabled) pauseForSleep();
    },
    [pauseForSleep, rememberSleep, replaceSleep],
  );

  const checkConflicts = useCallback(async () => {
    if (!identity || !bookRef.current) return;
    setConflictStatus("正在检查续播冲突…");
    try {
      const page = await authorized<Page<SyncConflict>>(
        identity,
        `/sync/conflicts?state=pending&limit=1&item_id=${bookRef.current.item_id}`,
        "GET",
        undefined,
        undefined,
        lifecycleRef.current.signal,
      );
      const [first] = page.items;
      setConflict(first ?? null);
      setConflictStatus(first ? "检测到续播位置冲突，请选择要保留的进度" : "暂无待处理的续播冲突");
    } catch (error) {
      if (error instanceof DOMException && error.name === "AbortError") return;
      setConflictStatus(describeError(error));
    }
  }, [identity]);

  const resolveConflict = useCallback(
    async (record: SyncConflict, selection: ProgressChoice, key: string) => {
      if (!record.current_media_version_id) throw new Error("此书暂时没有可用版本");
      const active = bookRef.current;
      const result = await accountRequest<{ progress: SyncConflict["current"] }>(
        "/sync/conflicts/" + record.conflict_id + "/resolve",
        "POST",
        {
          expected_revision: record.current.revision,
          expected_media_version_id: record.current_media_version_id,
          ...selection,
        },
        key,
      );
      // Resolving a different book must never interrupt the current audio.
      if (active && bookRef.current === active && active.item_id === record.item_id) {
        cancelPlaybackWork();
        finishSession();
        const pos = result.progress.position;
        const layout = timelineRef.current;
        if (layout && (!pos || layout.media_version_id === pos.media_version_id)) {
          displayPosition(pos ?? positionAt(layout, 0));
        }
        setConflict(null);
        setConflictStatus("");
        setSyncMessage("冲突已解决");
        updateStatus("paused", "已保存续播选择，可继续播放");
      }
      window.dispatchEvent(new CustomEvent("audnext:progress-resolved", { detail: record.item_id }));
      notify("续播位置已保存", "success");
    },
    [accountRequest, cancelPlaybackWork, displayPosition, finishSession, notify, updateStatus],
  );

  const reportPlaybackFeedback = useCallback(() => {
    const active = bookRef.current;
    const layout = timelineRef.current;
    if (!active || !layout) return;
    openFeedback({
      source: "player",
      item_id: active.item_id,
      media_version_id: layout.media_version_id,
      title: active.title,
      ...feedbackErrorRef.current,
    });
  }, [openFeedback]);

  const flushBeforeLogout = useCallback(async (): Promise<boolean> => {
    cancelPlaybackWork();
    const branch = branchRef.current;
    finishSession();
    if (branch) {
      await Promise.race([branch.flush(true), new Promise((r) => window.setTimeout(r, 3500))]);
    }
    return !(syncRef.current?.hasUnconfirmedProgress() ?? false);
  }, [cancelPlaybackWork, finishSession]);

  const chapterList = useMemo(
    () => favorites ? [favoriteChapter(favorites)] : timeline ? sections(timeline) : [],
    [favorites, timeline],
  );
  const value = useMemo<PlayerContextValue>(
    () => ({
      book,
      state,
      playbackMode,
      statusMessage,
      syncMessage,
      position,
      durationMs: timeline?.duration_ms ?? 0,
      chapters: chapterList,
      chapterProgress: chapterProgressAt(chapterList, position?.book_ms ?? 0, timeline?.duration_ms ?? 0),
      isPlaying,
      isBusy,
      rate,
      volume,
      setVolume,
      sequence,
      favorites,
      playFavorites,
      selectFavorite,
      endSequence,
      sleep,
      lastSleep,
      setFinishEpisode,
      conflict,
      conflictStatus,
      expanded,
      setExpanded,
      playBook,
      togglePlay,
      stop,
      seekTo,
      skip,
      skipSettings,
      acceptSkipSettings,
      setRate,
      startSleep,
      cancelSleep: clearSleepTimer,
      checkConflicts,
      resolveConflict,
      reportPlaybackFeedback,
      flushBeforeLogout,
    }),
    [
      book,
      state,
      playbackMode,
      statusMessage,
      syncMessage,
      position,
      timeline,
      chapterList,
      isPlaying,
      isBusy,
      rate,
      volume,
      setVolume,
      sequence,
      favorites,
      playFavorites,
      selectFavorite,
      endSequence,
      sleep,
      lastSleep,
      setFinishEpisode,
      conflict,
      conflictStatus,
      expanded,
      playBook,
      togglePlay,
      stop,
      seekTo,
      skip,
      skipSettings,
      acceptSkipSettings,
      setRate,
      startSleep,
      clearSleepTimer,
      checkConflicts,
      resolveConflict,
      reportPlaybackFeedback,
      flushBeforeLogout,
    ],
  );

  const controls = useMemo<PlayerControls>(
    () => ({
      book,
      playBook,
      playFavorites,
      setExpanded,
      flushBeforeLogout,
    }),
    [book, playBook, playFavorites, flushBeforeLogout],
  );
  return (
    <PlayerControlsContext.Provider value={controls}>
      <PlayerContext.Provider value={value}>{children}</PlayerContext.Provider>
    </PlayerControlsContext.Provider>
  );
}

export function usePlayer(): PlayerContextValue {
  const ctx = useContext(PlayerContext);
  if (!ctx) throw new Error("usePlayer must be used within PlayerProvider");
  return ctx;
}
