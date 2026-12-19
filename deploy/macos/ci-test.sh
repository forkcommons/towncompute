#!/usr/bin/env bash
# Install -> setup -> checks -> restart -> uninstall -> reinstall -> purge, on a
# throwaway macOS runner. Run as root from the workflow with the .pkg path:
#
#   sudo deploy/macos/ci-test.sh /path/to/TownCompute-*.pkg
#
# Every fact is written as name=value to macos-result.txt (the workflow uploads
# it). Exits nonzero if any check failed. The runner must NOT have a PostgreSQL
# server on 127.0.0.1:5432: the hub installs with the PostgreSQL that ships in
# the package (this script fails if it finds another server answering there).

set -uo pipefail

PKG=${1:?usage: ci-test.sh <path-to.pkg>}
PKG=$(cd "$(dirname "$PKG")" && pwd)/$(basename "$PKG")
RESULT=${RESULT_FILE:-macos-result.txt}
# The dashboard and LUCID ports are chosen by the installer; they start at the
# defaults and move when another program holds one. BASE and the port checks
# read the chosen values from hub.env after each install.
LUCID_PORT=11435
DASHBOARD_PORT=8090
BASE=http://127.0.0.1:8090
JAR=$(mktemp)
BODY=$(mktemp)
FAIL=0
BUSY_LUCID_PID=
BUSY_DASH_PID=
MODEL_HTTP_PID=

cleanup() {
    [ -n "$BUSY_LUCID_PID" ] && kill "$BUSY_LUCID_PID" 2>/dev/null || true
    [ -n "$BUSY_DASH_PID" ] && kill "$BUSY_DASH_PID" 2>/dev/null || true
    [ -n "$MODEL_HTTP_PID" ] && kill "$MODEL_HTTP_PID" 2>/dev/null || true
    rm -f "$JAR" "$BODY"
}
trap cleanup EXIT

ROOT="/Library/Application Support/TownCompute"
CONFIG_DIR=/usr/local/etc/towncompute
INSTALL_DIR=/usr/local/towncompute
USER_NAME=_towncompute
SERVICE_LABEL=org.towncompute.service
LUCID_LABEL=org.towncompute.lucid
SEARXNG_LABEL=org.towncompute.searxng
PG_LABEL=org.towncompute.postgres

