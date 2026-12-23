import { readFilter } from "$lib/filter";
import { api } from "$lib/session";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const { game, days } = readFilter(url, (await parent()).games);
  return { days, stats: game && (await api(fetch).getStats(game.game_id, days)) };
};
