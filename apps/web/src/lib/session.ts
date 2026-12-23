import { createClient } from "@sw-analytics/api-client";

// Kept for this browser tab only.
const KEY = "reknix-admin-key";

export const isSignedIn = () => sessionStorage.getItem(KEY) !== null;
export const signIn = (key: string) => sessionStorage.setItem(KEY, key);
export const signOut = () => sessionStorage.removeItem(KEY);

/** The server that sent this page is also the API. Pass the `fetch` of a load function there. */
export const api = (send: typeof fetch = fetch) =>
  createClient({
    baseUrl: "",
    headers: { Authorization: `Bearer ${sessionStorage.getItem(KEY) ?? ""}` },
    fetch: send,
  });
