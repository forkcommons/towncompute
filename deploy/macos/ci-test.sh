#!/usr/bin/env bash
# Install -> setup -> checks -> restart -> uninstall -> reinstall -> purge, on a
# throwaway macOS runner. Run as root from the workflow with the .pkg path:
#
#   sudo deploy/macos/ci-test.sh /path/to/towncompute_*.pkg
#
# Every fact is written as name=value to macos-result.txt (the workflow uploads
# it). Exits nonzero if any check failed. The caller must have a running
# Homebrew PostgreSQL 17 on 127.0.0.1:5432.

set -uo pipefail

PKG=${1:?usage: ci-test.sh <path-to.pkg>}
PKG=$(cd "$(dirname "$PKG")" && pwd)/$(basename "$PKG")
RESULT=${RESULT_FILE:-macos-result.txt}
BASE=http://127.0.0.1:8090
JAR=$(mktemp)
BODY=$(mktemp)
FAIL=0

ROOT="/Library/Application Support/TownCompute"
CONFIG_DIR=/usr/local/etc/towncompute
INSTALL_DIR=/usr/local/towncompute
USER_NAME=_towncompute
SERVICE_LABEL=org.towncompute.service
LUCID_LABEL=org.towncompute.lucid

: >"$RESULT"
record() { printf '%s=%s\n' "$1" "$2" >>"$RESULT"; }
pass() { record "$1" ok; }
fail() {
    record "$1" "FAIL $2"
    FAIL=1
}
check_eq() { if [ "$2" = "$3" ]; then pass "$1"; else fail "$1" "expected=[$3] actual=[$2]"; fi; }

wait_tcp() {
    local port=$1 i
    for ((i = 0; i < 150; i++)); do
        if nc -z 127.0.0.1 "$port" >/dev/null 2>&1; then
            return 0
        fi
        sleep 2
    done
    return 1
}

# Empty the body first: a request that cannot connect must not leave the body
# of an earlier response behind for the next check to read.
code() { : >"$BODY"; curl -s -o "$BODY" -w '%{http_code}' "$@"; }

launch_state() {
    launchctl print "system/$1" 2>&1 |
        awk -F'= ' '/^[[:space:]]*state = /{ print $2; exit }'
}

# The Homebrew server trusts local connections but you still have to name an
# existing role. Try the usual owners of the cluster.
pg_bin_dir() {
    local dirs="" prefix d
    if command -v brew >/dev/null 2>&1; then
        prefix=$(brew --prefix postgresql@17 2>/dev/null || true)
        [ -n "$prefix" ] && dirs="$dirs $prefix/bin"
        prefix=$(brew --prefix postgresql 2>/dev/null || true)
        [ -n "$prefix" ] && dirs="$dirs $prefix/bin"
    fi
    dirs="$dirs /opt/homebrew/opt/postgresql@17/bin /opt/homebrew/opt/postgresql/bin"
    dirs="$dirs /usr/local/opt/postgresql@17/bin /usr/local/opt/postgresql/bin"
    if command -v psql >/dev/null 2>&1; then
        dirs="$dirs $(dirname "$(command -v psql)")"
    fi
    for d in $dirs; do
        if [ -x "$d/psql" ]; then
            echo "$d"
            return 0
        fi
    done
    return 1
}

pg_superuser() {
    local bin=$1 candidates u
    candidates="postgres ${SUDO_USER:-} $(stat -f %Su /dev/console 2>/dev/null || true)"
    candidates="$candidates $(stat -f %Su /opt/homebrew/var/postgresql@17 2>/dev/null || true)"
    if command -v brew >/dev/null 2>&1; then
        candidates="$candidates $(stat -f %Su "$(brew --prefix 2>/dev/null)" 2>/dev/null || true)"
    fi
    candidates="$candidates root"
    for u in $candidates; do
        [ -n "$u" ] || continue
        if "$bin/psql" -h 127.0.0.1 -p 5432 -U "$u" -d postgres -tAc 'SELECT 1' >/dev/null 2>&1; then
            echo "$u"
            return 0
        fi
    done
    return 1
}

