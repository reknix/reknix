import type { Game } from "@reknix/api-client";

// The filter lives in the address, so a view can be bookmarked and shared.
export const RANGES = [7, 30, 90];

export function readFilter(url: { searchParams: Pick<URLSearchParams, "get"> }, games: Game[] | null) {
  const id = url.searchParams.get("game");
  const days = Number(url.searchParams.get("days"));
  const found = games?.find((game) => game.game_id === id);
  // Never show another game than the one the address names.
  const unknown = id !== null && !found && !!games?.length;
  return {
    game: unknown ? undefined : (found ?? games?.[0]),
    unknown,
    days: RANGES.includes(days) ? days : 30,
  };
}

/** The query of `url` with some values changed, or removed when null. */
export function change(url: { search: string }, values: Record<string, string | number | null>) {
  const params = new URLSearchParams(url.search);
  for (const [name, value] of Object.entries(values)) {
    if (value === null) params.delete(name);
    else params.set(name, String(value));
  }
  return `?${params}`;
}
