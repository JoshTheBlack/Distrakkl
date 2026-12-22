#!/bin/sh
# Fills a fresh database from a copy of an old one: dev/import.sh /target/old.db sqlite:/target/new.db
# The old key is read from the file named by OLD_ENV and passed on without being printed.
set -e
key=$(sed -n 's/^ENCRYPTION_KEY=//p' "${OLD_ENV:?}" | tr -d '"\r'\')
export ENCRYPTION_KEY="$key"
MSYS_NO_PATHCONV=1 exec docker exec -e ENCRYPTION_KEY d2-build /target/release/distrakkl import "$1" "$2"