# The installer and towncompute-configure write the chosen ports to hub.env.
# Read them after every install, restart and conversion: the helper conversion
# can move them, so a fixed port would wait on a program that is not there.
hub_env_value() { sed -n "s/^$1=//p" "$CONFIG_DIR/hub.env" 2>/dev/null | head -n 1; }
read_ports() {
    local lucid dashboard
    lucid=$(hub_env_value LUCIDD_PORT)
    dashboard=$(hub_env_value BIND_ADDR)
    dashboard=${dashboard##*:}
    # A helper's hub.env has no BIND_ADDR: keep the last known dashboard port
    # so the check still looks at the port that must now be closed.
    if [ -n "$lucid" ]; then LUCID_PORT=$lucid; fi
    if [ -n "$dashboard" ]; then DASHBOARD_PORT=$dashboard; fi
    BASE=http://127.0.0.1:$DASHBOARD_PORT
}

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

# The hub brings its own PostgreSQL. The package must work on a computer with
# no PostgreSQL server running, so stop here if one is answering on 5432 or on
# the bundled port: the result would not prove the bundled server works.
# Starting values only; the bundled server is found through hub.env after the install.
PG_BIN=$INSTALL_DIR/postgres/bin
pg_up() { [ -x "$1/pg_isready" ] && "$1/pg_isready" -q -h 127.0.0.1 -p "$2" >/dev/null 2>&1; }
if lsof -nP -iTCP:5432 -sTCP:LISTEN >/dev/null 2>&1 || lsof -nP -iTCP:5545 -sTCP:LISTEN >/dev/null 2>&1; then
    echo "ci-test: a program already listens on 5432 or 5545; this test needs a computer with no PostgreSQL" >&2
    record preflight_no_postgresql "FAILED: port 5432 or 5545 in use"
    exit 2
fi
record preflight_no_postgresql ok
# A bundled-server query: runs psql from the package with the saved superuser password.
pg_query() {
    PGPASSWORD=$(hub_env_value PG_SUPERUSER_PASSWORD) "$PG_BIN/psql" -h 127.0.0.1 -p "$(hub_env_value PGPORT)" \
        -U postgres -tAq -d postgres -c "$1" 2>/dev/null || true
}

record tested_at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
record pkg "$(basename "$PKG")"
record pkg_sha256 "$(shasum -a 256 "$PKG" | cut -d' ' -f1)"
record pkg_name "$(basename "$PKG")"
record postgresql_bin "$PG_BIN"

# --- Busy default ports -----------------------------------------------------
# A program that is not TownCompute already listens on the default ports. The
# installer must move to the next free ones and leave these listeners alone.
python3 -m http.server 11435 --bind 127.0.0.1 >/tmp/tc-busy-lucid.log 2>&1 &
BUSY_LUCID_PID=$!
python3 -m http.server 8090 --bind 0.0.0.0 >/tmp/tc-busy-dashboard.log 2>&1 &
BUSY_DASH_PID=$!
sleep 2
if kill -0 "$BUSY_LUCID_PID" 2>/dev/null; then pass busy_lucid_listener_started; else fail busy_lucid_listener_started "python3 http.server on 11435 did not start"; fi
if kill -0 "$BUSY_DASH_PID" 2>/dev/null; then pass busy_dashboard_listener_started; else fail busy_dashboard_listener_started "python3 http.server on 8090 did not start"; fi

# --- Install ----------------------------------------------------------------
if installer -pkg "$PKG" -target / >/tmp/tc-installer.log 2>&1; then
    pass install
else
    fail install "see /tmp/tc-installer.log"
fi
record installed_files "$(find "$INSTALL_DIR" -type f 2>/dev/null | wc -l | tr -d ' ')"
record installed_receipt "$(pkgutil --pkg-info org.towncompute.hub 2>&1 | head -n 2 | paste -sd' ' -)"

# --- Chosen ports -----------------------------------------------------------
# Read the ports the installer picked with 11435 and 8090 already busy.
read_ports
record lucid_port "$LUCID_PORT"
record dashboard_port "$DASHBOARD_PORT"
check_eq busy_lucid_moved "$LUCID_PORT" 11436
check_eq busy_dashboard_moved "$DASHBOARD_PORT" 8091

# --- Startup ----------------------------------------------------------------
if wait_tcp "$DASHBOARD_PORT"; then pass port_dashboard_open; else fail port_dashboard_open "timeout after 300s"; fi
if wait_tcp "$LUCID_PORT"; then pass port_lucid_open; else fail port_lucid_open "timeout after 300s"; fi
# The dummy programs are still running: the installer left them alone.
if kill -0 "$BUSY_LUCID_PID" 2>/dev/null; then pass busy_lucid_listener_alive; else fail busy_lucid_listener_alive "the listener on 11435 was killed"; fi
if kill -0 "$BUSY_DASH_PID" 2>/dev/null; then pass busy_dashboard_listener_alive; else fail busy_dashboard_listener_alive "the listener on 8090 was killed"; fi
kill "$BUSY_LUCID_PID" "$BUSY_DASH_PID" 2>/dev/null || true
BUSY_LUCID_PID=
BUSY_DASH_PID=

check_eq launchd_lucid_state "$(launch_state "$LUCID_LABEL")" running
check_eq launchd_service_state "$(launch_state "$SERVICE_LABEL")" running

# --- Bundled PostgreSQL (no Homebrew, no hand step) -------------------------
check_eq launchd_postgres_state "$(launch_state "$PG_LABEL")" running
check_eq hub_env_pg_bundled "$(hub_env_value TOWNCOMPUTE_PG_BUNDLED)" 1
check_eq hub_env_pg_port "$(hub_env_value PGPORT)" 5545
case "$(hub_env_value DATABASE_URL)" in
postgres://towncompute:*@127.0.0.1:5545/towncompute) pass hub_env_database_url ;;
*) fail hub_env_database_url "unexpected DATABASE_URL (password hidden)" ;;
esac
if pg_up "$PG_BIN" 5545; then pass bundled_postgres_answers; else fail bundled_postgres_answers "pg_isready failed on 5545"; fi
check_eq bundled_postgres_arch "$(lipo -archs "$PG_BIN/postgres" 2>&1)" arm64
check_eq bundled_postgres_version "$("$PG_BIN/postgres" --version 2>&1 | awk '{ print $3 }')" 17.6
record bundled_postgres_codesign "$(codesign -dv "$PG_BIN/postgres" 2>&1 | grep -E 'Signature|Authority|flags' | paste -sd' ' -)"
check_eq bundled_postgres_data_owner "$(stat -f %Su "$ROOT/pgdata")" "$USER_NAME"
check_eq bundled_postgres_data_mode "$(stat -f %Lp "$ROOT/pgdata")" 700
# Loopback only: the database must not be reachable from the network.
pg_listen=$(lsof -nP -iTCP:5545 -sTCP:LISTEN 2>/dev/null | awk 'NR > 1 { print $9 }' | sort -u | paste -sd, -)
check_eq bundled_postgres_listens_on_loopback_only "$pg_listen" 127.0.0.1:5545
check_eq bundled_postgres_database "$(pg_query "SELECT datname FROM pg_database WHERE datname = 'towncompute'")" towncompute
# The service answers because it reached its database through DATABASE_URL.
check_eq postgres_health "$(code "$BASE/health")" 200

