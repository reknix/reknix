import type { components } from "./types";

type Schemas = components["schemas"];
export type Event = Schemas["Event"];
export type EventBatch = Schemas["EventBatch"];
export type EventDetail = Schemas["EventDetail"];
export type EventTypeCount = Schemas["EventTypeCount"];
export type Game = Schemas["Game"];
export type GameStats = Schemas["GameStats"];
export type NumberSummary = Schemas["NumberSummary"];

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

export type ClientOptions = {
  baseUrl: string;
  headers?: Record<string, string>;
  fetch?: typeof fetch;
};

/** Every function returns the data of the answer, or throws an `ApiError`. */
export function createClient({ baseUrl, headers = {}, fetch: send = fetch }: ClientOptions) {
  async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
    const res = await send(`${baseUrl}/api/v1${path}`, { ...init, headers: { ...headers, ...init.headers } });
    const body: Partial<Schemas["Response"]> | null = await res.json().catch(() => null);
    if (!res.ok || !body?.success) {
      throw new ApiError(res.status, body?.error || `The server answered with status ${res.status}`);
    }
    return body.data as T;
  }

  const game = (id: string) => `/games/${encodeURIComponent(id)}`;

  return {
    listGames: () => request<Game[]>("/games"),
    /** Also adds the game when it is new. */
    createKey: (id: string) => request<{ key: string }>(`${game(id)}/keys`, { method: "POST" }),
    deleteKey: (id: string, key: string) =>
      request<unknown>(`${game(id)}/keys/${encodeURIComponent(key)}`, { method: "DELETE" }),

    getStats: (id: string, days: number) =>
      request<GameStats>(`/stats?${new URLSearchParams({ game_id: id, days: String(days) })}`),
    eventTypes: (id: string, days: number) => request<EventTypeCount[]>(`${game(id)}/event-types?days=${days}`),
    eventDetail: (id: string, type: string, days: number) =>
      request<EventDetail>(`${game(id)}/event-types/${encodeURIComponent(type)}?days=${days}`),
    latestEvents: (id: string, limit = 50) => request<Event[]>(`${game(id)}/events?limit=${limit}`),

    ingestEvents: (batch: EventBatch) =>
      request<{ accepted: number }>("/events", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(batch),
      }),
  };
}

export type Client = ReturnType<typeof createClient>;
