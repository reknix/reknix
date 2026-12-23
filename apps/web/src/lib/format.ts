import type { NumberSummary } from "@sw-analytics/api-client";

const full = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const exact = new Intl.NumberFormat("en", { maximumSignificantDigits: 6 });
const share = new Intl.NumberFormat("en", { style: "percent" });
const monthDay = new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" });

/** 1,284 or 12.9K. */
export const number = (n: number) => (Math.abs(n) < 10_000 ? full : short).format(n);
export const percent = (n: number) => share.format(n);
/** "2026-12-23" becomes "Dec 23". */
export const day = (date: string) => monthDay.format(new Date(date));

export function duration(seconds: number) {
  const s = Math.round(seconds);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

/** Round axis values from 0 to at least `max`. */
export function ticks(max: number, whole: boolean) {
  if (max <= 0) return [0, 1];
  const least = max / 4;
  const power = 10 ** Math.floor(Math.log10(least));
  let step = [1, 2, 5, 10].map((n) => n * power).find((n) => n >= least) ?? least;
  if (whole) step = Math.max(1, step);
  return Array.from({ length: Math.ceil(max / step - 1e-9) + 1 }, (_, i) => i * step);
}

/** What bucket `i` holds: "3", "20 to 40" or "180 and more". */
export function bucket({ buckets, step, max }: NumberSummary, i: number) {
  const { from } = buckets[i];
  if (i === buckets.length - 1 && max >= from + step) return `${exact.format(from)} and more`;
  if (step === 1 && Number.isInteger(from) && Number.isInteger(max)) return exact.format(from);
  return `${exact.format(from)} to ${exact.format(from + step)}`;
}
