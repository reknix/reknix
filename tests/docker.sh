#!/bin/sh
# Installs reknix with Docker, sends events and reads them back. Needs curl, jq and openssl.
# Works in its own Compose project, so the data of a real install is never touched.
set -eu
cd "$(dirname "$0")/.."
if [ -f .env ]; then echo "found .env: this looks like a real install" >&2; exit 1; fi
if [ -f reknix.dump ]; then echo "found reknix.dump: move your backup away first" >&2; exit 1; fi

# Shell variables win over compose.yaml and .env.
export COMPOSE_PROJECT_NAME=reknix-test REKNIX_VERSION=test
unset ADMIN_KEY DB_PASSWORD API_KEY DOMAIN LISTEN COMPOSE_PROFILES COMPOSE_FILE TRUST_PROXY STORAGE_ENDPOINT

# Compose needs both keys to be set, even to remove things.
remove() { ADMIN_KEY=x DB_PASSWORD=x docker compose --profile https down -v --remove-orphans; }
remove # what an interrupted run left behind
tmp=$(mktemp -d)
trap 'set +e; docker compose logs --tail 30 reknix; remove; docker image rm ghcr.io/reknix/reknix:test >/dev/null; rm -rf .env reknix.dump reknix.dump.part "$tmp"' EXIT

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
endpoint=http://archive.invalid:9000
expect "the archive setting reaches the server" \
	"$(STORAGE_ENDPOINT=$endpoint docker compose config --format json | jq -r .services.reknix.environment.STORAGE_ENDPOINT)" $endpoint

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

# Backup and restore: the commands of README.md, keep them the same.
docker compose exec -T db pg_dump -U reknix -Fc reknix >reknix.dump.part && mv reknix.dump.part reknix.dump
send $here
expect "an event arrives after the backup" "$(total $here)" 3
docker compose stop reknix
docker compose exec -T db dropdb -U reknix --force reknix
docker compose exec -T db createdb -U reknix reknix
docker compose exec -T db pg_restore -U reknix -d reknix --single-transaction <reknix.dump
docker compose up -d --wait
expect "a restore brings back the backup" "$(total $here)" 2
send $here
expect "events arrive after a restore" "$(total $here)" 3

# A lost .env: no new password, and the printed steps must work.
docker compose down
rm .env
if ./install.sh >"$tmp/out" 2>&1; then echo "FAIL install.sh went on without the old password"; exit 1; fi
expect "a lost .env is not replaced" "$([ -f .env ] && echo written || echo missing)" missing
sed -n '/^Without a copy/,/^With a domain/s/^  //p' "$tmp/out" >"$tmp/recover.sh"
sh -eu "$tmp/recover.sh"
expect "the printed steps keep the data" "$(total $here)" 3
docker image ls ghcr.io/reknix/reknix:test --format 'image size {{.Size}}'
