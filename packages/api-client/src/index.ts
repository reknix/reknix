import type { components, operations } from "./types";

type Schemas = components["schemas"];
export type Event = Schemas["Event"];
export type EventBatch = Schemas["EventBatch"];
export type EventDetail = Schemas["EventDetail"];
export type EventTypeCount = Schemas["EventTypeCount"];
export type Game = Schemas["Game"];
export type GameStats = Schemas["GameStats"];
export type NumberSummary = Schemas["NumberSummary"];

/** The `data` of a successful answer, as the API spec has it. */
type Data<Name extends keyof operations> = operations[Name]["responses"] extends infer R
  ? R[keyof R & (200 | 201)] extends { content: { "application/json": { data: infer D } } }
    ? D
    : never
  : never;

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
    listGames: () => request<Data<"list_games">>("/games"),
    /** Also adds the game when it is new. */
    createKey: (id: string) => request<Data<"create_key">>(`${game(id)}/keys`, { method: "POST" }),
    deleteKey: (id: string, key: string) =>
      request<Data<"delete_key">>(`${game(id)}/keys/${encodeURIComponent(key)}`, { method: "DELETE" }),

    getStats: (id: string, days: number) =>
      request<Data<"get_stats">>(`/stats?${new URLSearchParams({ game_id: id, days: String(days) })}`),
    eventTypes: (id: string, days: number) => request<Data<"event_types">>(`${game(id)}/event-types?days=${days}`),
    eventDetail: (id: string, type: string, days: number) =>
      request<Data<"event_detail">>(`${game(id)}/event-types/${encodeURIComponent(type)}?days=${days}`),
    latestEvents: (id: string, limit = 50) => request<Data<"latest_events">>(`${game(id)}/events?limit=${limit}`),

    ingestEvents: (batch: EventBatch) =>
      request<Data<"ingest_events">>("/events", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(batch),
      }),
  };
}

export type Client = ReturnType<typeof createClient>;
