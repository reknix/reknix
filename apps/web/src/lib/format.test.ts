import { expect, test } from "bun:test";
import { bucket, day, duration, number, percent, ticks } from "./format";

test("numbers and days are short and readable", () => {
  expect([number(0), number(1284), number(12_940), number(3.14159)]).toEqual(["0", "1,284", "12.9K", "3.1"]);
  expect([percent(0.417), day("2026-12-23")]).toEqual(["42%", "Dec 23"]);
  expect([duration(59.6), duration(209), duration(3900)]).toEqual(["1 min 0 s", "3 min 29 s", "1 h 5 min"]);
});

test("axis values are round and cover the largest value", () => {
  expect(ticks(0, true)).toEqual([0, 1]);
  expect(ticks(1, true)).toEqual([0, 1]);
  expect(ticks(37, true)).toEqual([0, 10, 20, 30, 40]);
  expect(ticks(40, true)).toEqual([0, 10, 20, 30, 40]);
  for (const max of [0.07, 0.42, 3, 99, 12_345]) expect(ticks(max, false).at(-1)!).toBeGreaterThanOrEqual(max);
});

test("bucket names say what is inside", () => {
  const summary = (step: number, max: number, ...from: number[]) => ({
    step,
    max,
    min: 0,
    mean: 0,
    median: 0,
    buckets: from.map((from) => ({ from, count: 1, players: 1 })),
  });
  expect(bucket(summary(1, 3, 1, 2, 3), 2)).toBe("3");
  expect(bucket(summary(20, 39, 0, 20), 1)).toBe("20 to 40");
  expect(bucket(summary(20, 900, 0, 20), 1)).toBe("20 and more");
  expect(bucket(summary(0.1, 0.35, 0.1 + 0.2), 0)).toBe("0.3 to 0.4");
});
