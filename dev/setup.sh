#!/bin/sh
# Prepares a machine for working on the app: the build container, and one of each database for the
# tests. Nothing here is reachable from outside this machine. Safe to run again.
set -e
cd "$(dirname "$0")/.."
export MSYS_NO_PATHCONV=1
here=$(pwd -W 2>/dev/null || pwd)
docker build -q -t distrakkl-dev dev
docker network inspect d2-dev >/dev/null 2>&1 || docker network create d2-dev
have() { docker inspect "$1" >/dev/null 2>&1; }
have d2-build || docker run -d --name d2-build --network d2-dev -v "$here:/src" -v d2-target:/target -v d2-cargo:/usr/local/cargo/registry distrakkl-dev sleep infinity
have d2-pg || docker run -d --name d2-pg --network d2-dev --tmpfs /var/lib/postgresql/data -e POSTGRES_PASSWORD=test postgres:17-alpine
have d2-my || docker run -d --name d2-my --network d2-dev --tmpfs /var/lib/mysql -e MYSQL_ROOT_PASSWORD=test -e MYSQL_DATABASE=d2 mysql:8.4
have d2-maria || docker run -d --name d2-maria --network d2-dev --tmpfs /var/lib/mysql -e MARIADB_ROOT_PASSWORD=test -e MARIADB_DATABASE=d2 mariadb:11
docker start d2-build d2-pg d2-my d2-maria >/dev/null
echo "Ready. The databases need half a minute the first time. To remove it all:"
echo "  docker rm -f -v d2-app d2-build d2-pg d2-my d2-maria; docker volume rm d2-target d2-cargo; docker network rm d2-dev"
