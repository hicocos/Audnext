import { ApiError, refreshIdentity, sameIdentity, type Identity } from "./api.js";

export const aacMp4 = 'audio/mp4; codecs="mp4a.40.2"';
const mime = "application/vnd.apple.mpegurl";

export function supportsHls(audio: HTMLAudioElement): boolean {
  return audio.canPlayType(mime) !== "" || globalThis.MediaSource?.isTypeSupported(aacMp4) === true;
}

export function delay(ms: number, signal: AbortSignal): Promise<void> {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const abort = () => { clearTimeout(timer); reject(signal.reason); };
    const timer = setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
}

function event(target: EventTarget, name: string, signal: AbortSignal, start: () => void): Promise<void> {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const clear = () => {
      target.removeEventListener(name, success);
      target.removeEventListener("error", failure);
      signal.removeEventListener("abort", abort);
    };
    const success = () => { clear(); resolve(); };
    const failure = () => { clear(); reject(new Error("浏览器无法解码播放分片")); };
    const abort = () => { clear(); reject(signal.reason); };
    target.addEventListener(name, success, { once: true });
    target.addEventListener("error", failure, { once: true });
    signal.addEventListener("abort", abort, { once: true });
    try { start(); } catch (error) { clear(); reject(error); }
  });
}

function playlist(text: string, url: string) {
  const lines = text.trim().split(/\r?\n/);
  const first = lines.find(line => line.startsWith("#EXT-X-MAP:URI="));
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

interface Window {
  url: string;
  time_origin_ms: number;
  window_end_ms?: number;
}

export function streamHls(
    audio: HTMLAudioElement, first: Window, offset: number, endMs: number, identity: Identity,
    signal: AbortSignal, nextWindow: (endMs: number) => Promise<Window>, onError: (error: unknown) => void): void {
  if (!globalThis.MediaSource?.isTypeSupported(aacMp4)) {
    audio.src = first.url;
    return;
  }
  const source = new MediaSource();
  const blob = URL.createObjectURL(source);
  const fetchObject = async (path: string, init?: RequestInit): Promise<Response> => {
    const request = () => fetch(path, { ...init, credentials: "same-origin",
      signal: AbortSignal.any([signal, AbortSignal.timeout(10_000)]) });
    let response = await request();
    if (response.status === 401) {
      const current = await refreshIdentity();
      if (sameIdentity(current, identity)) response = await request();
    }
    if (!response.ok && response.status !== 304) {
      throw new ApiError(response.status, response.headers.get("X-Error-Code") ?? "", "播放分片暂不可读", 0);
    }
    return response;
  };
  void (async () => {
    try {
      await event(source, "sourceopen", AbortSignal.any([signal, AbortSignal.timeout(10_000)]), () => { audio.src = blob; });
      const buffer = source.addSourceBuffer(aacMp4);
      const anchor = first.time_origin_ms;
      source.duration = (endMs - anchor) / 1000;
      let window = first;
      const limits = () => {
        buffer.appendWindowEnd = Infinity;
        const windowStart = (window.time_origin_ms - anchor) / 1000;
        // The fresh decoder needs a few AAC frames before a seek. Keep that
        // preroll bounded so older buffered audio cannot render at startup.
        const initialPreroll = window === first ? offset - 3 * 1024 / 48000 : 0;
        buffer.appendWindowStart = Math.max(windowStart, initialPreroll);
        buffer.appendWindowEnd = ((window.window_end_ms ?? endMs) - anchor) / 1000;
        buffer.timestampOffset = (window.time_origin_ms - anchor) / 1000;
      };
      limits();
      const append = async (response: Response) => {
        const bytes = await response.arrayBuffer();
        await event(buffer, "updateend", AbortSignal.any([signal, AbortSignal.timeout(10_000)]), () => buffer.appendBuffer(bytes));
      };
      let etag: string | null = null;
      let list: ReturnType<typeof playlist> | undefined;
      let next = 0;
      let until = 0;
      let lastAppend = performance.now();
      while (true) {
        signal.throwIfAborted();
        if (!list || next === list.segments.length) {
          if (list?.finished) {
            const boundary = window.window_end_ms ?? endMs;
            if (boundary >= endMs) {
              source.endOfStream();
              return;
            }
            window = await nextWindow(boundary);
            signal.throwIfAborted();
            if (window.time_origin_ms !== boundary || (window.window_end_ms ?? endMs) <= boundary) {
              throw new Error("续播窗口与整书时间轴不一致");
            }
            limits();
            list = undefined;
            etag = null;
            next = 0;
            until = (boundary - anchor) / 1000;
            lastAppend = performance.now();
          }
          if (performance.now() - lastAppend > 120_000) throw new Error("等待后续播放分片超时");
          const response = await fetchObject(window.url, { headers: etag ? { "If-None-Match": etag } : {} });
          if (response.status === 304) {
            await delay(350, signal);
            continue;
          }
          const updated = playlist(await response.text(), window.url);
          if (!list) {
            await append(await fetchObject(updated.init));
          } else if (updated.init !== list.init || updated.segments.length < list.segments.length
              || list.segments.some((part, index) => updated.segments[index].url !== part.url)) {
            throw new Error("播放清单中的已发布分片发生变化");
          }
          list = updated;
          etag = response.headers.get("ETag");
          if (next === list.segments.length) continue;
        }
        if (until > Math.max(offset, audio.currentTime) + 18) {
          await delay(200, signal);
          continue;
        }
        const segment = list.segments[next++];
        await append(await fetchObject(segment.url));
        until += segment.duration;
        lastAppend = performance.now();
        if (buffer.buffered.length && audio.currentTime - buffer.buffered.start(0) > 30) {
          await event(buffer, "updateend", AbortSignal.any([signal, AbortSignal.timeout(10_000)]),
            () => buffer.remove(0, audio.currentTime - 15));
        }
      }
    } catch (error) {
      if (!signal.aborted) onError(error);
    } finally {
      URL.revokeObjectURL(blob);
    }
  })();
}
