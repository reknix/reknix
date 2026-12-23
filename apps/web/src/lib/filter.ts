import type { Game } from "@sw-analytics/api-client";

// The filter lives in the address, so a view can be bookmarked and shared.
export const RANGES = [7, 30, 90];

export function readFilter(url: URL, games: Game[] | null) {
  const id = url.searchParams.get("game");
  const days = Number(url.searchParams.get("days"));
  return {
    game: games?.find((game) => game.game_id === id) ?? games?.[0],
    days: RANGES.includes(days) ? days : 30,
  };
}

/** The query of `url` with some values changed, or removed when null. */
export function change(url: URL, values: Record<string, string | number | null>) {
  const params = new URLSearchParams(url.search);
  for (const [name, value] of Object.entries(values)) {
    if (value === null) params.delete(name);
    else params.set(name, String(value));
  }
  return `?${params}`;
}
