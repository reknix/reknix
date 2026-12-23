#!/bin/sh
# Starts reknix with Docker. Safe to run again: existing keys and data stay.
#   ./install.sh                             reachable from this server only
#   LISTEN=8080 ./install.sh                 port 8080, for a trusted network
#   DOMAIN=stats.example.com ./install.sh    with HTTPS (ports 80 and 443)
# LISTEN only counts on the first run. After that, change it in .env.
set -eu
cd "$(dirname "$0")"

if ! docker compose version >/dev/null 2>&1; then
	echo "Docker with Compose is needed: https://docs.docker.com/engine/install/" >&2
	exit 1
fi

key() { od -An -N24 -tx1 /dev/urandom | tr -d ' \n'; }

if [ ! -f .env ]; then
	# Without an answer from Docker, we cannot know if a database exists.
	if ! docker info >/dev/null 2>&1; then
		echo "Cannot reach Docker. Is it running, and may this user use it?" >&2
		exit 1
	fi
	# PostgreSQL keeps the password it was created with.
	volume=${COMPOSE_PROJECT_NAME:-reknix}_db
	if docker volume inspect "$volume" >/dev/null 2>&1; then
		cat >&2 <<EOF
Found the database volume $volume, but no .env.
A new password would not open that database, so nothing was changed.

To keep the data, put your copy of .env back in $(pwd) and run ./install.sh again.

Without a copy, make new keys and give the database the new password:
  (umask 077; printf 'ADMIN_KEY=%s\nDB_PASSWORD=%s\nLISTEN=127.0.0.1:8080\n' "\$(openssl rand -hex 24)" "\$(openssl rand -hex 24)" >.env)
  . ./.env
  docker compose up -d --wait db
  docker compose exec -T db psql -U reknix -c "ALTER ROLE reknix PASSWORD '\$DB_PASSWORD'"
  ./install.sh
With a domain, add DOMAIN=your.domain and COMPOSE_PROFILES=https to .env before ./install.sh.

To DELETE ALL DATA and start fresh:
  ADMIN_KEY=x DB_PASSWORD=x docker compose down
  docker volume rm $volume
  ./install.sh
EOF
		exit 1
	fi
	(
		umask 077
		{
			echo "# Opens the dashboard. Keep it private."
			echo "ADMIN_KEY=$(key)"
			echo "DB_PASSWORD=$(key)"
			if [ -n "${DOMAIN:-}" ]; then
				echo "DOMAIN=$DOMAIN"
				echo "COMPOSE_PROFILES=https"
			fi
			echo "# Where port 8080 is open. 127.0.0.1 means this server only."
			echo "LISTEN=${LISTEN:-127.0.0.1:8080}"
		} >.env
	)
	echo "Created .env with new keys."
elif [ -n "${DOMAIN:-}" ] && ! grep -qx "DOMAIN=$DOMAIN" .env; then
	echo ".env already exists. Set DOMAIN, COMPOSE_PROFILES=https and LISTEN=127.0.0.1:8080 in it." >&2
	exit 1
fi

# Build what is checked out. REKNIX_VERSION in .env picks a published image instead.
build=--build
if grep -q '^REKNIX_VERSION=.' .env; then build=--no-build; fi
docker compose up -d "$build" --wait

domain=$(sed -n 's/^DOMAIN=//p' .env)
# As in Compose, a shell variable wins over .env.
listen=${LISTEN:-$(sed -n 's/^LISTEN=//p' .env)}
listen=${listen:-8080}
port=${listen##*:}
echo
if [ -n "$domain" ]; then
	echo "reknix is running: https://$domain"
else
	case $listen in
	127.0.0.1:* | localhost:* | "[::1]:"*)
		echo "reknix is running: http://localhost:$port (from this server only)"
		echo "From your computer, run: ssh -L $port:localhost:$port <this server>"
		echo "and open http://localhost:$port there."
		;;
	0.0.0.0:* | "[::]:"*) echo "reknix is running: http://<this server>:$port" ;;
	*:*) echo "reknix is running: http://$listen" ;;
	*) echo "reknix is running: http://<this server>:$port" ;;
	esac
fi
echo "Sign in with the ADMIN_KEY from $(pwd)/.env, then add your game to get its key."
