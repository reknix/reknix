#!/bin/sh
# Installs reknix with Docker, sends events and reads them back. Needs curl and jq.
# Removes its containers and data at the end, so it refuses to run on a real install.
set -eu
cd "$(dirname "$0")/.."
if [ -f .env ]; then echo "found .env: this looks like a real install" >&2; exit 1; fi
trap 'docker compose logs --tail 30 reknix; docker compose down -v; rm -f .env' EXIT

game_key=
value() { sed -n "s/^$1=//p" .env; }
send() {
	curl -fsS "$1/api/v1/events" -H 'content-type: application/json' -H "x-game-key: $game_key" \
		-d '{"game_id":"docker","player_id":"p","session_id":"s","events":[{"event_type":"level_end"}]}' >/dev/null
}
total() {
	curl -fsS "$1/api/v1/stats?game_id=docker" -H "authorization: Bearer $(value ADMIN_KEY)" | jq '.data.daily_stats[-1].events'
}
expect() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: $2, expected $3"; exit 1; fi; }

here=http://localhost:8080
DOMAIN=localhost ./install.sh
expect "only the owner can read .env" "$(stat -c %a .env)" 600
curl -fsS $here/ | grep -q _app && echo "ok   the dashboard is inside"
game_key=$(curl -fsS -X POST $here/api/v1/games/docker/keys -H "authorization: Bearer $(value ADMIN_KEY)" | jq -r .data.key)
send $here
expect "an event arrives" "$(total $here)" 1
expect "reads need the admin key" "$(curl -s -o /dev/null -w '%{http_code}' "$here/api/v1/stats?game_id=docker")" 401

docker compose exec -T https true
curl() { command curl --insecure --retry 10 --retry-all-errors --retry-delay 1 "$@"; }
send https://localhost
expect "an event arrives over HTTPS" "$(total https://localhost)" 2
expect "HTTPS passes on the player's address" "$(docker compose exec -T reknix printenv TRUST_PROXY)" true

keys=$(cat .env)
docker compose down
./install.sh
expect "installing again keeps the keys" "$(cat .env)" "$keys"
expect "installing again keeps the data" "$(total $here)" 2
docker image ls ghcr.io/reknix/reknix --format 'image size {{.Size}}'
