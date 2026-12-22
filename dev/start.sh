#!/bin/sh
# Builds the app and runs it at http://localhost:8090 with the data folder /target/run/$1. APP and
# APP_PORT run another one beside it.
# Styles and scripts come from the source folder: after changing one, reloading the page is enough.
# With OLD_ENV set to the previous version's .env, its key is passed on without being printed, so
# that an app.db placed in that folder can be brought over. Further arguments go to docker run.
set -e
name=${1:?a name for the data folder}; shift
app=${APP:-d2-app} port=${APP_PORT:-8090}
if [ -n "$OLD_ENV" ]; then ENCRYPTION_KEY=$(sed -n 's/^ENCRYPTION_KEY=//p' "$OLD_ENV" | tr -d '"\r'\'); else ENCRYPTION_KEY=only-for-trying-things-on-this-machine; fi
export ENCRYPTION_KEY MSYS_NO_PATHCONV=1
docker exec -e RUST_BACKTRACE=0 d2-build sh -c "cargo rustc --profile quick -p distrakkl -- -C link-arg=-fuse-ld=lld 2>&1 | grep -E '^(error|warning: unused)' -A9; mkdir -p /target/run/$name; test -x /target/quick/distrakkl"
docker rm -f "$app" >/dev/null 2>&1 || true
docker run -d --name "$app" --network d2-dev -p "127.0.0.1:$port:8080" -v d2-target:/target -v "${SOURCE:-$(cd "$(dirname "$0")/.." && (pwd -W 2>/dev/null || pwd))}:/src:ro" -w /tmp \
  -e ENCRYPTION_KEY -e APP_URL="${APP_URL:-http://localhost:$port}" -e DATA_DIR="/target/run/$name" "$@" \
  distrakkl-dev /target/quick/distrakkl >/dev/null
sleep "${WAIT:-2}"; docker logs "$app" 2>&1 | tail -25
