#!/bin/sh
# Start the AI engine that hub.env names, with the options this script gets.
#
#   TOWNCOMPUTE_ENGINE=own    TownCompute's own engine (new, for tests)
#   anything else, or absent  LUCID, the normal engine
#
# Both read the same options. All computers of one group must use the same
# engine. systemd (Linux) and launchd (macOS) run this script.
set -eu
install_dir=$(cd -- "$(dirname -- "$0")/.." && pwd)
if [ "${TOWNCOMPUTE_ENGINE:-}" = own ]; then
    exec "$install_dir/service/towncompute-service" engine "$@"
fi
exec "$install_dir/lucid/lucidd" "$@"