# --- Bundled web search (SearXNG) ------------------------------------------
# The hub runs its own SearXNG on loopback from the bundled Python. It must
# answer a JSON search, and stopping it must leave no bundled Python behind.
SEARXNG_PORT=$(hub_env_value TOWNCOMPUTE_SEARXNG_PORT)
[ -n "$SEARXNG_PORT" ] || SEARXNG_PORT=18888
record searxng_port "$SEARXNG_PORT"
check_eq launchd_searxng_state "$(launch_state "$SEARXNG_LABEL")" running
if wait_tcp "$SEARXNG_PORT"; then pass searxng_port_open; else fail searxng_port_open "timeout after 300s"; fi
searxng_pid=$(launchctl print "system/$SEARXNG_LABEL" 2>/dev/null |
    awk -F'= ' '/^[[:space:]]*pid = /{ print $2; exit }')
searxng_cmd=$(ps -p "${searxng_pid:-0}" -o command= 2>/dev/null || true)
record searxng_command "$(printf '%s' "$searxng_cmd" | cut -c1-200)"
case "$searxng_cmd" in
/usr/local/towncompute/searxng/python/*) pass searxng_bundled_python ;;
*) fail searxng_bundled_python "command=[$searxng_cmd]" ;;
esac
check_eq searxng_search_status \
    "$(code "http://127.0.0.1:$SEARXNG_PORT/search?q=test&format=json")" 200
if grep -q '"results"' "$BODY"; then
    pass searxng_search_results
else
    fail searxng_search_results "body=$(tr -d '\n' <"$BODY" | cut -c1-200)"
fi
check_eq hub_env_search_url "$(hub_env_value TOWNCOMPUTE_SEARCH_URL)" \
    "http://127.0.0.1:$SEARXNG_PORT"
launchctl bootout "system/$SEARXNG_LABEL" >/dev/null 2>&1 || true
searxng_left=-1
i=0
while [ "$i" -lt 20 ]; do
    searxng_left=$(ps -axo command= 2>/dev/null |
        awk '$1 ~ /^\/usr\/local\/towncompute\/searxng\/python\// { n++ } END { print n + 0 }')
    [ "$searxng_left" = 0 ] && break
    i=$((i + 1))
    sleep 1
done
check_eq searxng_no_process_after_stop "$searxng_left" 0
launchctl bootstrap system "/Library/LaunchDaemons/org.towncompute.searxng.plist" >/dev/null 2>&1 || true
record lucid_log "$(tail -n 20 /Library/Logs/TownCompute/lucid.log 2>/dev/null | tr '\n' ' ' | cut -c1-400)"

# The installer's hardware check saved plain advice for the dashboard.
HW_CHECK="$ROOT/data/hardware-check.json"
if [ -f "$HW_CHECK" ]; then pass hardware_check_saved; else fail hardware_check_saved "missing $HW_CHECK"; fi
hw_role=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("role",""))' "$HW_CHECK" 2>/dev/null || true)
hw_advice=$(python3 -c 'import json,sys; print(" | ".join(json.load(open(sys.argv[1])).get("advice",[])))' "$HW_CHECK" 2>/dev/null || true)
hw_memory=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("total_memory_bytes",0))' "$HW_CHECK" 2>/dev/null || true)
record hardware_check_role "$hw_role"
record hardware_check_advice "$hw_advice"
record hardware_check_memory "$hw_memory"
if [ "$hw_role" = 'Good main hub' ] || [ "$hw_role" = 'Good helper' ]; then
    pass hardware_check_role_valid
else
    fail hardware_check_role_valid "role=[$hw_role]"
fi
if [ "${hw_memory:-0}" -gt 0 ]; then
    pass hardware_check_memory_read
else
    fail hardware_check_memory_read "total_memory_bytes=[$hw_memory]"
fi

# LUCID must report the shipped engine as ready. It reads the binary from
# node.toml (--node-config), not from the --llama-server-binary flag.
LUCID_TOKEN_FILE="$ROOT/lucid/identity.key.control-token"
lucid_token=""
[ -f "$LUCID_TOKEN_FILE" ] && lucid_token=$(cat "$LUCID_TOKEN_FILE")
lucid_api() {
    curl -s --max-time 20 -H "Authorization: Bearer $lucid_token" \
        "http://127.0.0.1:$LUCID_PORT/api/lucid$1" 2>/dev/null || true
}
hub_runtime=$(lucid_api /runtime)
hub_runtime_status=$(printf '%s' "$hub_runtime" |
    sed -n 's/.*"runtime"[^}]*"status"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
record lucid_runtime_status "$hub_runtime_status"
if [ "$hub_runtime_status" = ready ]; then
    pass lucid_runtime_ready
else
    fail lucid_runtime_ready "status=[$hub_runtime_status] body=$(printf '%s' "$hub_runtime" | cut -c1-200)"
fi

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
chat_code=$(code -b "$JAR" -H 'content-type: application/json' -H "Origin: $BASE" \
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
read_ports
if wait_tcp "$DASHBOARD_PORT"; then pass restart_port_dashboard; else fail restart_port_dashboard "timeout after 300s"; fi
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
if [ -z "$(launch_state "$PG_LABEL")" ]; then
    pass postgres_stopped_on_uninstall
else
    fail postgres_stopped_on_uninstall "still loaded"
fi
if [ -f "$ROOT/pgdata/PG_VERSION" ]; then pass postgres_data_kept_on_uninstall; else fail postgres_data_kept_on_uninstall "missing"; fi
if lsof -nP -iTCP:5545 -sTCP:LISTEN >/dev/null 2>&1; then
    fail postgres_port_closed_on_uninstall "5545 still listening"
else
    pass postgres_port_closed_on_uninstall
fi
if [ -z "$(launch_state "$SEARXNG_LABEL")" ]; then
    pass searxng_stopped_on_uninstall
else
    fail searxng_stopped_on_uninstall "still loaded"
fi

# --- Reinstall reuses the data, the secrets and the admin account -----------
reinstall_rc=0
installer -pkg "$PKG" -target / >/tmp/tc-reinstall.log 2>&1 || reinstall_rc=$?
check_eq reinstall_rc "$reinstall_rc" 0
read_ports
if wait_tcp "$DASHBOARD_PORT"; then
    pass reinstall_port_dashboard
else
    record reinstall_states \
        "$(launch_state "$SERVICE_LABEL")/$(launch_state "$LUCID_LABEL")"
    tail -n 40 /Library/Logs/TownCompute/*.log >/tmp/tc-reinstall-log.log 2>&1 || true
    fail reinstall_port_dashboard "timeout after 300s"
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

# --- Update trigger (dashboard "Install update") ----------------------------
# The hub account only writes a request; the root org.towncompute.update job
# (WatchPaths) runs towncompute-apply-update. The CI package is not signed, so
# a real install cannot pass the signature check here; what is proved is that
# the job is loaded, runs as root on a request, and refuses bad ones.
if launchctl print system/org.towncompute.update >/dev/null 2>&1; then
    pass update_job_loaded
else
    fail update_job_loaded "launchctl print failed"
fi
check_eq update_script_mode "$(stat -f '%Su:%Lp' /usr/local/towncompute/bin/towncompute-apply-update)" "root:755"
UPD="/Library/Application Support/TownCompute/data/updates"
RES=/var/run/towncompute-update/install-result.json
install -d -o _towncompute -g _towncompute -m 0750 "$UPD"
update_result_state() { sed -n 's/.*"state":"\([^"]*\)".*/\1/p' "$RES" 2>/dev/null; }
update_wait_result() {
    local i state
    for i in $(seq 1 60); do
        state=$(update_result_state)
        case "$state" in done | failed) echo "$state"; return 0 ;; esac
        sleep 2
    done
    echo timeout
}
update_message() { sed -n 's/.*"message":"\([^"]*\)".*/\1/p' "$RES" 2>/dev/null; }
update_refused_for() { # label word-that-must-be-in-the-message
    local state msg
    state=$(update_wait_result)
    msg=$(update_message)
    check_eq "$1" "$state" failed
    case "$msg" in *"$2"*) pass "$1_reason" ;; *) fail "$1_reason" "message=[$msg] lacks [$2]" ;; esac
}
update_send_request() {
    printf '{\n  "file": "%s",\n  "sha256": "%s"\n}\n' "$1" "$2" \
        | sudo -u _towncompute tee "$UPD/install-request.json.tmp" >/dev/null
    sudo -u _towncompute mv "$UPD/install-request.json.tmp" "$UPD/install-request.json"
}
rm -f "$RES"
update_send_request "../evil.pkg" 0000
update_refused_for update_trigger_refuses_bad_name "did not name a TownCompute package"
check_eq update_request_removed "$([ -e "$UPD/install-request.json" ] && echo yes || echo no)" no
# A local release source (root-owned test file) so these refusals do not depend
# on GitHub: first a file that differs from the checksum list, then a file whose
# checksum is right but that is not signed by TownCompute (the CI pkg is unsigned).
upd_srv=$(mktemp -d)
unsigned_name=TownCompute-99.0.0-arm64.pkg
mkdir -p "$upd_srv/v99.0.0"
pkg_sha=$(shasum -a 256 "$PKG" | cut -d' ' -f1)
printf '%s  %s\n' "$pkg_sha" "$unsigned_name" >"$upd_srv/v99.0.0/SHA256SUMS.txt"
(cd "$upd_srv" && exec python3 -m http.server 18765 --bind 127.0.0.1 >/dev/null 2>&1) &
UPDATE_HTTP_PID=$!
sleep 2
CONF=/usr/local/etc/towncompute
printf 'http://127.0.0.1:18765\n' >"$CONF/update-source"
chown root:wheel "$CONF/update-source"
chmod 0644 "$CONF/update-source"
cp "$PKG" "$upd_srv/tampered.pkg"
printf 'x' >>"$upd_srv/tampered.pkg"
install -o _towncompute -g _towncompute -m 0640 "$upd_srv/tampered.pkg" "$UPD/$unsigned_name"
rm -f "$RES"
update_send_request "$unsigned_name" "$pkg_sha"
update_refused_for update_trigger_refuses_wrong_sha "does not match the checksum published"
install -o _towncompute -g _towncompute -m 0640 "$PKG" "$UPD/$unsigned_name"
rm -f "$RES"
update_send_request "$unsigned_name" "$pkg_sha"
update_refused_for update_trigger_refuses_unsigned_pkg "not signed by TownCompute"
kill "$UPDATE_HTTP_PID" 2>/dev/null || true
rm -f "$CONF/update-source"
rm -rf "$upd_srv"
rm -f "$UPD/$unsigned_name" "$RES"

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
# The database is in $ROOT/pgdata, removed with the data above.
if [ ! -e "$ROOT/pgdata" ]; then pass database_removed_on_purge; else fail database_removed_on_purge "pgdata still present"; fi
if lsof -nP -iTCP:5545 -sTCP:LISTEN >/dev/null 2>&1; then
    fail postgres_port_closed_on_purge "5545 still listening"
