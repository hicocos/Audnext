import { chapterIndexAt } from "./position.ts";
import type { AccountRequestFn, Chapter } from "./types";

export const maxSkipSeconds = 180;

export interface SkipSettings {
  item_id: string;
  revision: number;
  intro_seconds: number;
  outro_seconds: number;
}

export function validSkipSeconds(value: number) {
  return Number.isInteger(value) && value >= 0 && value <= maxSkipSeconds;
}

export async function requestSkipSettings(
  request: AccountRequestFn,
  item: string,
  signal?: AbortSignal,
  change?: { intro_seconds: number; outro_seconds: number; expected_revision: number },
  key?: string,
) {
  const settings = await request<SkipSettings>(
    "/items/" + item + "/skip-settings",
    change ? "PUT" : "GET",
    change,
    key,
    signal,
  );
  if (
    settings?.item_id !== item ||
    !Number.isSafeInteger(settings.revision) ||
    settings.revision < 0 ||
    !validSkipSeconds(settings.intro_seconds) ||
    !validSkipSeconds(settings.outro_seconds) ||
    (change &&
      (settings.revision !== change.expected_revision + 1 ||
        settings.intro_seconds !== change.intro_seconds ||
        settings.outro_seconds !== change.outro_seconds))
  )
    throw new Error("无法确认本专辑的跳过设置，请重试");
  return settings;
}

export function fitsChapter(durationMs: number, intro: number, outro: number) {
  return (intro + outro) * 1000 < durationMs;
}

/** Chapter commands and automatic starts can skip. Explicit positions stay exact. */
export function chapterStart(chapters: readonly Chapter[], at: number, rule?: SkipSettings) {
  if (!rule?.intro_seconds) return at;
  const chapter = chapters[chapterIndexAt(chapters, at)];
  if (
    !chapter ||
    at !== chapter.start_ms ||
    !fitsChapter(chapter.end_ms - at, rule.intro_seconds, rule.outro_seconds)
  )
    return at;
  return at + rule.intro_seconds * 1000;
}

/** Compare consecutive playback positions. A manual seek into a skipped
 * region establishes a new starting point so it can still be heard. */
export function crossedSkip(chapters: readonly Chapter[], previous: number, now: number, rule: SkipSettings) {
  if (now <= previous) return;
  const chapter = chapters[chapterIndexAt(chapters, now)];
  if (!chapter) return;
  const { start_ms: start, end_ms: end } = chapter;
  const { intro_seconds: intro, outro_seconds: outro } = rule;
  if (!fitsChapter(end - start, intro, outro)) return;
  if (previous < start && now < start + intro * 1000) {
    return { boundary: start, target: start + intro * 1000 };
  }
  const tail = end - outro * 1000;
  if (previous < tail && now >= tail) {
    return { boundary: end, target: chapterStart(chapters, end, rule) };
  }
}
