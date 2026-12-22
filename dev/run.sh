#!/bin/sh
# Runs a command in the build container, for example: dev/run.sh cargo test
MSYS_NO_PATHCONV=1 exec docker exec -e RUST_BACKTRACE=0 -e TEST_DATABASES="postgres://postgres:test@d2-pg/postgres mysql://root:test@d2-my/d2 mariadb://root:test@d2-maria/d2" d2-build "$@"