PG_BIN=$(pg_bin_dir || true)
PG_SUPER=$([ -n "$PG_BIN" ] && pg_superuser "$PG_BIN" || true)
pg_query() { "$PG_BIN/psql" -h 127.0.0.1 -p 5432 -U "$PG_SUPER" -tAq -d postgres -c "$1" 2>/dev/null || true; }

record tested_at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
record pkg "$(basename "$PKG")"
record pkg_sha256 "$(shasum -a 256 "$PKG" | cut -d' ' -f1)"
record pkg_name "$(basename "$PKG")"
record postgresql_bin "$PG_BIN"
record postgresql_superuser "$PG_SUPER"

# --- Install ----------------------------------------------------------------
if installer -pkg "$PKG" -target / >/tmp/tc-installer.log 2>&1; then
    pass install
else
    fail install "see /tmp/tc-installer.log"
fi
record installed_files "$(find "$INSTALL_DIR" -type f 2>/dev/null | wc -l | tr -d ' ')"
record installed_receipt "$(pkgutil --pkg-info org.towncompute.hub 2>&1 | head -n 2 | paste -sd' ' -)"

# --- Startup ----------------------------------------------------------------
if wait_tcp 8090; then pass port_8090_open; else fail port_8090_open "timeout after 300s"; fi
if wait_tcp 11435; then pass port_11435_open; else fail port_11435_open "timeout after 300s"; fi

check_eq launchd_lucid_state "$(launch_state "$LUCID_LABEL")" running
check_eq launchd_service_state "$(launch_state "$SERVICE_LABEL")" running
record lucid_log "$(tail -n 20 /Library/Logs/TownCompute/lucid.log 2>/dev/null | tr '\n' ' ' | cut -c1-400)"

# --- Pages ------------------------------------------------------------------
check_eq get_root "$(code "$BASE/")" 200
check_eq get_setup_page "$(code "$BASE/setup")" 200
check_eq get_health "$(code "$BASE/health")" 200

# --- Wizard step 1 (organization + first admin) -----------------------------
setup_code=$(code -c "$JAR" -H 'content-type: application/json' \
    -d '{"org_name":"CI Organization","name":"CI Admin","email":"admin@example.test","password":"correct-horse-battery-9"}' \
    "$BASE/setup")
check_eq setup_post "$setup_code" 200
record setup_body "$(tr -d '\n' <"$BODY" | cut -c1-200)"

# --- Admin: machines reachable ---------------------------------------------
machines_code=$(code -b "$JAR" "$BASE/admin/machines")
check_eq admin_machines_status "$machines_code" 200
if grep -q '"reachable":true' "$BODY"; then
    pass admin_machines_reachable
else
    fail admin_machines_reachable "body=$(tr -d '\n' <"$BODY" | cut -c1-200)"
fi

# --- Chat: a plain service error, never a 500 -------------------------------
chat_code=$(code -b "$JAR" -H 'content-type: application/json' \
    -d '{"model":"phi4-mini:latest","messages":[{"role":"user","content":"hello"}]}' \
    "$BASE/v1/chat/completions")
record chat_status "$chat_code"
record chat_body "$(tr -d '\n' <"$BODY" | cut -c1-300)"
if [ "$chat_code" = 500 ]; then
    fail chat_not_500 "status=500 body=$(tr -d '\n' <"$BODY" | cut -c1-200)"
elif [ "$chat_code" = 502 ] || [ "$chat_code" = 503 ]; then
    pass chat_not_500
else
    fail chat_not_500 "expected 502/503 for a missing model, got $chat_code"
fi

# --- Restart ----------------------------------------------------------------
restart_rc=0
launchctl kickstart -k "system/$SERVICE_LABEL" >/tmp/tc-restart.log 2>&1 || restart_rc=$?
check_eq restart_rc "$restart_rc" 0
if wait_tcp 8090; then pass restart_port_8090; else fail restart_port_8090 "timeout after 300s"; fi
check_eq after_restart_root "$(code "$BASE/")" 200
check_eq after_restart_lucid "$(launch_state "$LUCID_LABEL")" running

