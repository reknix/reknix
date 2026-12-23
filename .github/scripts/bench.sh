#!/usr/bin/env bash
# Builds the server of two git refs from their own Dockerfile and measures both on
# this machine, taking turns, each run with a fresh PostgreSQL. A ref whose server
# knows event numbers (`seq`) is measured with and without them.
#   .github/scripts/bench.sh <base-ref> <head-ref>
# Needs Linux, Docker, k6, curl and jq, and ports 5432 and 8080 free.
# ROUNDS (5), VUS (32) and BATCHES (600 for each virtual user) change the size.
set -euo pipefail
base=$1
head=$2
rounds=${ROUNDS:-5}
export VUS=${VUS:-32} BATCHES=${BATCHES:-600}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
work=$(mktemp -d)
url=http://127.0.0.1:8080
admin='Authorization: Bearer bench-admin-key'

cleanup() {
	status=$?
	set +e
	[ "$status" -eq 0 ] || docker logs --tail 50 bench-app
	docker rm -fv bench-app bench-db >/dev/null 2>&1
	for side in base head; do git -C "$repo" worktree remove --force "$work/$side" 2>/dev/null; done
	rm -rf "$work"
}
trap cleanup EXIT

# The builds run at the same time, each with its own cargo caches.
declare -A label
variants=()
builds=()
for side in base head; do
	ref=${!side}
	sha=$(git -C "$repo" rev-parse --verify -q "$ref^{commit}" ||
		git -C "$repo" rev-parse --verify "origin/$ref^{commit}")
	git -C "$repo" worktree add -q --detach "$work/$side" "$sha"
	sed -i -E "s#type=cache,target=([^ ]+)#type=cache,id=bench-$side-\1,target=\1#g" "$work/$side/Dockerfile"
	label[$side]="$ref (${sha:0:7})"
	variants+=("$side:0")
	if grep -q 'pub seq:' "$work/$side/apps/api/src/model.rs"; then variants+=("$side:1"); fi
	docker build -q -t "bench:$side" "$work/$side" >"$work/$side.log" 2>&1 &
	builds+=("$! $side")
done
for build in "${builds[@]}"; do
	read -r pid side <<<"$build"
	wait "$pid" || { tail -n 60 "$work/$side.log"; exit 1; }
done

sql() { docker exec bench-db psql -qtAX -v ON_ERROR_STOP=1 -U postgres -c "$1"; }

load() { # <phase> <seq> <batches>
	PHASE=$1 SEQ=$2 BATCHES=$3 KEY=$key OUT=$work/load.json k6 run -q "$here/bench.js" >"$work/k6.log" 2>&1 ||
		{ cat "$work/k6.log"; exit 1; }
	jq -e '.failed == 0' "$work/load.json" >/dev/null || { echo "requests failed" >&2; cat "$work/k6.log"; exit 1; }
}

