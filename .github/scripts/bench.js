// The load of bench.sh: batches of 20 events from many sessions, at a fixed concurrency.
// Each virtual user owns its sessions and sends one batch at a time, so the event
// numbers of a session only rise.
import { check } from "k6";
import exec from "k6/execution";
import http from "k6/http";

const VUS = Number(__ENV.VUS);
const BATCHES = Number(__ENV.BATCHES); // of each virtual user
const SESSIONS = 50; // of each virtual user
const SIZE = 20;
const SEQ = __ENV.SEQ === "1";

export const options = {
  scenarios: { load: { executor: "per-vu-iterations", vus: VUS, iterations: BATCHES, maxDuration: "5m" } },
  summaryTrendStats: ["med", "p(99)"],
};

export default function () {
  const turn = exec.vu.iterationInScenario;
  const session = `${__ENV.PHASE}-${exec.vu.idInTest}-${turn % SESSIONS}`;
  const sent = Math.floor(turn / SESSIONS) * SIZE;
  const events = [];
  for (let i = 1; i <= SIZE; i++) {
    const event = { event_type: "level_end", params: { level: i, score: 1000 + i, won: true } };
    if (SEQ) event.seq = sent + i;
    events.push(event);
  }
  const body = JSON.stringify({
    game_id: "bench",
    session_id: session,
    player_id: `player-${session}`,
    platform: "linux",
    app_version: "1.0.0",
    events,
  });
  const headers = { "Content-Type": "application/json", "X-Game-Key": __ENV.KEY };
  check(http.post("http://127.0.0.1:8080/api/v1/events", body, { headers }), { stored: (r) => r.status === 200 });
}

export function handleSummary(data) {
  const { http_reqs, http_req_duration, http_req_failed } = data.metrics;
  return {
    [__ENV.OUT]: JSON.stringify({
      rps: http_reqs.values.rate,
      p50: http_req_duration.values.med,
      p99: http_req_duration.values["p(99)"],
      failed: http_req_failed.values.rate,
    }),
  };
}