# --- Uninstall keeps data ---------------------------------------------------
key_before=$(sed -n 's/^TOWNCOMPUTE_KEY_ENC_KEY=//p' "$CONFIG_DIR/hub.env")
remove_rc=0
"$INSTALL_DIR/uninstall.sh" >/tmp/tc-uninstall.log 2>&1 || remove_rc=$?
check_eq remove_rc "$remove_rc" 0
if [ -d "$ROOT" ]; then pass data_kept_on_uninstall; else fail data_kept_on_uninstall "missing"; fi
if [ -f "$CONFIG_DIR/hub.env" ]; then pass config_kept_on_uninstall; else fail config_kept_on_uninstall "missing"; fi
record after_uninstall_service "$(launch_state "$SERVICE_LABEL")"
if [ -z "$(launch_state "$SERVICE_LABEL")" ]; then
    pass stopped_on_uninstall
else
    fail stopped_on_uninstall "still loaded"
fi
if [ ! -e "$INSTALL_DIR" ]; then pass programs_removed_on_uninstall; else fail programs_removed_on_uninstall "still present"; fi

# --- Reinstall reuses the data, the secrets and the admin account -----------
reinstall_rc=0
installer -pkg "$PKG" -target / >/tmp/tc-reinstall.log 2>&1 || reinstall_rc=$?
check_eq reinstall_rc "$reinstall_rc" 0
if wait_tcp 8090; then
    pass reinstall_port_8090
else
    record reinstall_states \
        "$(launch_state "$SERVICE_LABEL")/$(launch_state "$LUCID_LABEL")"
    tail -n 40 /Library/Logs/TownCompute/*.log >/tmp/tc-reinstall-log.log 2>&1 || true
    fail reinstall_port_8090 "timeout after 300s"
fi
check_eq after_reinstall_service "$(launch_state "$SERVICE_LABEL")" running
key_after=$(sed -n 's/^TOWNCOMPUTE_KEY_ENC_KEY=//p' "$CONFIG_DIR/hub.env")
check_eq secrets_kept_on_reinstall "$key_before" "$key_after"

# Setup must not be needed again: the JSON status route says so (no cookie
# needed), and the admin created before the reinstall can still sign in.
status_code=$(code "$BASE/setup/status")
check_eq setup_status_code "$status_code" 200
if grep -q '"needs_setup":false' "$BODY"; then
    pass after_reinstall_setup
else
    fail after_reinstall_setup "body=$(tr -d '\n' <"$BODY" | cut -c1-200)"
fi
login_code=$(code -c "$JAR" -H 'content-type: application/json' \
    -d '{"email":"admin@example.test","password":"correct-horse-battery-9"}' \
    "$BASE/auth/login")
check_eq admin_kept_on_reinstall "$login_code" 200

# --- Purge removes data, the user and the database --------------------------
purge_rc=0
"$INSTALL_DIR/uninstall.sh" --purge >/tmp/tc-purge.log 2>&1 || purge_rc=$?
check_eq purge_rc "$purge_rc" 0
if [ ! -e "$ROOT" ]; then pass data_removed_on_purge; else fail data_removed_on_purge "still present"; fi
if [ ! -e "$CONFIG_DIR" ]; then pass config_removed_on_purge; else fail config_removed_on_purge "still present"; fi
if dscl . -read "/Users/$USER_NAME" >/dev/null 2>&1; then
    fail user_removed_on_purge "still present"
else
    pass user_removed_on_purge
fi
db_left=$(pg_query "SELECT 1 FROM pg_database WHERE datname = 'towncompute'")
if [ -z "$db_left" ]; then pass database_removed_on_purge; else fail database_removed_on_purge "still present"; fi
role_left=$(pg_query "SELECT 1 FROM pg_roles WHERE rolname = 'towncompute'")
if [ -z "$role_left" ]; then pass role_removed_on_purge; else fail role_removed_on_purge "still present"; fi
if [ ! -e /Library/LaunchDaemons/org.towncompute.service.plist ]; then
    pass launchdaemons_removed_on_purge
else
    fail launchdaemons_removed_on_purge "still present"
fi

# --- Summary ----------------------------------------------------------------
if [ "$FAIL" -eq 0 ]; then
    record result pass
else
    record result fail
fi
rm -f "$JAR" "$BODY"
exit "$FAIL"
