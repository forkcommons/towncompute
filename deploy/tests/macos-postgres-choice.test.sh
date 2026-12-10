#!/bin/sh
# Which PostgreSQL a macOS hub uses, and the helpers around it. Extracts the
# marked block from towncompute-configure.sh and runs it; nothing is installed
# and no database is touched.
#
#   sh deploy/tests/macos-postgres-choice.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
configure=$here/../macos/towncompute-configure.sh
failures=0

check() {
    if [ "$3" = "$2" ]; then
        echo "ok - $1"
    else
        echo "not ok - $1"
        echo "  expected: $2"
        echo "  actual:   $3"
        failures=$((failures + 1))
    fi
}

block=$(sed -n '/^# --- PostgreSQL choice and control (deploy\/tests\/macos-postgres-choice.test.sh runs this) ---$/,/^# --- end PostgreSQL choice and control ---$/p' "$configure")
[ -n "$block" ] || { echo "not ok - PostgreSQL choice block found"; exit 1; }
eval "$block"

# pg_choose SAVED_DATABASE_URL SAVED_BUNDLED PGDATA_EXISTS BUNDLE_INSTALLED
URL='postgres://towncompute:x@127.0.0.1:5432/towncompute'
check "a new hub uses the bundled PostgreSQL" bundled "$(pg_choose '' '' 0 1)"
check "a new hub uses it even if Homebrew PostgreSQL runs on the computer" bundled "$(pg_choose '' '' 0 1)"
check "a hub saved on the bundled cluster keeps it" bundled "$(pg_choose "$URL" 1 1 1)"
check "bundled data without a marker still counts as bundled" bundled "$(pg_choose "$URL" '' 1 1)"
check "an upgraded hub on another PostgreSQL keeps that database" external "$(pg_choose "$URL" '' 0 1)"
check "the other database is kept when the bundled server is absent" external "$(pg_choose "$URL" '' 0 0)"
check "a new hub without the bundled server falls back to a found PostgreSQL" external "$(pg_choose '' '' 0 0)"

check "port of a database URL" 5432 "$(pg_url_port "$URL")"
check "port 5545 of a database URL" 5545 "$(pg_url_port 'postgres://towncompute:abc123@127.0.0.1:5545/towncompute')"
check "a URL without a port gives nothing" "" "$(pg_url_port 'postgres://towncompute:x@localhost/towncompute')"
check "no URL gives nothing" "" "$(pg_url_port '')"

# No Homebrew instruction text in the macOS install files.
brew_lines=$(grep -n 'brew install\|brew services' "$here/../macos/towncompute-configure.sh" "$here/../macos/scripts/postinstall" "$here/../macos/README.md" 2>/dev/null || true)
check "no 'brew install' or 'brew services' instruction in the configure script, postinstall or README" "" "$brew_lines"

# The job file runs the bundled server in the foreground as the service account.
plist=$here/../macos/launchd/org.towncompute.postgres.plist
check "postgres job runs as _towncompute" 1 "$(grep -c '<string>_towncompute</string>' "$plist" | awk '{ print ($1 >= 2) }')"
check "postgres job runs the bundled postgres" 1 "$(grep -c '/usr/local/towncompute/postgres/bin/postgres' "$plist")"
check "postgres job keeps its data under the TownCompute data folder" 1 \
    "$(grep -c 'Library/Application Support/TownCompute/pgdata' "$plist")"

if [ "$failures" -ne 0 ]; then
    echo "$failures PostgreSQL choice check(s) failed"
    exit 1
fi
echo "all PostgreSQL choice checks passed"