measure() { # <side> <seq>
	local i tries
	docker rm -fv bench-app bench-db >/dev/null 2>&1 || true
	# The data is in memory: the disk of a shared runner is too uneven to compare with.
	docker run -d --name bench-db -p 127.0.0.1:5432:5432 --tmpfs /var/lib/postgresql \
		-e POSTGRES_PASSWORD=bench postgres:18 >/dev/null
	tries=60
	until docker exec bench-db pg_isready -q -h 127.0.0.1 -U postgres; do
		tries=$((tries - 1))
		[ "$tries" -gt 0 ] || { echo "PostgreSQL did not start" >&2; exit 1; }
		sleep 1
	done
	docker run -d --name bench-app --network host -e ADMIN_KEY=bench-admin-key \
		-e DATABASE_URL='postgres://postgres:bench@127.0.0.1:5432/postgres?sslmode=disable' \
		-e LIMIT_IP_KB_PER_MINUTE=0 -e LIMIT_GAME_KB_PER_MINUTE=0 -e LIMIT_GAME_MB_PER_DAY=0 \
		"bench:$1" >/dev/null
	curl -fsS --retry 60 --retry-delay 1 --retry-all-errors $url/health >/dev/null
	key=$(curl -fsS -X POST -H "$admin" $url/api/v1/games/bench/keys | jq -er .data.key)

	load warmup "$2" 50
	sql CHECKPOINT
	before=$(sql 'SELECT count(*) FROM analytics.events')
	lsn=$(sql 'SELECT pg_current_wal_lsn()')
	load main "$2" "$BATCHES"
	wal=$(sql "SELECT pg_wal_lsn_diff(pg_current_wal_lsn(), '$lsn')")
	stored=$(($(sql 'SELECT count(*) FROM analytics.events') - before))
	expected=$((VUS * BATCHES * 20))
	[ "$stored" -eq "$expected" ] || { echo "$stored events stored, expected $expected" >&2; exit 1; }

	# The dashboard reads sessions, not events: add a month of history, the same for all.
	sql "INSERT INTO analytics.sessions (game_id, session_id, player_id, started_at, ended_at, events, platform, app_version)
		SELECT 'bench', 'old-' || i, 'old-player-' || i % 30000, at, at + interval '10 minutes', 20,
			(ARRAY['android', 'ios', 'linux', 'windows'])[1 + i % 4], '1.0.' || i % 5
		FROM generate_series(1, 150000) i, LATERAL (SELECT now() - make_interval(days => 1 + i % 29) AS at) t;
		INSERT INTO analytics.players (game_id, player_id, first_day, last_day)
		SELECT game_id, player_id, min(day), max(day) FROM analytics.sessions
		WHERE session_id LIKE 'old-%' GROUP BY 1, 2;"
	sql 'VACUUM ANALYZE analytics.sessions, analytics.players'
	for i in $(seq 11); do
		curl -fsS -o "$work/stats.json" -w '%{time_total}\n' -H "$admin" "$url/api/v1/stats?game_id=bench"
	done >"$work/times"
	jq -e '.success and (.data.daily_stats | length) == 30 and .data.active_30days >= 30000' "$work/stats.json" >/dev/null

	peak=$(awk '/^VmHWM/ {print $2}' "/proc/$(docker inspect -f '{{.State.Pid}}' bench-app)/status")
	jq -c --arg variant "$1:$2" --argjson wal "$wal" --argjson events "$stored" \
		--argjson stats "$(sort -n "$work/times" | sed -n 6p)" --argjson peak "$peak" \
		'{variant: $variant, rps, p50, p99, wal: ($wal / $events), mem: ($peak / 1024), stats: ($stats * 1000)}' \
		"$work/load.json" | tee -a "$work/results"
}

count=${#variants[@]}
for ((round = 0; round < rounds; round++)); do
	# Each round starts with another variant, so none is always first.
	for ((i = 0; i < count; i++)); do
		variant=${variants[(round + i) % count]}
		echo "round $((round + 1)): $variant"
		measure "${variant%:*}" "${variant#*:}"
	done
done

{
	echo "## Server speed"
	echo
	echo "Median (lowest to highest) of $rounds rounds, database in memory. $VUS senders, $((VUS * BATCHES)) batches of 20 events each run."
	echo "$(nproc) cores ($(lscpu | sed -n 's/^Model name: *//p')), $(awk '/^MemTotal/ {printf "%.0f", $2 / 1048576}' /proc/meminfo) GB, $(docker run --rm postgres:18 postgres --version)."
	echo
	echo "| Version | Requests/s | p50 ms | p99 ms | WAL bytes/event | Peak memory MB | Stats query ms |"
	echo "| --- | --- | --- | --- | --- | --- | --- |"
	for variant in "${variants[@]}"; do
		name=${label[${variant%:*}]}
		if [ "${variant#*:}" = 1 ]; then name="$name with seq"; fi
		jq -rs --arg variant "$variant" --arg name "$name" '
			map(select(.variant == $variant)) as $runs
			| def round1: . * 10 | round / 10;
			  def cell(f): [$runs[] | f] | sort
			    | (if length % 2 == 1 then .[length / 2 | floor] else (.[length / 2 - 1] + .[length / 2]) / 2 end) as $median
			    | "\($median | round1) (\(.[0] | round1) to \(.[-1] | round1))";
			  "| \($name) | \(cell(.rps)) | \(cell(.p50)) | \(cell(.p99)) | \(cell(.wal)) | \(cell(.mem)) | \(cell(.stats)) |"
		' "$work/results"
	done
} | tee "$work/summary.md"
cat "$work/summary.md" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
