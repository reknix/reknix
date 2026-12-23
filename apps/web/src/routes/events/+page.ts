import { redirect } from "@sveltejs/kit";
import { change, readFilter } from "#lib/filter.ts";
import { api } from "#lib/session.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = async ({ fetch, parent, url }) => {
  const { game, days } = readFilter(url, (await parent()).games);
  // The address names the game, so a bookmark stays on it.
  if (game && !url.searchParams.has("game")) redirect(307, change(url, { game: game.game_id }));
  if (!game) return { days, types: [] };
  const client = api(fetch);
  const wanted = url.searchParams.get("type");
  // Without a choice, the detail waits for the list to know the most common type.
  const list = client.eventTypes(game.game_id, days);
  const type = wanted ?? (await list)[0]?.event_type;
  const [types, detail] = await Promise.all([
    list,
    type === undefined ? undefined : client.eventDetail(game.game_id, type, days),
  ]);
  return { days, types, detail };
};
