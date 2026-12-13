import { anySignal, checkAbort, timeoutSignal } from "./abort.ts";

function waitForMedia(audio: HTMLMediaElement, events: string[], signal: AbortSignal, pollMs?: number) {
  checkAbort(signal);
  if (audio.error) throw new Error("媒体暂不可读，请重试播放");
  return new Promise<void>((resolve, reject) => {
    const clear = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", aborted);
      audio.removeEventListener("error", failed);
      for (const event of events) audio.removeEventListener(event, done);
    };
    const aborted = () => {
      clear();
      reject(signal.reason);
    };
    const done = () => {
      clear();
      resolve();
    };
    const failed = () => {
      clear();
      reject(new Error("媒体暂不可读，请重试播放"));
    };
    const timer = pollMs ? setTimeout(done, pollMs) : undefined;
    signal.addEventListener("abort", aborted, { once: true });
    audio.addEventListener("error", failed, { once: true });
    for (const event of events) audio.addEventListener(event, done, { once: true });
  });
}

function seekableAt(ranges: TimeRanges, seconds: number) {
  for (let i = 0; i < ranges.length; ++i) {
    if (ranges.start(i) <= seconds && seconds <= ranges.end(i)) return true;
  }
  return false;
}

/** HTMLMediaElement may silently clamp a seek to the end of the buffered
 * prefix. Confirm where it landed before playing or recording progress. */
export async function seekAudio(audio: HTMLMediaElement, offset: number, signal: AbortSignal) {
  const deadline = anySignal([signal, timeoutSignal(10_000)]);
  checkAbort(deadline);
  if (audio.error) throw new Error("媒体暂不可读，请重试播放");
  if (audio.readyState < audio.HAVE_METADATA) await waitForMedia(audio, ["loadedmetadata"], deadline);

  // A decoder may report a zero-length stream before it resolves a byte range.
  // Never start at zero on behalf of someone who requested a later chapter.
  if (!(audio.duration > 0) || audio.duration + 0.5 < offset) {
    await waitForMedia(audio, ["durationchange", "loadeddata"], deadline, 400);
    if (!(audio.duration > 0) || audio.duration + 0.5 < offset) {
      throw new Error("录音时长暂时无法确认，请重试播放");
    }
  }

  const target = Math.min(Math.max(0, offset), Math.max(0, audio.duration - 0.001));
  for (let attempt = 0; ; ++attempt) {
    checkAbort(deadline);
    if (Math.abs(audio.currentTime - target) > 0.001) audio.currentTime = target;
    if (audio.seeking) await waitForMedia(audio, ["seeked"], deadline);
    checkAbort(deadline);
    // Browsers may round their time reports to 100 ms for privacy.
    if (Math.abs(audio.currentTime - target) <= 0.15) return;
    if (attempt >= 2) throw new Error("未能定位到指定位置，请重试播放");
    do {
      await waitForMedia(audio, ["progress", "canplay", "durationchange"], deadline, 180);
    } while (audio.seekable.length > 0 && !seekableAt(audio.seekable, target));
  }
}
