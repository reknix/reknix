import { ApiError, type Game } from "@sw-analytics/api-client";
import { api, isSignedIn, signOut } from "$lib/session";
import type { LayoutLoad } from "./$types";

// Plain files: the Rust server embeds and serves them.
export const prerender = true;
export const ssr = false;

type Loaded = { games: Game[] | null; problem?: string };

export const load: LayoutLoad = async ({ fetch }): Promise<Loaded> => {
  if (!isSignedIn()) return { games: null };
  try {
    return { games: await api(fetch).listGames() };
  } catch (error) {
    if (error instanceof ApiError && error.status === 401) {
      signOut();
      return { games: null, problem: "The server did not accept this key." };
    }
    return { games: null, problem: `Could not load your games: ${error instanceof Error ? error.message : error}` };
  }
};
