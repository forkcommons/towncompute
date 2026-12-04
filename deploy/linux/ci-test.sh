#!/usr/bin/env bash
# Install -> setup -> checks -> stop/start -> remove -> reinstall -> purge, on a
# throwaway Ubuntu runner. Run as root from the workflow with the .deb path:
#
#   sudo deploy/linux/ci-test.sh /path/to/towncompute_*.deb
#
# Every fact is written as name=value to linux-result.txt (the workflow uploads
# it). Exits nonzero if any check failed.

set -uo pipefail

DEB=${1:?usage: ci-test.sh <path-to.deb>}
DEB=$(readlink -f "$DEB")
RESULT=${RESULT_FILE:-linux-result.txt}
BASE=http://127.0.0.1:8090
JAR=$(mktemp)
BODY=$(mktemp)
FAIL=0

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
        if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            exec 3>&-
            return 0
        fi
        sleep 2
    done
    return 1
}

# Empty the body first: a request that cannot connect must not leave the body
# of an earlier response behind for the next check to read.
code() { : >"$BODY"; curl -s -o "$BODY" -w '%{http_code}' "$@"; }

record tested_at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
record deb "$(basename "$DEB")"
record deb_sha256 "$(sha256sum "$DEB" | cut -d' ' -f1)"
record deb_version "$(dpkg-deb -f "$DEB" Version)"
record deb_depends "$(dpkg-deb -f "$DEB" Depends)"

# --- Install ----------------------------------------------------------------
apt-get install -y postgresql >/tmp/tc-apt-postgres.log 2>&1
record postgresql_package "$(dpkg-query -W -f='${Version}' postgresql 2>/dev/null)"
record postgresql_cluster "$(pg_lsclusters -h 2>/dev/null | awk '{print $1 "/" $2 " " $4}' | head -n 1)"

if apt-get install -y "$DEB" >/tmp/tc-apt-install.log 2>&1; then
    pass install
else
    fail install "see /tmp/tc-apt-install.log"
fi
record installed_files "$(dpkg -L towncompute 2>/dev/null | wc -l)"

# --- Startup ----------------------------------------------------------------
if wait_tcp 8090; then pass port_8090_open; else fail port_8090_open "timeout after 300s"; fi
if wait_tcp 11435; then pass port_11435_open; else fail port_11435_open "timeout after 300s"; fi

check_eq unit_lucid "$(systemctl is-active towncompute-lucid 2>&1)" active
check_eq unit_service "$(systemctl is-active towncompute 2>&1)" active
record unit_lucid_state "$(systemctl show -p ActiveState -p SubState --value towncompute-lucid 2>&1 | paste -sd/)"
record unit_service_state "$(systemctl show -p ActiveState -p SubState --value towncompute 2>&1 | paste -sd/)"
record llama_runtime_flavor \
    "$(sed -n 's/^LUCIDD_LLAMA_RUNTIME_FLAVOR=//p' /etc/towncompute/hub.env)"
record llama_server_binary \
    "$(sed -n 's/^LUCIDD_LLAMA_SERVER_BINARY=//p' /etc/towncompute/hub.env)"
flavor=$(sed -n 's/^LUCIDD_LLAMA_RUNTIME_FLAVOR=//p' /etc/towncompute/hub.env)
if [ "$flavor" = cpu ] || [ "$flavor" = vulkan ]; then
    pass llama_runtime_flavor_valid
else
    fail llama_runtime_flavor_valid "expected cpu or vulkan, got [$flavor]"
fi
server_binary=$(sed -n 's/^LUCIDD_LLAMA_SERVER_BINARY=//p' /etc/towncompute/hub.env)
if [ -x "$server_binary" ]; then
    pass llama_server_present
else
    fail llama_server_present "not executable: [$server_binary]"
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
systemctl restart towncompute >/tmp/tc-restart.log 2>&1 || restart_rc=$?
check_eq restart_rc "$restart_rc" 0
if wait_tcp 8090; then pass restart_port_8090; else fail restart_port_8090 "timeout after 300s"; fi
check_eq after_restart_root "$(code "$BASE/")" 200
check_eq after_restart_lucid "$(systemctl is-active towncompute-lucid 2>&1)" active

# --- Remove keeps data ------------------------------------------------------
key_before=$(sed -n 's/^TOWNCOMPUTE_KEY_ENC_KEY=//p' /etc/towncompute/hub.env)
remove_rc=0
apt-get remove -y towncompute >/tmp/tc-apt-remove.log 2>&1 || remove_rc=$?
check_eq remove_rc "$remove_rc" 0
if [ -d /var/lib/towncompute ]; then pass data_kept_on_remove; else fail data_kept_on_remove "missing"; fi
if [ -f /etc/towncompute/hub.env ]; then pass config_kept_on_remove; else fail config_kept_on_remove "missing"; fi
record after_remove_unit "$(systemctl is-active towncompute 2>&1)"
if [ "$(systemctl is-active towncompute 2>&1)" != active ]; then
    pass stopped_on_remove
else
    fail stopped_on_remove "still active"
fi

# --- Reinstall reuses the data, the secrets and the admin account -----------
reinstall_rc=0
apt-get install -y "$DEB" >/tmp/tc-apt-reinstall.log 2>&1 || reinstall_rc=$?
check_eq reinstall_rc "$reinstall_rc" 0
if wait_tcp 8090; then
    pass reinstall_port_8090
else
    record reinstall_unit_state \
        "$(systemctl is-active towncompute 2>&1)/$(systemctl is-enabled towncompute 2>&1)"
    journalctl -u towncompute -u towncompute-lucid -n 40 --no-pager >/tmp/tc-reinstall-journal.log 2>&1 || true
    fail reinstall_port_8090 "timeout after 300s"
fi
check_eq after_reinstall_unit "$(systemctl is-active towncompute 2>&1)" active
key_after=$(sed -n 's/^TOWNCOMPUTE_KEY_ENC_KEY=//p' /etc/towncompute/hub.env)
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
apt-get purge -y towncompute >/tmp/tc-apt-purge.log 2>&1 || purge_rc=$?
check_eq purge_rc "$purge_rc" 0
if [ ! -e /var/lib/towncompute ]; then pass data_removed_on_purge; else fail data_removed_on_purge "still present"; fi
if [ ! -e /etc/towncompute ]; then pass config_removed_on_purge; else fail config_removed_on_purge "still present"; fi
if getent passwd towncompute >/dev/null 2>&1; then fail user_removed_on_purge "still present"; else pass user_removed_on_purge; fi
db_left=$(runuser -u postgres -- psql -tAq -d postgres \
    -c "SELECT 1 FROM pg_database WHERE datname = 'towncompute'" 2>/dev/null || true)
if [ -z "$db_left" ]; then pass database_removed_on_purge; else fail database_removed_on_purge "still present"; fi
role_left=$(runuser -u postgres -- psql -tAq -d postgres \
    -c "SELECT 1 FROM pg_roles WHERE rolname = 'towncompute'" 2>/dev/null || true)
if [ -z "$role_left" ]; then pass role_removed_on_purge; else fail role_removed_on_purge "still present"; fi

# --- Summary ----------------------------------------------------------------
if [ "$FAIL" -eq 0 ]; then
    record result pass
else
    record result fail
fi
rm -f "$JAR" "$BODY"
exit "$FAIL"
