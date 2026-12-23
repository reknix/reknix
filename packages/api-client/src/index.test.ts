import { expect, test } from "bun:test";
import { ApiError, createClient } from "./index";

/** A client whose server always gives this answer. */
function answering(body: string, status = 200) {
  const sent: { url: string; init?: RequestInit }[] = [];
  const fake = async (url: string | URL | Request, init?: RequestInit) => {
    sent.push({ url: String(url), init });
    return new Response(body, { status });
  };
  const client = createClient({
    baseUrl: "http://server",
    headers: { Authorization: "Bearer k" },
    fetch: fake as typeof fetch,
  });
  return { client, sent };
}

const failure = (promise: Promise<unknown>) => promise.then(() => undefined).catch((error: ApiError) => error);

test("it returns the data and sends the headers", async () => {
  const { client, sent } = answering('{"success":true,"data":{"key":"game_1"}}', 201);
  // Fails the type check when the spec no longer says what a new key looks like.
  const created: { key: string } = await client.createKey("a");
  expect(created.key).toBe("game_1");
  expect(sent[0].init).toMatchObject({ method: "POST", headers: { Authorization: "Bearer k" } });
});

test("an answer that is not JSON is an ApiError with the status", async () => {
  for (const status of [200, 502]) {
    const error = await failure(answering("<html>", status).client.listGames());
    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ status, message: `The server answered with status ${status}` });
  }
});

test("a refused key says why", async () => {
  const error = await failure(answering('{"success":false,"error":"admin key required"}', 401).client.listGames());
  expect(error).toMatchObject({ status: 401, message: "admin key required" });
});

test("names with a slash stay one part of the path", async () => {
  const { client, sent } = answering('{"success":true,"data":{}}');
  await client.eventDetail("a/b", "c/d?#", 7);
  await client.deleteKey("a/b", "k/1");
  await client.getStats("a/b&c", 7);
  expect(sent.map((call) => call.url)).toEqual([
    "http://server/api/v1/games/a%2Fb/event-types/c%2Fd%3F%23?days=7",
    "http://server/api/v1/games/a%2Fb/keys/k%2F1",
    "http://server/api/v1/stats?game_id=a%2Fb%26c&days=7",
  ]);
});
