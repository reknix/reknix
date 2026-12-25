import type { NumberSummary } from "@reknix/api-client";

const full = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
// Below 1, one decimal would turn 0.02 into 0.
const small = new Intl.NumberFormat("en", { maximumSignificantDigits: 2 });
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const exact = new Intl.NumberFormat("en", { maximumSignificantDigits: 6 });
const share = new Intl.NumberFormat("en", { style: "percent" });
const monthDay = new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" });

/** 1,284 or 12.9K. */
export const number = (n: number) =>
  (n !== 0 && Math.abs(n) < 1 ? small : Math.abs(n) < 10_000 ? full : short).format(n);
/** A bucket edge, with as many decimals as the bucket size needs. */
export function near(n: number, step: number) {
  if (step >= 1) return number(n);
  // Adding steps leaves a rest such as 5e-17 where 0 is meant.
  const value = Math.abs(n) < step / 1000 ? 0 : n;
  return value.toLocaleString("en", { maximumFractionDigits: Math.min(20, Math.ceil(-Math.log10(step))) });
}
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

/** Whether bucket `i` also holds everything above it. */
const open = ({ buckets, step, max }: NumberSummary, i: number) =>
  i === buckets.length - 1 && max >= buckets[i].from + step;

/** Under the column of bucket `i`: "20", or "180+" when it is open. */
export const edge = (numbers: NumberSummary, i: number) =>
  near(numbers.buckets[i].from, numbers.step) + (open(numbers, i) ? "+" : "");

/** What bucket `i` holds: "3", "20 to 40" or "180 and more". */
export function bucket(numbers: NumberSummary, i: number) {
  const { buckets, step, whole } = numbers;
  // Adding steps leaves a rest such as 5e-17 where 0 is meant.
  const from = Math.abs(buckets[i].from) < step / 1000 ? 0 : buckets[i].from;
  if (open(numbers, i)) return `${exact.format(from)} and more`;
  if (step === 1 && whole) return exact.format(from);
  return `${exact.format(from)} to ${exact.format(from + step)}`;
}
