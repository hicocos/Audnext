import { anySignal, timeoutSignal, checkAbort } from "./abort";
import { ApiError, refreshIdentity, sameIdentity } from "./api";
import type { Identity } from "./types";
import { delay, isTransientMediaError, retryMediaRequest } from "./mediaRequest";

export const aacMp4 = 'audio/mp4; codecs="mp4a.40.2"';
const mime = "application/vnd.apple.mpegurl";

export function supportsHls(audio: HTMLAudioElement): boolean {
  return audio.canPlayType(mime) !== "" || globalThis.MediaSource?.isTypeSupported(aacMp4) === true;
}

function waitEvent(target: EventTarget, name: string, signal: AbortSignal, start: () => void): Promise<void> {
  checkAbort(signal);
  return new Promise((resolve, reject) => {
    const clear = () => {
      target.removeEventListener(name, success);
      target.removeEventListener("error", failure);
      signal.removeEventListener("abort", abort);
    };
    const success = () => {
      clear();
      resolve();
    };
    const failure = () => {
      clear();
      reject(new Error("浏览器无法解码播放分片"));
    };
    const abort = () => {
      clear();
      reject(signal.reason);
    };
    target.addEventListener(name, success, { once: true });
    target.addEventListener("error", failure, { once: true });
    signal.addEventListener("abort", abort, { once: true });
    try {
      start();
    } catch (error) {
      clear();
      reject(error);
    }
  });
}

