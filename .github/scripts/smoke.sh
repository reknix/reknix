#!/bin/sh
# Starts a built image with a fresh PostgreSQL, sends one event and reads it back.
#   .github/scripts/smoke.sh <image>
set -eu
image=$1
here=http://localhost:8080
admin='Authorization: Bearer smoke-admin-key'

trap 'set +e; docker logs --tail 50 smoke-app; docker rm -fv smoke-app smoke-db >/dev/null; docker network rm smoke >/dev/null' EXIT
docker network create smoke >/dev/null
docker run -d --name smoke-db --network smoke \
	-e POSTGRES_USER=reknix -e POSTGRES_PASSWORD=smoke -e POSTGRES_DB=reknix postgres:18-alpine >/dev/null
# The server stops when there is no database. Over TCP: see compose.yaml.
tries=60
until docker exec smoke-db pg_isready -q -h 127.0.0.1 -U reknix; do
	tries=$((tries - 1))
	[ "$tries" -gt 0 ] || { echo "PostgreSQL did not start" >&2; exit 1; }
	sleep 1
done

docker run -d --name smoke-app --network smoke -p 127.0.0.1:8080:8080 -e ADMIN_KEY=smoke-admin-key \
	-e DATABASE_URL='postgres://reknix:smoke@smoke-db:5432/reknix?sslmode=disable' "$image" >/dev/null
curl -fsS --retry 60 --retry-delay 1 --retry-all-errors $here/health >/dev/null
key=$(curl -fsS -X POST -H "$admin" $here/api/v1/games/smoke/keys | jq -er .data.key)
curl -fsS $here/api/v1/events -H "X-Game-Key: $key" -H 'Content-Type: application/json' \
	-d '{"game_id":"smoke","player_id":"p","session_id":"s","events":[{"event_type":"smoke"}]}' >/dev/null
curl -fsS -H "$admin" "$here/api/v1/games/smoke/events?limit=1" | jq -e '.data[0].event_type == "smoke"' >/dev/null
echo "ok: $image starts, takes an event and gives it back"
