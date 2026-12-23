import { ApiError, type Game } from "@reknix/api-client";
import { api, isSignedIn, signOut } from "#lib/session.ts";
import type { LayoutLoad } from "./$types";

// Plain files: the Rust server embeds and serves them.
export const prerender = true;
export const ssr = false;

// `signedIn` is loaded data, so the page redraws when a key is added or removed.
type Loaded = { games: Game[] | null; signedIn: boolean; problem?: string };

export const load: LayoutLoad = async ({ fetch }): Promise<Loaded> => {
  if (!isSignedIn()) return { games: null, signedIn: false };
  try {
    return { games: await api(fetch).listGames(), signedIn: true };
  } catch (error) {
    if (error instanceof ApiError && error.status === 401) {
      signOut();
      return { games: null, signedIn: false, problem: "The server did not accept this key." };
    }
    const problem = `Could not load your games: ${error instanceof Error ? error.message : error}`;
    return { games: null, signedIn: true, problem };
  }
};
