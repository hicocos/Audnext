import type { Chapter } from "./types";

export const maxSleepMinutes = 360;
export const episodeCounts = [1, 2, 3, 5] as const;

type TimePlan = { mode: "time"; minutes: number; finishEpisode: boolean };
type EpisodePlan = { mode: "episodes"; count: (typeof episodeCounts)[number] };
export type SleepPlan = TimePlan | EpisodePlan;

export type SleepTimer =
  | { phase: "countdown"; plan: TimePlan; deadline: number }
  | { phase: "pending"; plan: EpisodePlan }
  | { phase: "episode"; plan: SleepPlan; endMs: number; episode: number | null; favoriteStop?: number };

export function validMinutes(minutes: number) {
  return Number.isInteger(minutes) && minutes >= 1 && minutes <= maxSleepMinutes;
}

// Store only the last choice. A reload, book change or sign-in must never
// resurrect a running timer or reuse another book's chapter position.
export function readSleepPlan(key: string): SleepPlan | null {
  try {
    const plan = JSON.parse(localStorage.getItem(key) || "null");
    if (plan?.mode === "time" && validMinutes(plan.minutes) && typeof plan.finishEpisode === "boolean")
      return { mode: "time", minutes: plan.minutes, finishEpisode: plan.finishEpisode };
    if (plan?.mode === "episodes" && episodeCounts.includes(plan.count))
      return { mode: "episodes", count: plan.count };
  } catch {
    // Blocked storage and malformed values leave the timer usable.
  }
  return null;
}

// Count the current episode. A gap before the next marker belongs to that
// episode. Overlapping markers must never move the stop point backwards.
export function episodeTimer(
  plan: SleepPlan,
  chapters: readonly Chapter[],
  bookMs: number,
  durationMs: number,
): Extract<SleepTimer, { phase: "episode" }> {
  let remaining = plan.mode === "episodes" ? plan.count : 1;
  let endMs = bookMs;
  for (let i = 0; i < chapters.length; i++) {
    if (chapters[i].end_ms <= endMs) continue;
    endMs = Math.min(chapters[i].end_ms, durationMs);
    if (--remaining === 0) return { phase: "episode", plan, endMs, episode: i + 1 };
  }
  return { phase: "episode", plan, endMs: durationMs, episode: null };
}

export function sleepLabel(timer: SleepTimer) {
  if (timer.phase === "countdown") {
    return timer.plan.minutes + (timer.plan.finishEpisode ? " 分钟后播完本集再停" : " 分钟后暂停");
  }
  if (timer.phase === "pending")
    return timer.plan.count === 1 ? "本集播完后暂停" : "播完 " + timer.plan.count + " 集后暂停";
  if (timer.favoriteStop !== undefined) return "播完第 " + (timer.favoriteStop + 1) + " 条音频后暂停";
  if (timer.episode === null) return "本书播完后暂停";
  if (timer.plan.mode === "time" || timer.plan.count === 1) return "本集播完后暂停";
  return "播完第 " + timer.episode + " 集后暂停";
}
