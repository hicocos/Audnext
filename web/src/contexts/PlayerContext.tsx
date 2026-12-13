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
import { nextPlayable, type Collections } from "@/lib/collections";
import { streamHls } from "@/lib/hls";
import {
  mediaFor,
  Sessions,
  type MediaResource,
  type PlaybackReceipt,
  type SessionCreation,
} from "@/lib/session";
import { positionAt } from "@/lib/position";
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

export interface ListeningList {
  id: string;
  name: string;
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
  isPlaying: boolean;
  isBusy: boolean;
  rate: number;
  volume: number;
  setVolume: (volume: number) => void;
  sequence: ListeningList | null;
  endSequence: () => void;
  sleepDeadline: number | null;
  sleepAtChapter: () => void;
  sleepLabel: string;
  sleepArmed: boolean;
  conflict: SyncConflict | null;
  conflictStatus: string;
  expanded: boolean;
  setExpanded: (v: boolean) => void;
  playBook: (detail: BookDetail, startMs?: number, sequence?: ListeningList) => void;
  togglePlay: () => void;
  stop: () => void;
  seekTo: (ms: number) => void;
  skip: (deltaMs: number) => void;
  setRate: (rate: number) => void;
  startSleep: (minutes: number) => void;
  cancelSleep: () => void;
  checkConflicts: () => Promise<void>;
  resolveConflict: (record: SyncConflict, selection: ProgressChoice, key: string) => Promise<void>;
  reportPlaybackFeedback: () => void;
  flushBeforeLogout: () => Promise<boolean>;
}

const PlayerContext = createContext<PlayerContextValue | null>(null);

// List rows, security settings and replay buttons do not need timeupdate events.
type PlayerControls = Pick<PlayerContextValue, "book" | "playBook" | "setExpanded" | "flushBeforeLogout">;
const PlayerControlsContext = createContext<PlayerControls | null>(null);