else
    pass postgres_port_closed_on_purge
fi
if [ ! -e /Library/LaunchDaemons/org.towncompute.postgres.plist ]; then
    pass postgres_job_removed_on_purge
else
    fail postgres_job_removed_on_purge "still present"
fi
if [ ! -e /Library/LaunchDaemons/org.towncompute.service.plist ]; then
    pass launchdaemons_removed_on_purge
else
    fail launchdaemons_removed_on_purge "still present"
fi

# --- Helper mode: LUCID only, no TownCompute service ------------------------
record helper_tested_at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
helper_install_rc=0
installer -pkg "$PKG" -target / >/tmp/tc-helper-install.log 2>&1 || helper_install_rc=$?
check_eq helper_install_rc "$helper_install_rc" 0
# This is a fresh install (the purge removed hub.env) with no busy ports, so
# the defaults are expected.
read_ports
if wait_tcp "$DASHBOARD_PORT"; then pass helper_install_hub_up; else fail helper_install_hub_up "timeout after 300s"; fi
if wait_tcp "$LUCID_PORT"; then pass helper_install_lucid_up; else fail helper_install_lucid_up "timeout after 300s"; fi

helper_configure_rc=0
/usr/local/towncompute/bin/towncompute-configure --mode helper >/tmp/tc-helper-configure.log 2>&1 ||
    helper_configure_rc=$?