function playlist(text: string, url: string) {
  const lines = text.trim().split(/\r?\n/);
  const first = lines.find((line) => line.startsWith("#EXT-X-MAP:URI="));
  const init = first?.match(/^#EXT-X-MAP:URI="([^"]+)"$/)?.[1];
  const base = url.replace(/\/manifests\/[^/]+$/, "/segments/");
  function segment(path: string) {
    if (!path.startsWith(base) || !/^[0-9a-f-]{36}$/.test(path.slice(base.length))) {
      throw new Error("播放清单包含无效分片");
    }
    return path;
  }
  if (lines[0] !== "#EXTM3U" || !init || lines.length > 8300) {
    throw new Error("播放清单格式无效");
  }
  const segments = lines.flatMap((line, index) => {
    if (!line.startsWith("#EXTINF:")) return [];
    const duration = Number(line.slice(8).split(",")[0]);
    if (!(duration > 0 && duration <= 11) || !lines[index + 1]) throw new Error("播放分片时长无效");
    return [{ duration, url: segment(lines[index + 1]) }];
  });
  return { init: segment(init), segments, finished: lines.at(-1) === "#EXT-X-ENDLIST" };
}

export interface HlsWindow {
  url: string;
  time_origin_ms: number;
  window_end_ms?: number;
}

interface HlsCallbacks {
  nextWindow: (endMs: number) => Promise<HlsWindow | null>;
  onAdvance: (endMs: number) => void;
  onError: (error: unknown) => void;
}

export function streamHls(
  audio: HTMLAudioElement,
  first: HlsWindow,
  offset: number,
  endMs: number,
  identity: Identity,
  signal: AbortSignal,
  { nextWindow, onAdvance, onError }: HlsCallbacks,
): void {
  if (!globalThis.MediaSource?.isTypeSupported(aacMp4)) {
    audio.src = first.url;
    return;
  }
  const source = new MediaSource();
  const blob = URL.createObjectURL(source);
  const fetchObject = async (path: string, init?: RequestInit): Promise<Response> => {
    const req = () =>
      fetch(path, {
        ...init,
        credentials: "same-origin",
        signal: anySignal([signal, timeoutSignal(10_000)]),
      });
    let response = await req();
    if (response.status === 401) {
      const current = await refreshIdentity();
      if (sameIdentity(current, identity)) response = await req();
    }
    if (!response.ok && response.status !== 304) {
      throw new ApiError(
        response.status,
        response.headers.get("X-Error-Code") ?? "",
        "播放分片暂不可读",
        Number(response.headers.get("Retry-After")) || 0,
      );
    }
    return response;
  };
  void (async () => {
    // Until we append audio from the next window, the previous one can
    // still finish cleanly at its known boundary if the network drops.
    let betweenWindows = false;
    try {
      await waitEvent(source, "sourceopen", anySignal([signal, timeoutSignal(10_000)]), () => {
        audio.src = blob;
      });
      const buffer = source.addSourceBuffer(aacMp4);
      const anchor = first.time_origin_ms;
      source.duration = (endMs - anchor) / 1000;
      let win = first;
      const limits = () => {
        buffer.appendWindowEnd = Infinity;
        const windowStart = (win.time_origin_ms - anchor) / 1000;
        const initialPreroll = win === first ? offset - (3 * 1024) / 48000 : 0;
        buffer.appendWindowStart = Math.max(windowStart, initialPreroll);
        buffer.appendWindowEnd = ((win.window_end_ms ?? endMs) - anchor) / 1000;
        buffer.timestampOffset = (win.time_origin_ms - anchor) / 1000;
      };
      limits();
      const append = async (path: string) => {
        // Only retry the read. An already appended segment must never be replayed.
        const bytes = await retryMediaRequest(async () => (await fetchObject(path)).arrayBuffer(), signal);
        await waitEvent(buffer, "updateend", anySignal([signal, timeoutSignal(10_000)]), () =>
          buffer.appendBuffer(bytes),
        );
      };
      let etag: string | null = null;
      let list: ReturnType<typeof playlist> | undefined;
      let next = 0;
      let until = 0;
      let lastAppend = performance.now();
      while (true) {
        checkAbort(signal);
        if (!list || next === list.segments.length) {
          if (list?.finished) {
            const boundary = win.window_end_ms ?? endMs;
            if (boundary >= endMs) {
              source.endOfStream();
              return;
            }
            betweenWindows = true;
            const following = await nextWindow(boundary);
            checkAbort(signal);
            if (!following) {
              source.endOfStream();
              return;
            }
            if (
              following.time_origin_ms !== boundary ||
              !following.window_end_ms ||
              following.window_end_ms <= boundary ||
              following.window_end_ms > endMs
            ) {
              throw new Error("续播窗口与整书时间轴不一致");
            }
            win = following;
            limits();
            list = undefined;
            etag = null;
            next = 0;
            until = (boundary - anchor) / 1000;
            lastAppend = performance.now();
          }
          if (performance.now() - lastAppend > 120_000) throw new Error("等待后续播放分片超时");
          const manifest = await retryMediaRequest(async () => {
            const response = await fetchObject(win.url, { headers: etag ? { "If-None-Match": etag } : {} });
            if (response.status === 304) return null;
            return { text: await response.text(), etag: response.headers.get("ETag") };
          }, signal);
          if (!manifest) {
            await delay(350, signal);
            continue;
          }
          const updated = playlist(manifest.text, win.url);
          if (!list) {
            await append(updated.init);
          } else if (
            updated.init !== list.init ||
            updated.segments.length < list.segments.length ||
            list.segments.some((part, index) => updated.segments[index].url !== part.url)
          ) {
            throw new Error("播放清单中的已发布分片发生变化");
          }
          list = updated;
          etag = manifest.etag;
          if (next === list.segments.length) continue;
        }
        // Keep at least twelve seconds of wall time for the next selection
        // at high speed, without growing the buffer with the length of a book.
        const ahead = Math.max(18, 12 * audio.playbackRate);
        if (until > Math.max(offset, audio.currentTime) + ahead) {
          await delay(200, signal);
          continue;
        }
        const seg = list.segments[next++];
        await append(seg.url);
        if (betweenWindows) {
          betweenWindows = false;
          onAdvance(win.window_end_ms!);
        }
        until += seg.duration;
        lastAppend = performance.now();
        if (buffer.buffered.length && audio.currentTime - buffer.buffered.start(0) > 30) {
          await waitEvent(buffer, "updateend", anySignal([signal, timeoutSignal(10_000)]), () =>
            buffer.remove(0, audio.currentTime - 15),
          );
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      if (betweenWindows && isTransientMediaError(error) && source.readyState === "open") {
        // Drain buffered audio. The player's ended handler will request the
        // exact boundary again, even if this was a failed first segment.
        try {
          source.endOfStream();
          return;
        } catch {
          // A closing or updating MediaSource still needs normal recovery.
        }
      }
      onError(error);
    } finally {
      URL.revokeObjectURL(blob);
    }
  })();
}
