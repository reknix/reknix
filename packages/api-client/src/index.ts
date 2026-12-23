import type { components, operations, paths } from "./types";

export type Schemas = components["schemas"];
export type Event = Schemas["Event"];
export type EventBatch = Schemas["EventBatch"];
export type Game = Schemas["Game"];
export type GameStats = Schemas["GameStats"];
export type Response = Schemas["Response"];

export type ClientOptions = {
  baseUrl: string;
  headers?: Record<string, string>;
  fetch?: typeof fetch;
};

export function createClient(options: ClientOptions) {
  const { baseUrl, headers = {}, fetch: fetchFn = fetch } = options;

  async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
    const res = await fetchFn(`${baseUrl}${path}`, {
      ...init,
      headers: { ...headers, ...(init.headers ?? {}) },
    });
    if (!res.ok) {
      throw new Error(`API ${init.method ?? "GET"} ${path} failed: ${res.status}`);
    }
    return (await res.json()) as T;
  }

  return {
    health: () => request<Response>("/health"),

    listGames: () => request<Response>("/api/v1/games"),

    createKey: (gameId: string) =>
      request<Response>(`/api/v1/games/${encodeURIComponent(gameId)}/keys`, { method: "POST" }),

    deleteKey: (gameId: string, key: string) =>
      request<Response>(`/api/v1/games/${encodeURIComponent(gameId)}/keys/${key}`, { method: "DELETE" }),

    getStats: (params: { game_id: string; days?: number }) => {
      const qs = new URLSearchParams({ game_id: params.game_id });
      if (params.days) qs.set("days", String(params.days));
      return request<Response>(`/api/v1/stats?${qs}`);
    },

    latestEvents: (gameId: string, limit?: number) => {
      const qs = limit ? `?limit=${limit}` : "";
      return request<Response>(`/api/v1/games/${gameId}/events${qs}`);
    },

    ingestEvents: (body: EventBatch) =>
      request<Response>("/api/v1/events", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      }),
  };
}

export type Client = ReturnType<typeof createClient>;
