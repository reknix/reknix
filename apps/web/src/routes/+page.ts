import { redirect } from "@sveltejs/kit";
import { change, readFilter } from "#lib/filter.ts";
import { api } from "#lib/session.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const { game, days } = readFilter(url, (await parent()).games);
  // The address names the game, so a bookmark stays on it.
  if (game && !url.searchParams.has("game")) redirect(307, change(url, { game: game.game_id }));
  return { days, stats: game && (await api(fetch).getStats(game.game_id, days)) };
};