check_eq helper_configure_rc "$helper_configure_rc" 0
record helper_configure_log "$(tr '\n' ' ' </tmp/tc-helper-configure.log | cut -c1-300)"
# The conversion picks its own LUCID port (the hub's LUCID is still running on
# the old one), so read the helper's ports back before waiting on them.
read_ports
record helper_lucid_port "$LUCID_PORT"

helper_mode=$(sed -n 's/^TOWNCOMPUTE_MODE=//p' "$CONFIG_DIR/hub.env" | head -n 1)
check_eq helper_mode "$helper_mode" helper
sleep 5
check_eq helper_lucid_state "$(launch_state "$LUCID_LABEL")" running
helper_service_state=$(launch_state "$SERVICE_LABEL")
record helper_service_state "$helper_service_state"
# A helper runs no database, and the former hub's data stays on disk.
if [ -z "$(launch_state "$PG_LABEL")" ]; then
    pass helper_postgres_stopped
else
    fail helper_postgres_stopped "the PostgreSQL job is still loaded"
fi
if [ -z "$helper_service_state" ]; then
    pass helper_no_towncompute_service
else
    fail helper_no_towncompute_service "state=[$helper_service_state]"
fi
helper_searxng_state=$(launch_state "$SEARXNG_LABEL")
record helper_searxng_state "$helper_searxng_state"
if [ -z "$helper_searxng_state" ]; then
    pass helper_no_searxng
