// Browser timers use signed 32-bit milliseconds. Leave room for Query's +1 ms
// stale timer, and clamp before multiplying imported minute values.
const MAX_INTERVAL_MINUTES = Math.floor((2 ** 31 - 2) / 60_000);

export function usagePollingInterval(minutes: number): number | false {
  if (!Number.isFinite(minutes) || minutes <= 0) return false;
  return Math.min(Math.max(minutes, 1), MAX_INTERVAL_MINUTES) * 60_000;
}
