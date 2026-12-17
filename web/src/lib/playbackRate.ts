export const minRate = 0.5;
export const maxRate = 3;
export const ticksPerRate = 20;

export function readPlaybackRate(key: string) {
  try {
    const saved = Number(localStorage.getItem(key));
    if (saved >= minRate && saved <= maxRate) return Math.round(saved * ticksPerRate) / ticksPerRate;
  } catch {
    // Playback remains available when the browser blocks preferences.
  }
  return 1;
}

export function formatPlaybackRate(rate: number) {
  return rate.toFixed(2).replace(/0$/, "");
}