else
    fail helper_no_searxng "state=[$helper_searxng_state]"
fi
if grep -q '^TOWNCOMPUTE_SEARCH_URL=' "$CONFIG_DIR/hub.env" 2>/dev/null; then
    fail helper_no_search_url "hub.env still sets TOWNCOMPUTE_SEARCH_URL"
else
    pass helper_no_search_url
fi
if wait_tcp "$LUCID_PORT"; then pass helper_lucid_port_open; else fail helper_lucid_port_open "timeout after 300s"; fi
if wait_tcp "$DASHBOARD_PORT"; then fail helper_no_dashboard_port "$DASHBOARD_PORT is still open"; else pass helper_no_dashboard_port; fi

lucid_token=""
[ -f "$LUCID_TOKEN_FILE" ] && lucid_token=$(cat "$LUCID_TOKEN_FILE")
helper_runtime=$(lucid_api /runtime)
helper_runtime_status=$(printf '%s' "$helper_runtime" |
    sed -n 's/.*"runtime"[^}]*"status"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
record helper_runtime_status "$helper_runtime_status"
if [ "$helper_runtime_status" = ready ]; then
    pass helper_runtime_ready
else
    fail helper_runtime_ready "status=[$helper_runtime_status] body=$(printf '%s' "$helper_runtime" | cut -c1-200)"
fi
helper_peers=$(lucid_api /peers)
helper_peer_count=$(printf '%s' "$helper_peers" |
    sed -n 's/.*"peer_count"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' | head -n 1)
record helper_peer_count "${helper_peer_count:-unknown}"

helper_join_out=$(/usr/local/towncompute/bin/towncompute-join 'lucid://join/not-a-real-code' 2>&1)
helper_join_rc=$?
record helper_join_invalid_exit "$helper_join_rc"
record helper_join_invalid_message "$(printf '%s' "$helper_join_out" | tr '\n' ' ' | cut -c1-300)"
if [ "$helper_join_rc" -ne 0 ] && printf '%s' "$helper_join_out" | grep -q 'Could not join'; then
    pass helper_join_invalid_plain_error
else
    fail helper_join_invalid_plain_error "exit=$helper_join_rc output=$helper_join_out"
fi

# A well-formed tcjoin1 code must get past the decoder. LUCID refuses this fake
# invitation, so the join fails and must put the launchd job back as it was
# (audit OPS-3): no bootstrap flag for a hub this computer did not join.
join_code=$(python3 - <<'PY'
import base64, json
payload = {
    "invitation": "lucid://join/not-a-real-code",
    "bootstrap": ["/ip4/127.0.0.1/tcp/4002/p2p/12D3KooWFAKEHUB"],
    "hub_url": "http://127.0.0.1:9",
    "back_token": "not-a-real-token",
}
raw = json.dumps(payload, separators=(",", ":")).encode()
print("tcjoin1." + base64.urlsafe_b64encode(raw).decode().rstrip("="))
PY
)
record helper_join_code_prefix "$(printf '%s' "$join_code" | cut -c1-8)"
helper_join_code_out=$(/usr/local/towncompute/bin/towncompute-join "$join_code" 2>&1) ||
    true
record helper_join_code_message "$(printf '%s' "$helper_join_code_out" | tr '\n' ' ' | cut -c1-300)"
if printf '%s' "$helper_join_code_out" | grep -q 'not a TownCompute join code'; then
    fail helper_join_code_decoded "the decoder rejected a well-formed code"
else
    pass helper_join_code_decoded
fi
if grep -q -- '12D3KooWFAKEHUB' /Library/LaunchDaemons/org.towncompute.lucid.plist 2>/dev/null; then
    fail helper_join_failed_restores_plist "a refused join left the hub address in the launchd job"
elif grep -q -- '--no-default-bootstrap' /Library/LaunchDaemons/org.towncompute.lucid.plist 2>/dev/null; then
    pass helper_join_failed_restores_plist
else
    fail helper_join_failed_restores_plist "the launchd job is missing after a refused join"
fi
if wait_tcp "$LUCID_PORT"; then pass helper_join_lucid_back; else fail helper_join_lucid_back "LUCID did not come back after the join restart"; fi

# --- Upgrade keeps the ports and the hub address ----------------------------
# A computer that joined a hub has its hub addresses in hub.env and one quoted
# --bootstrap-peer in the LUCID job. A package upgrade installs the shipped job
# again, so towncompute-configure must put the saved flag back, and must keep
# the ports its own program holds. Simulate a joined helper, upgrade, and both
# must survive.
upgrade_lucid_before=$(hub_env_value LUCIDD_PORT)
upgrade_p2p_before=$(hub_env_value LUCIDD_P2P_PORT)
upgrade_peer=/ip4/127.0.0.1/tcp/4002/p2p/12D3KooWFAKEHUB
if grep -q '^LUCIDD_BOOTSTRAP_PEERS=' "$CONFIG_DIR/hub.env"; then
    sed -i.bak "s|^LUCIDD_BOOTSTRAP_PEERS=.*|LUCIDD_BOOTSTRAP_PEERS=$upgrade_peer|" "$CONFIG_DIR/hub.env"
    rm -f "$CONFIG_DIR/hub.env.bak"
else
    printf 'LUCIDD_BOOTSTRAP_PEERS=%s\n' "$upgrade_peer" >>"$CONFIG_DIR/hub.env"
fi
upgrade_rc=0
installer -pkg "$PKG" -target / >/tmp/tc-upgrade.log 2>&1 || upgrade_rc=$?
check_eq upgrade_rc "$upgrade_rc" 0
check_eq upgrade_keeps_lucid_port "$(hub_env_value LUCIDD_PORT)" "$upgrade_lucid_before"
check_eq upgrade_keeps_p2p_port "$(hub_env_value LUCIDD_P2P_PORT)" "$upgrade_p2p_before"
if grep -q -- "--bootstrap-peer \"$upgrade_peer\"" /Library/LaunchDaemons/org.towncompute.lucid.plist 2>/dev/null; then
    pass upgrade_keeps_bootstrap_flag
else
    fail upgrade_keeps_bootstrap_flag "the launchd job lost the quoted hub address"
fi
read_ports
if wait_tcp "$LUCID_PORT"; then pass upgrade_lucid_up; else fail upgrade_lucid_up "timeout after 300s"; fi

# --- Helper models: download, verify, import and offer ----------------------
# A small fake GGUF served from 127.0.0.1. The fake list is passed with
# TOWNCOMPUTE_MODELS_LOCK, so the packaged models.lock is not touched.
MODELS_DIR="$ROOT/models"
FIXTURE=$(mktemp -d)
printf 'GGUF\003\000\000\000' >"$FIXTURE/ci-fake.gguf"
head -c 56 /dev/urandom >>"$FIXTURE/ci-fake.gguf"
MODEL_SIZE=$(stat -f %z "$FIXTURE/ci-fake.gguf")
MODEL_SHA=$(shasum -a 256 "$FIXTURE/ci-fake.gguf" | cut -d' ' -f1)
python3 -m http.server 18990 --bind 127.0.0.1 --directory "$FIXTURE" >/tmp/tc-models-http.log 2>&1 &
MODEL_HTTP_PID=$!
for ((i = 0; i < 50; i++)); do
    curl -sf -o /dev/null http://127.0.0.1:18990/ci-fake.gguf && break
    sleep 0.2
done

MODEL_LOCK=$(mktemp)
cat >"$MODEL_LOCK" <<EOF
default = "ci-fake"

[[models]]
name = "ci-fake"
label = "CI Fake Model"
size_bytes = $MODEL_SIZE
sha256 = "$MODEL_SHA"
url = "http://127.0.0.1:18990/ci-fake.gguf"
license = "test"
EOF

get_out=$(TOWNCOMPUTE_MODELS_LOCK=$MODEL_LOCK /usr/local/towncompute/bin/towncompute-get-model 2>&1)
get_rc=$?
record helper_get_model_exit "$get_rc"
record helper_get_model_message "$(printf '%s' "$get_out" | tr '\n' ' ' | cut -c1-400)"
check_eq helper_get_model_rc "$get_rc" 0
if [ -f "$MODELS_DIR/ci-fake.gguf" ]; then
    pass helper_get_model_saved
else
    fail helper_get_model_saved "missing $MODELS_DIR/ci-fake.gguf"
fi
if [ -e "$MODELS_DIR/ci-fake.gguf.part" ]; then
    fail helper_get_model_no_part "a half file was left behind"
else
    pass helper_get_model_no_part
fi
if printf '%s' "$get_out" | grep -q 'now offers ci-fake'; then
    pass helper_get_model_offered
else
    fail helper_get_model_offered "output=$get_out"
fi
if lucid_api /status | grep -q '"providing_models":\[[^]]*"ci-fake"'; then
    pass helper_get_model_providing
else
    fail helper_get_model_providing "body=$(lucid_api /status | cut -c1-300)"
fi

# A bad checksum is refused in plain words and leaves no file.
BAD_LOCK=$(mktemp)
cat >"$BAD_LOCK" <<EOF
[[models]]
name = "ci-bad"
size_bytes = $MODEL_SIZE
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
url = "http://127.0.0.1:18990/ci-fake.gguf"
EOF
bad_out=$(TOWNCOMPUTE_MODELS_LOCK=$BAD_LOCK /usr/local/towncompute/bin/towncompute-get-model ci-bad 2>&1)
bad_rc=$?
record helper_get_model_bad_exit "$bad_rc"
record helper_get_model_bad_message "$(printf '%s' "$bad_out" | tr '\n' ' ' | cut -c1-300)"
if [ "$bad_rc" -ne 0 ] && printf '%s' "$bad_out" | grep -q 'checksum'; then
    pass helper_get_model_bad_sha
else
    fail helper_get_model_bad_sha "exit=$bad_rc output=$bad_out"
fi
if [ -e "$MODELS_DIR/ci-bad.gguf" ] || [ -e "$MODELS_DIR/ci-bad.gguf.part" ]; then
    fail helper_get_model_bad_no_file "a file was left behind"
else
    pass helper_get_model_bad_no_file
fi
kill "$MODEL_HTTP_PID" 2>/dev/null || true
MODEL_HTTP_PID=
rm -rf "$FIXTURE" "$MODEL_LOCK" "$BAD_LOCK"

# Un-offer the model, restart LUCID, and prove `towncompute-offer` offers it
# again. The automatic offer skips a computer that has not joined a hub, which
# is the state of this CI helper.
curl -s -o /dev/null --max-time 30 -H "Authorization: Bearer $lucid_token" \
    -H 'content-type: application/json' \
    -d '{"model_name":"ci-fake","enable":false,"confirm_permission":true}' \
    "http://127.0.0.1:$LUCID_PORT/api/lucid/provide" 2>/dev/null || true
launchctl kickstart -k "system/$LUCID_LABEL" >/tmp/tc-models-restart.log 2>&1 || true
if wait_tcp "$LUCID_PORT"; then pass helper_offer_restart_lucid; else fail helper_offer_restart_lucid "LUCID did not come back"; fi
lucid_token=""
[ -f "$LUCID_TOKEN_FILE" ] && lucid_token=$(cat "$LUCID_TOKEN_FILE")
offer_out=$(/usr/local/towncompute/bin/towncompute-offer 2>&1)
offer_rc=$?
record helper_offer_exit "$offer_rc"
record helper_offer_message "$(printf '%s' "$offer_out" | tr '\n' ' ' | cut -c1-400)"
check_eq helper_offer_rc "$offer_rc" 0
if printf '%s' "$offer_out" | grep -q 'offers:.*ci-fake'; then
    pass helper_offer_after_restart
else
    fail helper_offer_after_restart "output=$offer_out"
fi
models_out=$(/usr/local/towncompute/bin/towncompute-models 2>&1)
record helper_models_message "$(printf '%s' "$models_out" | tr '\n' ';' | cut -c1-400)"
if printf '%s' "$models_out" | grep -q 'ci-fake' &&
    printf '%s' "$models_out" | grep -q 'offered to the circle'; then
    pass helper_models_lists_offered
else
    fail helper_models_lists_offered "output=$models_out"
fi

helper_status_out=$(/usr/local/towncompute/bin/towncompute-status 2>&1 || true)
record helper_status "$(printf '%s' "$helper_status_out" | tr '\n' ';' | cut -c1-400)"
if printf '%s' "$helper_status_out" | grep -q '^mode:[[:space:]]*helper$'; then
    pass helper_status_mode
else
    fail helper_status_mode "output=$helper_status_out"
fi
if printf '%s' "$helper_status_out" | grep -q '^engine:[[:space:]]*ready$'; then
    pass helper_status_engine_ready
else
    fail helper_status_engine_ready "output=$helper_status_out"
fi

# --- Purge the helper install ----------------------------------------------
helper_purge_rc=0
"$INSTALL_DIR/uninstall.sh" --purge >/tmp/tc-helper-purge.log 2>&1 || helper_purge_rc=$?
check_eq helper_purge_rc "$helper_purge_rc" 0
if [ ! -e "$ROOT" ]; then pass helper_data_removed_on_purge; else fail helper_data_removed_on_purge "still present"; fi

# --- Summary ----------------------------------------------------------------
if [ "$FAIL" -eq 0 ]; then
    record result pass
else
    record result fail
fi
rm -f "$JAR" "$BODY"
exit "$FAIL"
