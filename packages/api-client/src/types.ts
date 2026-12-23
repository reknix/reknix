export interface paths {
    "/api/v1/events": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        get?: never;
        put?: never;
        /**
         * Ingests one event batch. Enforces the configured body budget (in lieu of a
         *     statically-known `DefaultBodyLimit`), parses and validates the payload,
         *     rolls batch defaults down onto each event, then stores them.
         */
        post: operations["ingest_events"];
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** Lists all registered games. */
        get: operations["list_games"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games/{game_id}/event-types": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** The event types of one game, most common first (at most 100). */
        get: operations["event_types"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games/{game_id}/event-types/{event_type}": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** One event type: how often per day, and what its params contain. */
        get: operations["event_detail"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games/{game_id}/events": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** Most recent events for one game. */
        get: operations["latest_events"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games/{game_id}/keys": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        get?: never;
        put?: never;
        /**
         * Creates a key that lets one game write its events, and the game when it is
         *     new. Existing keys keep working.
         */
        post: operations["create_key"];
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/games/{game_id}/keys/{key}": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        get?: never;
        put?: never;
        post?: never;
        /** Deletes a key. Copies of the game that use it can no longer send events. */
        delete: operations["delete_key"];
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/api/v1/stats": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** The players of one game: active, new and returning, with play time. */
        get: operations["get_stats"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
    "/health": {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        /** Liveness check against the database pool. */
        get: operations["health"];
        put?: never;
        post?: never;
        delete?: never;
        options?: never;
        head?: never;
        patch?: never;
        trace?: never;
    };
}
export type webhooks = Record<string, never>;
export interface components {
    schemas: {
        /**
         * @description The `data` of an accepted batch, for the API spec. Counts events that were
         *     stored before too: the game can forget all of them.
         */
        Accepted: {
            accepted: number;
        };
        Bucket: {
            /** Format: int64 */
            count: number;
            /** Format: double */
            from: number;
            /** Format: int64 */
            players: number;
        };
        DailyStat: {
            date: string;
            /** Format: int64 */
            events: number;
            /**
             * Format: int64
             * @description Players seen for the first time.
             */
            new_players: number;
            /** Format: int64 */
            players: number;
            /**
             * Format: int64
             * @description Play time of all sessions.
             */
            seconds: number;
            /** Format: int64 */
            sessions: number;
        };
        DayCount: {
            /** Format: int64 */
            count: number;
            date: string;
        };
        /** @description A single analytics event reported by a game client. */
        Event: {
            app_version?: string | null;
            country?: string | null;
            event_type?: string;
            game_id?: string;
            os_version?: string | null;
            params?: unknown;
            platform?: string | null;
            player_id?: string;
            /**
             * Format: int32
             * @description The number of the event in its session: 1 or more, and rising. A number
             *     that is not above the last one was stored before, so it is skipped.
             */
            seq?: number | null;
            session_id?: string;
            /** Format: date-time */
            timestamp?: string | null;
        };
        /**
         * @description The request body accepted by `POST /api/v1/events`. Batch-level fields are
         *     rolled down onto every event in the batch.
         */
        EventBatch: {
            app_version?: string | null;
            country?: string | null;
            events?: components["schemas"]["Event"][];
            game_id: string;
            os_version?: string | null;
            platform?: string | null;
            player_id?: string;
            session_id?: string;
        };
        /** @description One event type, from `GET /api/v1/games/{game_id}/event-types/{event_type}`. */
        EventDetail: {
            daily: components["schemas"]["DayCount"][];
            event_type: string;
            params: components["schemas"]["ParamSummary"][];
            /**
             * Format: int64
             * @description Days that events are kept. 0 keeps them forever.
             */
            retention_days: number;
            /** @description How many events `params` is based on: the newest ones. */
            sampled: number;
        };
        EventTypeCount: {
            /** Format: int64 */
            count: number;
            event_type: string;
        };
        /** @description A registered game namespace. */
        Game: {
            /** Format: date-time */
            created_at: string;
            game_id: string;
            /** @description Keys that can write events for this game. */
            keys: string[];
            name: string;
        };
        /** @description The players of one game, from `GET /api/v1/stats`. Days are UTC. */
        GameStats: {
            /** Format: int64 */
            active_30days: number;
            /** Format: int64 */
            active_7days: number;
            /** Format: int64 */
            active_today: number;
            app_versions: components["schemas"]["PlayerShare"][];
            /** @description Every day of the range, oldest first. */
            daily_stats: components["schemas"]["DailyStat"][];
            game_id: string;
            /** @description The most common ones. */
            platforms: components["schemas"]["PlayerShare"][];
            /** @description After 1, 3, 7, 14 and 30 days. */
            retention: components["schemas"]["Retention"][];
            /**
             * Format: int64
             * @description Days that sessions are kept. 0 keeps them forever.
             */
            retention_days: number;
        };
        /** @description The `data` of the health check, for the API spec. */
        Health: {
            status: string;
        };
        NameCount: {
            /** Format: double */
            count: number;
            name: string;
        };
        /** @description The `data` of a new key, for the API spec. */
        NewKey: {
            key: string;
        };
        NumberSummary: {
            buckets: components["schemas"]["Bucket"][];
            /** Format: double */
            max: number;
            /** Format: double */
            mean: number;
            /** Format: double */
            median: number;
            /** Format: double */
            min: number;
            /**
             * Format: double
             * @description The size of each bucket. The last one also holds everything above it.
             */
            step: number;
            /** @description Every value is a whole number. */
            whole: boolean;
        };
        /** @description What one param contains. Usually only one of the three is filled. */
        ParamSummary: {
            name: string;
            numbers?: components["schemas"]["NumberSummary"] | null;
            /** @description For an object of numbers: the total of each key. */
            totals: components["schemas"]["NameCount"][];
            /** @description The most common texts or booleans, with how often they appear. */
            values: components["schemas"]["NameCount"][];
        };
        PlayerShare: {
            name: string;
            /** Format: int64 */
            players: number;
        };
        /** @description The uniform API envelope used by every endpoint. */
        Response: {
            data?: unknown;
            error?: string;
            message?: string;
            success: boolean;
        };
        /** @description Of `players` who started, `returned` played again exactly `day` days later. */
        Retention: {
            /** Format: int32 */
            day: number;
            /** Format: int64 */
            players: number;
            /** Format: int64 */
            returned: number;
        };
    };
    responses: never;
    parameters: never;
    requestBodies: never;
    headers: never;
    pathItems: never;
}
export type $defs = Record<string, never>;
export interface operations {
    ingest_events: {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        requestBody: {
            content: {
                "application/json": components["schemas"]["EventBatch"];
            };
        };
        responses: {
            /** @description Events accepted */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["Accepted"];
                    };
                };
            };
            /** @description Invalid body or missing fields */
            400: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Game key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The key belongs to another game */
            403: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Payload too large */
            413: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Too much data, wait for Retry-After seconds */
            429: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Took too long, no body */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content?: never;
            };
        };
    };
    list_games: {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description List of registered games */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["Game"][];
                    };
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Took too long, no body */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content?: never;
            };
        };
    };
    event_types: {
        parameters: {
            query?: {
                /** @description Days up to today (1-365, default 30) */
                days?: number;
            };
            header?: never;
            path: {
                /** @description Game identifier */
                game_id: string;
            };
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description Event types with their counts */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["EventTypeCount"][];
                    };
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Query timed out */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
        };
    };
    event_detail: {
        parameters: {
            query?: {
                /** @description Days up to today (1-365, default 30) */
                days?: number;
            };
            header?: never;
            path: {
                /** @description Game identifier */
                game_id: string;
                /** @description Event type */
                event_type: string;
            };
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description Days and params of the type */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["EventDetail"];
                    };
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Query timed out */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
        };
    };
    latest_events: {
        parameters: {
            query?: {
                /** @description Max events to return (1-500, default 50) */
                limit?: number;
            };
            header?: never;
            path: {
                /** @description Game identifier */
                game_id: string;
            };
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description Recent events for the game */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["Event"][];
                    };
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Query timed out */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
        };
    };
    create_key: {
        parameters: {
            query?: never;
            header?: never;
            path: {
                /** @description Letters, digits, '-', '_' or '.', at most 64 */
                game_id: string;
            };
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description The new key */
            201: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["NewKey"];
                    };
                };
            };
            /** @description Invalid game_id */
            400: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Took too long, no body */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content?: never;
            };
        };
    };
    delete_key: {
        parameters: {
            query?: never;
            header?: never;
            path: {
                /** @description Game identifier */
                game_id: string;
                /** @description The key to delete */
                key: string;
            };
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description Key deleted */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: Record<string, never>;
                    };
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The game has no such key */
            404: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Took too long, no body */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content?: never;
            };
        };
    };
    get_stats: {
        parameters: {
            query: {
                /** @description Game identifier */
                game_id: string;
                /** @description Days up to today (1-365, default 30) */
                days?: number;
            };
            header?: never;
            path?: never;
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description The players of the game */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["GameStats"];
                    };
                };
            };
            /** @description Missing game_id */
            400: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Admin key missing or wrong */
            401: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description The database failed */
            500: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
            /** @description Query timed out */
            504: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
        };
    };
    health: {
        parameters: {
            query?: never;
            header?: never;
            path?: never;
            cookie?: never;
        };
        requestBody?: never;
        responses: {
            /** @description Service healthy */
            200: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"] & {
                        data: components["schemas"]["Health"];
                    };
                };
            };
            /** @description Service degraded */
            503: {
                headers: {
                    [name: string]: unknown;
                };
                content: {
                    "application/json": components["schemas"]["Response"];
                };
            };
        };
    };
}
