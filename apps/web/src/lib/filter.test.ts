import { expect, test } from "bun:test";
import type { Game } from "@reknix/api-client";
import { change, readFilter } from "./filter";

const games: Game[] = ["new", "old"].map((game_id) => ({ game_id, name: "", created_at: "", keys: [] }));
const read = (query: string, list: Game[] | null = games) =>
  readFilter({ searchParams: new URLSearchParams(query) }, list);

test("without a choice it is the newest game and 30 days", () => {
  expect(read("")).toEqual({ game: games[0], unknown: false, days: 30 });
  expect(read("game=old&days=7")).toEqual({ game: games[1], unknown: false, days: 7 });
  expect(read("days=8").days).toBe(30);
});

test("an unknown game does not show another one", () => {
  expect(read("game=gone")).toEqual({ game: undefined, unknown: true, days: 30 });
  expect(read("game=")).toMatchObject({ unknown: true });
  // Without any game there is nothing to choose from.
  expect(read("game=gone", [])).toMatchObject({ game: undefined, unknown: false });
  expect(read("game=gone", null)).toMatchObject({ unknown: false });
});

test("changing the address keeps the other values", () => {
  const url = { search: "?game=a%2Fb&days=7&type=x" };
  expect(change(url, { days: 90, type: null })).toBe("?game=a%2Fb&days=90");
  expect(change({ search: "" }, { game: "old" })).toBe("?game=old");
});