export function usePlayerControls(): PlayerControls {
  const controls = useContext(PlayerControlsContext);
  if (!controls) throw new Error("usePlayerControls must be used within PlayerProvider");
  return controls;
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
  const { identity, openFeedback, accountRequest, site, profile } = useApp();
  const syncLimit = useRef(profile?.limits?.sync_batch);
  useEffect(() => {
    syncLimit.current = profile?.limits?.sync_batch;
  }, [profile?.limits?.sync_batch]);
  const { notify } = useToast();

  const [book, setBook] = useState<ActivePlayerBook | null>(null);
  const [state, setState] = useState<PlayerLifecycleState>("idle");
  const [playbackMode, setPlaybackMode] = useState<"direct" | "remux" | "transcode" | null>(null);
  const [statusMessage, setStatusMessage] = useState("未开始");
  const [syncMessage, setSyncMessage] = useState("");
  const [position, setPosition] = useState<Position | null>(null);
  const [timeline, setTimeline] = useState<Timeline | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const preferenceKey = "audnext:rate:" + identity?.user_id;
  const [rate, setRateState] = useState(() => {
    const saved = Number(localStorage.getItem(preferenceKey));
    return saved >= 0.5 && saved <= 3 ? saved : 1;
  });
  const [volume, setVolumeState] = useState(1);
  const [sequence, setSequence] = useState<ListeningList | null>(null);
  const [sleepDeadline, setSleepDeadline] = useState<number | null>(null);
  const [sleepLabel, setSleepLabel] = useState("");
  const [sleepArmed, setSleepArmed] = useState(false);
  const [conflict, setConflict] = useState<SyncConflict | null>(null);
  const [conflictStatus, setConflictStatus] = useState("");
  const [expanded, setExpanded] = useState(false);

  // Imperative playback engine refs (mirrors all invariants from original player.ts)
  const syncRef = useRef<Sync | null>(null);
  const sessionsRef = useRef<Sessions | null>(null);
  const bookRef = useRef<ActivePlayerBook | null>(null);
  const timelineRef = useRef<Timeline | null>(null);
  const cursorRef = useRef<Position | null>(null);
  const playbackRef = useRef<PlaybackReceipt | undefined>(undefined);
  const resourceRef = useRef<MediaResource | undefined>(undefined);
  const trackRef = useRef<Track | undefined>(undefined);
  const audioRef = useRef<HTMLAudioElement | undefined>(undefined);
  const branchRef = useRef<Branch | undefined>(undefined);
  const releasingRef = useRef<Promise<void> | undefined>(undefined);
  const mediaStopRef = useRef<AbortController | undefined>(undefined);
  const lifecycleRef = useRef<AbortController>(new AbortController());
  const playbackWorkRef = useRef<{ abort: AbortController; done: Promise<void> } | undefined>(undefined);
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
  const sleepBoundaryRef = useRef<number | null>(null);
  const naturalEndRef = useRef(false);
  const stallTimerRef = useRef<number | undefined>(undefined);
  const sleepTimerRef = useRef<number | undefined>(undefined);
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
    timelineRef.current = layout;
    setTimeline(layout);
  }, []);

  const clearSleepTimer = useCallback(() => {
    if (sleepTimerRef.current !== undefined) {
      window.clearTimeout(sleepTimerRef.current);
      sleepTimerRef.current = undefined;
    }
    sleepBoundaryRef.current = null;
    setSleepDeadline(null);
    setSleepLabel("");
    setSleepArmed(false);
  }, []);

  const computePosition = useCallback((): Position => {
    const audio = audioRef.current;
    const track = trackRef.current;
    const resource = resourceRef.current;
    const layout = timelineRef.current;
    if (!audio || !track || !resource || !layout) {
      return cursorRef.current!;
    }
    const limit = track.offset_ms + track.duration_ms;
    return positionAt(layout, Math.min(limit - 1, resource.time_origin_ms + audio.currentTime * 1000));
  }, []);

  const emitEvent = useCallback((action: SyncAction, pos: Position, elapsed?: number) => {
    try {
      const branch = branchRef.current;
      if (!branch || branch.historyOnly) return;
      branch.add(action, pos, elapsed);
      void branch.flush();
    } catch (error) {
      audioRef.current?.pause();
      setIsPlaying(false);
      sampleAtRef.current = undefined;
      intendedRef.current = false;
      setStatusMessage(error instanceof Error ? describeError(error) : "浏览器无法保存播放进度");
    }
  }, []);

  const capture = useCallback(
    (pos?: Position) => {
      const audio = audioRef.current;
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

  const cancelMedia = useCallback(() => {
    const old = audioRef.current;
    audioRef.current = undefined;
    trackRef.current = undefined;
    resourceRef.current = undefined;
    mediaStopRef.current?.abort();
    mediaStopRef.current = undefined;
    if (stallTimerRef.current !== undefined) {
      window.clearTimeout(stallTimerRef.current);
      stallTimerRef.current = undefined;
    }
    bufferedSeekRef.current = undefined;
    setIsPlaying(false);
    if (!old) return;
    old.pause();
    old.removeAttribute("src");
    old.load();
    old.remove();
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
    (record: boolean) => {
      const audio = audioRef.current;
      if (!audio) return;
      capture();
      sampleAtRef.current = undefined;
      audio.pause();
      setIsPlaying(false);
      const pos = computePosition();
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
      const audio = audioRef.current;
      if (audio && audio.played.length > 0 && cursorRef.current?.book_ms !== layout.duration_ms) {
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

  const showError = useCallback(
    (error: unknown) => {
      if (!playbackRef.current && error instanceof ApiError && error.code === "MEDIA_UNAVAILABLE") {
        failedRef.current = true;
      }
      feedbackErrorRef.current = {
        error_code: error instanceof ApiError && error.code ? error.code : "PLAYER_ERROR",
        related_request_id: error instanceof ApiError ? error.requestId : undefined,
      };
      let msg =
        error instanceof DOMException && error.name === "NotAllowedError"
          ? "浏览器暂停了自动播放，请再次点击播放"
          : describeError(error);
      if (error instanceof ApiError && error.code === "RESUME_POSITION_REQUIRED") {
        msg += "。可拖动时间轴或从头播放";
      }
      updateStatus("failed", msg);
    },
    [updateStatus],
  );

  const runPlayback = useCallback(
    (command: (signal: AbortSignal) => Promise<void>, seek = false) => {
      const lifecycle = lifecycleRef.current.signal;
      if (lifecycle.aborted) return;
      if (playbackWorkRef.current) {
        if (!seek) return;
        playbackWorkRef.current.abort.abort();
      }
      const abort = new AbortController();
      const signal = anySignal([lifecycle, abort.signal]);
      updateStatus(seek ? "seeking" : "preparing", seek ? "正在跳转…" : "正在准备音频…");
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
      playbackWorkRef.current = { abort, done };
    },
    [showError, updateStatus],
  );

  const renewBranch = useCallback(async (branch: Branch, signal: AbortSignal) => {
    const sessions = sessionsRef.current;
    if (!sessions) return;
    if (renewalRef.current?.branch !== branch) {
      renewalRef.current = { branch, key: crypto.randomUUID() };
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
        pendingTargetRef.current = { key: crypto.randomUUID(), position: pos, session: sessionId };
      }
      const key = pendingTargetRef.current.key;
      let description: PlaybackReceipt;
      try {
        description = await sessions.select(branch.session, pos, key, signal);
      } catch (error) {
        if (!(error instanceof ApiError) || error.code !== "SESSION_SUSPENDED") throw error;
        checkAbort(signal);
        await renewBranch(branch, signal);
        pendingTargetRef.current = { key: crypto.randomUUID(), position: pos, session: sessionId };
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
        return selectPosition(branch, pos, lifecycleRef.current.signal);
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

  const playAudioElement = useCallback(async (audio: HTMLAudioElement, signal: AbortSignal) => {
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
      if (audioRef.current === audio && !signal.aborted) audio.pause();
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
    async (audio: HTMLAudioElement, command: (signal: AbortSignal) => Promise<void>) => {
      const isCurrent = () =>
        !lifecycleRef.current.signal.aborted && audioRef.current === audio && intendedRef.current;
      while (isCurrent() && playbackWorkRef.current) {
        await playbackWorkRef.current.done;
      }
      if (isCurrent()) runPlayback(command);
    },
    [runPlayback],
  );

  const requestRecovery = useCallback(
    (audio: HTMLAudioElement) => {
      if (!failedRef.current || !intendedRef.current || attemptedRecoveryRef.current) return;
      void afterPlayback(audio, async (signal) => {
        if (
          audioRef.current === audio &&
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
    (resource: MediaResource, track: Track, offset: number): HTMLAudioElement => {
      cancelMedia();
      const audio = document.createElement("audio");
      audio.preload = "auto";
      audio.defaultPlaybackRate = rateRef.current;
      audio.playbackRate = rateRef.current;
      audio.volume = volumeRef.current;
      audioRef.current = audio;
      trackRef.current = track;
      resourceRef.current = resource;

      const on = (eventName: string, cb: () => void) =>
        audio.addEventListener(eventName, () => {
          if (audioRef.current === audio && !lifecycleRef.current.signal.aborted) cb();
        });

      on("timeupdate", () => {
        if (
          sleepBoundaryRef.current !== null &&
          !audio.paused &&
          !audio.seeking &&
          !playbackWorkRef.current &&
          computePosition().book_ms >= sleepBoundaryRef.current
        ) {
          clearSleepTimer();
          intendedRef.current = false;
          pauseAudio(true);
          updateStatus("paused", "本章结束，已暂停");
          return;
        }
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
          if (audioRef.current !== audio || audio.paused || !intendedRef.current) return;
          failedRef.current = true;
          feedbackErrorRef.current = { error_code: "BUFFER_TIMEOUT" };
          updateStatus("failed", "音频缓冲超时，可重试播放");
          requestRecovery(audio);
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
        void afterPlayback(audio, async (signal) => {
          const layout = timelineRef.current;
          if (!audio.ended || !playbackRef.current || !layout) return;
          const nativeWindowEnd =
            resource.kind === "manifests" && !audio.currentSrc.startsWith("blob:")
              ? resource.window_end_ms
              : undefined;
          const next = positionAt(layout, nativeWindowEnd ?? track.offset_ms + track.duration_ms);
          capture(next);
          sampleAtRef.current = undefined;
          displayPosition(next);
          if (branchRef.current && branchRef.current.last.book_ms !== next.book_ms) {
            emitEvent("play", next);
          }
          const sleepHere = sleepBoundaryRef.current !== null && next.book_ms >= sleepBoundaryRef.current;
          if (next.book_ms === layout.duration_ms) {
            naturalEndRef.current = !sleepHere;
            finishSession();
            updateStatus("ended", "已到书尾");
            clearSleepTimer();
          } else if (sleepHere) {
            clearSleepTimer();
            finishSession();
            displayPosition(next);
            updateStatus("paused", "本章结束，已暂停");
          } else if (intendedRef.current && branchRef.current) {
            const current = playbackRef.current;
            const following =
              !nativeWindowEnd && current.state === "ready" && mediaFor(current, next)
                ? current
                : await selectTarget(branchRef.current, next, signal);
            await applyRef.current(following, next, false, signal);
          }
        });
      });

      on("error", () => {
        failedRef.current = true;
        feedbackErrorRef.current = { error_code: "MEDIA_ELEMENT_ERROR" };
        updateStatus("failed", "媒体暂不可读，可重试播放");
        requestRecovery(audio);
      });

      if (resource.kind === "manifests" && syncRef.current && sessionsRef.current) {
        const stopCtrl = new AbortController();
        mediaStopRef.current = stopCtrl;
        streamHls(
          audio,
          resource,
          offset,
          track.offset_ms + track.duration_ms,
          syncRef.current.identity,
          stopCtrl.signal,
          async (ms) => {
            const at = positionAt(timelineRef.current!, ms);
            const receipt = await selectTarget(branchRef.current!, at, stopCtrl.signal);
            const ready = await sessionsRef.current!.ready(receipt, stopCtrl.signal);
            checkAbort(stopCtrl.signal);
            const following = mediaFor(ready, at);
            if (!following || following.kind !== "manifests") throw new Error("缺少后续播放窗口");
            return following;
          },
          (error) => {
            if (audioRef.current !== audio) return;
            failedRef.current = true;
            showError(error);
            requestRecovery(audio);
          },
        );
      } else if (resource.kind === "tracks" && resource.etag) {
        const source = new URL(resource.url, window.location.origin);
        source.searchParams.set("media_etag", resource.etag);
        audio.src = source.href;
      } else {
        audio.src = resource.url;
      }
      return audio;
    },
    [
      afterPlayback,
      cancelMedia,
      cancelPlaybackWork,
      capture,
      clearSleepTimer,
      computePosition,
      displayPosition,
      emitEvent,
      ensureActive,
      finishSession,
      pauseAudio,
      requestRecovery,
      selectTarget,
      showError,
      updateStatus,
    ],
  );

  applyRef.current = async (receipt, pos, seek, signal) => {
    checkAbort(signal);
    playbackRef.current = receipt;
    setPlaybackMode(receipt.mode);
    applyTimeline(receipt.timeline);
    displayPosition(pos);
    if (seek) emitEvent("seek", pos);
    if (pos.book_ms === receipt.timeline.duration_ms) {
      cancelMedia();
      intendedRef.current = false;
      updateStatus("ended", "已到书尾");
      return;
    }
    if (receipt.state === "preparing") {
      cancelMedia();
      updateStatus("preparing", "正在准备选中位置的音频…");
    }
    const description = await sessionsRef.current!.ready(receipt, signal);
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

    const sameResource =
      audioRef.current &&
      resourceRef.current?.url === resource.url &&
      resourceRef.current.etag === resource.etag &&
      !audioRef.current.error &&
      (resource.kind !== "manifests" ||
        (!mediaStopRef.current?.signal.aborted && inBuffer(audioRef.current, offset)));

    const audio = sameResource ? audioRef.current! : attachAudio(resource, track, offset);
    failedRef.current = false;
    feedbackErrorRef.current = undefined;
    try {
      await seekAudio(audio, offset, signal);
      checkAbort(signal);
      if (intendedRef.current) await playAudioElement(audio, signal);
      else updateStatus("paused", "已暂停");
    } catch (error) {
      if (!signal.aborted && audioRef.current === audio) {
        failedRef.current = true;
        requestRecovery(audio);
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
            const description = await selectTarget(
              saved,
              replay ? positionAt(layout, 0) : saved.last,
              signal,
            );
            checkAbort(signal);
            branchRef.current = saved;
            void saved.flush(true);
            await applyRef.current(description, description.position, replay, signal);
            return;
          }
          releasingRef.current = saved.finish();
          await waitPrev(false);
        }
      }

      // When the site permits a single playback session, switching books
      // must wait for the previous release, including a natural queue advance.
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
      const replay = !startPos && description.position.book_ms >= description.timeline.duration_ms;
      if (replay) description = await selectTarget(branch, positionAt(description.timeline, 0), signal);
      checkAbort(signal);
      await applyRef.current(description, description.position, replay || startPos !== undefined, signal);
    },
    [cancelCreation, selectTarget],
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
        finishSession();
        intendedRef.current = true;
        await openSession(signal, pos);
        return;
      }
      pauseAudio(false);
      updateStatus("seeking", "正在跳转…");
      mediaStopRef.current?.abort();

      let prepared: { audio: HTMLAudioElement; previousTime: number } | undefined;
      const audio = audioRef.current;
      if (
        audio &&
        resourceRef.current?.kind !== "manifests" &&
        trackRef.current?.track_id === pos.track_id &&
        !audio.error &&
        audio.paused &&
        pos.book_ms !== layout.duration_ms &&
        Date.parse(branch.session.active_until) - Date.now() > 30_000
      ) {
        const t = (pos.book_ms - resourceRef.current!.time_origin_ms) / 1000;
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
        await openSession(signal);
        return;
      }
      if (!audioRef.current || failedRef.current) {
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
      await playAudioElement(audioRef.current, signal);
    },
    [ensureActive, finishSession, openSession, playAudioElement, selectTarget],
  );

  // Sync engine lifecycle tied to current identity
  useEffect(() => {
    if (!identity) {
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
          audioRef.current &&
          !audioRef.current.paused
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
      if (audioRef.current) requestRecovery(audioRef.current);
    };
    window.addEventListener("pagehide", onPageHide);
    window.addEventListener("online", onOnline);

    return () => {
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
    naturalEndRef.current = false;
    runPlayback(async (signal) => {
      if (!failedRef.current && audioRef.current && !audioRef.current.paused) {
        intendedRef.current = false;
        pauseAudio(true);
      } else {
        intendedRef.current = true;
        const layout = timelineRef.current;
        if (layout && cursorRef.current?.book_ms === layout.duration_ms) {
          await jumpTo(positionAt(layout, 0), signal);
        } else {
          await startPlayback(signal);
        }
      }
    });
  }, [jumpTo, pauseAudio, runPlayback, startPlayback]);

  const playBook = useCallback(
    (detail: BookDetail, startMs?: number, list?: ListeningList) => {
      const reason = playbackBlock(detail, site);
      if (!identity || reason || !detail.timeline?.tracks?.length) {
        if (reason) notify(reason, "error");
        return;
      }
      naturalEndRef.current = false;
      const changed =
        bookRef.current?.item_id !== detail.item_id ||
        timelineRef.current?.media_version_id !== detail.timeline.media_version_id;
      if (changed || list) setSequence(list ?? null);
      if (changed) {
        cancelPlaybackWork();
        finishSession();
        clearSleepTimer();
        lifecycleRef.current.abort();
        lifecycleRef.current = new AbortController();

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
        displayPosition(positionAt(detail.timeline, 0));
        setSyncMessage("");
        setConflict(null);
        setConflictStatus("");
        updateStatus("idle", "未开始");

        setPlaybackMode(null);
      }
      if (startMs !== undefined) {
        const pos = positionAt(detail.timeline, startMs);
        intendedRef.current = true;
        runPlayback((signal) => jumpTo(pos, signal), true);
      } else if (!playbackWorkRef.current && (!audioRef.current || audioRef.current.paused)) {
        // Session creation already resolves server progress and local pending
        // changes. A second progress fetch races this authoritative position.
        togglePlay();
      }
    },
    [
      applyTimeline,
      cancelPlaybackWork,
      clearSleepTimer,
      displayPosition,
      finishSession,
      identity,
      jumpTo,
      notify,
      runPlayback,
      site,
      togglePlay,
      updateStatus,
    ],
  );

  const endSequence = useCallback(() => setSequence(null), []);

  useEffect(() => {
    if (state !== "ended" || !naturalEndRef.current || !book || !sequence) return;
    const controller = new AbortController();
    const { signal } = controller;
    // Re-read the list when a book actually ends. Never remove an entry, and
    // never start a different book because the user dragged to the end.
    void (async () => {
      const result = await accountRequest<Collections>(
        "/me/collections?preview=true",
        "GET",
        undefined,
        undefined,
        signal,
      );
      const list = result.items.find((row) => row.collection_id === sequence.id);
      const next = list && nextPlayable(list.items, book.item_id);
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
      playBook(detail, undefined, { ...sequence, name: list?.name || "收听队列" });
    })().catch((error) => {
      if (signal.aborted) return;
      notify("连播已停止。" + describeError(error), "error");
      endSequence();
    });
    return () => controller.abort();
  }, [accountRequest, book, endSequence, notify, playBook, sequence, site, state]);

  const stop = useCallback(() => {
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
    if (!bookRef.current || !site) return;
    if (!site.web_playback) {
      stop();
      notify("站点已暂停网页播放", "info");
    } else if (site.maintenance && sequence) {
      // Maintenance blocks new sessions. Let an admitted session finish.
      endSequence();
      notify("站点维护中，本书结束后暂停连播", "info");
    }
  }, [site, sequence, endSequence, stop, notify]);

  const seekTo = useCallback(
    (ms: number) => {
      const layout = timelineRef.current;
      if (!layout) return;
      naturalEndRef.current = false;
      const pos = positionAt(layout, ms);
      runPlayback((signal) => jumpTo(pos, signal), true);
    },
    [jumpTo, runPlayback],
  );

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
      if (!Number.isFinite(nextRate) || nextRate < 0.5 || nextRate > 3) return;
      capture();
      rateRef.current = nextRate;
      try {
        localStorage.setItem(preferenceKey, String(nextRate));
      } catch {
        /* Optional. */
      }
      setRateState(nextRate);
      if (audioRef.current) audioRef.current.playbackRate = nextRate;
    },
    [capture, preferenceKey],
  );

  const setVolume = useCallback((next: number) => {
    if (next < 0 || next > 1 || !Number.isFinite(next)) return;
    volumeRef.current = next;
    setVolumeState(next);
    if (audioRef.current) audioRef.current.volume = next;
  }, []);

  const sleepAtChapter = useCallback(() => {
    const layout = timelineRef.current;
    const current = cursorRef.current;
    if (!layout || !current) return;
    const chapter = sections(layout).find((c) => c.end_ms > current.book_ms);
    const target = chapter?.end_ms ?? layout.duration_ms;
    if (target <= current.book_ms) return;
    clearSleepTimer();
    sleepBoundaryRef.current = target;
    setSleepArmed(true);
    setSleepLabel("本章结束时暂停");
    notify("已设置本章结束时暂停", "success");
  }, [clearSleepTimer, notify]);

  const startSleep = useCallback(
    (minutes: number) => {
      if (!Number.isInteger(minutes) || minutes < 1 || minutes > 360) return;
      clearSleepTimer();
      setSleepDeadline(Date.now() + minutes * 60_000);
      setSleepLabel(`${minutes} 分钟后暂停`);
      setSleepArmed(true);
      sleepTimerRef.current = window.setTimeout(() => {
        clearSleepTimer();
        intendedRef.current = false;
        cancelPlaybackWork();
        pauseAudio(true);
        updateStatus("paused", "睡眠定时已到期");
        notify("睡眠定时已到期，播放已暂停", "info");
      }, minutes * 60_000);
      notify(`已设置睡眠定时：${minutes} 分钟后暂停`, "success");
    },
    [cancelPlaybackWork, clearSleepTimer, notify, pauseAudio, updateStatus],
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

  const chapterList = useMemo(() => (timeline ? sections(timeline) : []), [timeline]);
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
      isPlaying,
      isBusy,
      rate,
      volume,
      setVolume,
      sequence,
      endSequence,
      sleepDeadline,
      sleepAtChapter,
      sleepLabel,
      sleepArmed,
      conflict,
      conflictStatus,
      expanded,
      setExpanded,
      playBook,
      togglePlay,
      stop,
      seekTo,
      skip,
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
      endSequence,
      sleepDeadline,
      sleepAtChapter,
      sleepLabel,
      sleepArmed,
      conflict,
      conflictStatus,
      expanded,
      playBook,
      togglePlay,
      stop,
      seekTo,
      skip,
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
      setExpanded,
      flushBeforeLogout,
    }),
    [book, playBook, flushBeforeLogout],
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
