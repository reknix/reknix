#!/bin/sh
# Starts reknix with Docker. Safe to run again: existing keys and data stay.
#   ./install.sh                         on port 8080
#   DOMAIN=stats.example.com ./install.sh   with HTTPS (ports 80 and 443)
set -eu
cd "$(dirname "$0")"

if ! docker compose version >/dev/null 2>&1; then
	echo "Docker with Compose is needed: https://docs.docker.com/engine/install/" >&2
	exit 1
fi

key() { od -An -N24 -tx1 /dev/urandom | tr -d ' \n'; }

if [ ! -f .env ]; then
	(
		umask 077
		{
			echo "# Goes into your games. It can only write events."
			echo "API_KEY=$(key)"
			echo "# Opens the dashboard. Keep it private."
			echo "ADMIN_KEY=$(key)"
			echo "DB_PASSWORD=$(key)"
			if [ -n "${DOMAIN:-}" ]; then
				echo "DOMAIN=$DOMAIN"
				echo "COMPOSE_PROFILES=https"
				echo "# Only the HTTPS service can be reached from outside."
				echo "LISTEN=127.0.0.1:8080"
			fi
		} >.env
	)
	echo "Created .env with new keys."
elif [ -n "${DOMAIN:-}" ] && ! grep -qx "DOMAIN=$DOMAIN" .env; then
	echo ".env already exists. Set DOMAIN, COMPOSE_PROFILES=https and LISTEN=127.0.0.1:8080 in it." >&2
	exit 1
fi

docker compose up -d --wait

domain=$(sed -n 's/^DOMAIN=//p' .env)
url=http://localhost:8080
[ -z "$domain" ] || url=https://$domain
echo
echo "reknix is running: $url"
echo "The keys are in $(pwd)/.env"
