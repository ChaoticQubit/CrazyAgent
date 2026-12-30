const WEEKDAY_REACH_MS = 6 * 86_400_000;
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const pad = (value: number): string => String(value).padStart(2, "0");

/** A time on the clock: alone for today, with the weekday under six days away, else with
 * the date. Inputs: the time and now. Output: the words. */
export function atText(atMs: number, now: number): string {
  const at = new Date(atMs);
  const time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  if (at.toDateString() === new Date(now).toDateString()) return time;
  if (Math.abs(atMs - now) < WEEKDAY_REACH_MS) return `${WEEKDAYS[at.getDay()]} ${time}`;
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${time}`;
}
