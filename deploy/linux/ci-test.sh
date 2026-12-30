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

CONFIG_DIR=/etc/towncompute
# The package and towncompute-configure write the chosen ports to hub.env.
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
# PostgreSQL is not installed first: apt must bring it in with this package, as
# on a clean computer.
if dpkg-query -W -f '${db:Status-Status}\n' 'postgresql*' 2>/dev/null | grep -qx installed; then
    fail install_starts_without_postgresql "a PostgreSQL package is already installed"
else
    pass install_starts_without_postgresql
fi
if apt-get install -y "$DEB" >/tmp/tc-apt-install.log 2>&1; then
    pass install
else
    fail install "see /tmp/tc-apt-install.log"
fi
record install_waited_for_postgresql "$(grep -c 'PostgreSQL is not set up yet' /tmp/tc-apt-install.log)"
record postgresql_package "$(dpkg-query -W -f='${Version}' postgresql 2>/dev/null)"
record postgresql_cluster "$(pg_lsclusters -h 2>/dev/null | awk '{print $1 "/" $2 " " $4}' | head -n 1)"
record installed_files "$(dpkg -L towncompute 2>/dev/null | wc -l)"

# The licence texts NOTICE and THIRD-PARTY.md point at must be installed.
for f in LICENSE NOTICE THIRD-PARTY.md THIRD_PARTY_LICENSES.txt INNER-LIBRARIES.md \
    INNER-LIBRARIES-TEXTS.txt VENDORED-TEXTS.txt LGPL-2.1.txt LGPL-3.0.txt GPL-3.0.txt MPL-2.0.txt LLAMA-CPP-MIT.txt \
    SEARXNG.txt PYTHON.txt; do
    if [ -s "/opt/towncompute/licenses/$f" ]; then pass "license_$f"; else fail "license_$f" missing; fi
done
check_eq homepage "$(dpkg-query -W -f='${Homepage}' towncompute 2>/dev/null)" \
    https://github.com/forkcommons/towncompute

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

check_eq unit_lucid "$(systemctl is-active towncompute-lucid 2>&1)" active
check_eq unit_service "$(systemctl is-active towncompute 2>&1)" active

# --- Bundled web search (SearXNG) ------------------------------------------
# The hub runs its own SearXNG on loopback from the bundled Python. It must
# answer a JSON search, and stopping it must leave no bundled Python behind.
SEARXNG_UNIT=towncompute-searxng
SEARXNG_PORT=$(hub_env_value TOWNCOMPUTE_SEARXNG_PORT)
[ -n "$SEARXNG_PORT" ] || SEARXNG_PORT=18888
record searxng_port "$SEARXNG_PORT"
check_eq unit_searxng "$(systemctl is-active "$SEARXNG_UNIT" 2>&1)" active
if wait_tcp "$SEARXNG_PORT"; then pass searxng_port_open; else fail searxng_port_open "timeout after 300s"; fi
searxng_pid=$(systemctl show -p MainPID --value "$SEARXNG_UNIT" 2>/dev/null)
searxng_exe=$(readlink -f "/proc/${searxng_pid:-0}/exe" 2>/dev/null || true)
record searxng_executable "$searxng_exe"
case "$searxng_exe" in
/opt/towncompute/searxng/python/*) pass searxng_bundled_python ;;
*) fail searxng_bundled_python "executable=[$searxng_exe]" ;;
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
systemctl stop "$SEARXNG_UNIT" >/dev/null 2>&1 || true
searxng_left=-1
for _ in $(seq 1 20); do
    searxng_left=$(ps -eo args= 2>/dev/null |
        awk '$1 ~ /^\/opt\/towncompute\/searxng\/python\// { n++ } END { print n + 0 }')
    [ "$searxng_left" = 0 ] && break
    sleep 1
done
check_eq searxng_no_process_after_stop "$searxng_left" 0
systemctl start "$SEARXNG_UNIT" >/dev/null 2>&1 || true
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

# The installer's hardware check saved plain advice for the dashboard.
HW_CHECK=/var/lib/towncompute/data/hardware-check.json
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
LUCID_TOKEN_FILE=/var/lib/towncompute/lucid/identity.key.control-token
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
systemctl restart towncompute >/tmp/tc-restart.log 2>&1 || restart_rc=$?
check_eq restart_rc "$restart_rc" 0
read_ports
if wait_tcp "$DASHBOARD_PORT"; then pass restart_port_dashboard; else fail restart_port_dashboard "timeout after 300s"; fi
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
if [ "$(systemctl is-active towncompute-searxng 2>&1)" != active ]; then
    pass searxng_stopped_on_remove
else
    fail searxng_stopped_on_remove "still active"
fi

# --- Reinstall reuses the data, the secrets and the admin account -----------
reinstall_rc=0
apt-get install -y "$DEB" >/tmp/tc-apt-reinstall.log 2>&1 || reinstall_rc=$?
check_eq reinstall_rc "$reinstall_rc" 0
read_ports
if wait_tcp "$DASHBOARD_PORT"; then
    pass reinstall_port_dashboard
else
    record reinstall_unit_state \
        "$(systemctl is-active towncompute 2>&1)/$(systemctl is-enabled towncompute 2>&1)"
    journalctl -u towncompute -u towncompute-lucid -n 40 --no-pager >/tmp/tc-reinstall-journal.log 2>&1 || true
    fail reinstall_port_dashboard "timeout after 300s"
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

# --- Upgrade through the root trigger (dashboard "Install update") ----------
# The hub account only writes a request; towncompute-update.path starts the
# root script. A bad request is refused, and a real older-to-newer upgrade
# (the same package repacked with a higher version) installs, restarts the hub
# and leaves a result file that says done.
check_eq update_path_enabled "$(systemctl is-enabled towncompute-update.path 2>&1)" enabled
check_eq update_path_active "$(systemctl is-active towncompute-update.path 2>&1)" active
UPD=/var/lib/towncompute/data/updates
RES=/run/towncompute-update/install-result.json
install -d -o towncompute -g towncompute -m 0750 "$UPD"
result_state() { sed -n 's/.*"state":"\([^"]*\)".*/\1/p' "$RES" 2>/dev/null; }
result_message() { sed -n 's/.*"message":"\([^"]*\)".*/\1/p' "$RES" 2>/dev/null; }
refused_for() { # label word-that-must-be-in-the-message
    local state msg
    state=$(wait_result)
    msg=$(result_message)
    check_eq "$1" "$state" failed
    case "$msg" in *"$2"*) pass "$1_reason" ;; *) fail "$1_reason" "message=[$msg] lacks [$2]" ;; esac
}
wait_result() {
    local i state
    for i in $(seq 1 300); do
        state=$(result_state)
        case "$state" in done | failed) echo "$state"; return 0 ;; esac
        sleep 2
    done
    echo timeout
}
send_request() {
    printf '{\n  "file": "%s",\n  "sha256": "%s"\n}\n' "$1" "$2" \
        | runuser -u towncompute -- tee "$UPD/install-request.json.tmp" >/dev/null
    runuser -u towncompute -- mv "$UPD/install-request.json.tmp" "$UPD/install-request.json"
}

rm -f "$RES"
send_request "../evil.deb" 0000
refused_for update_trigger_refuses_bad_name "did not name a TownCompute package"
check_eq update_request_removed "$([ -e "$UPD/install-request.json" ] && echo yes || echo no)" no

old_version=$(dpkg-query -W -f='${Version}' towncompute)
new_version=${old_version}.1
upg_work=$(mktemp -d)
dpkg-deb -R "$DEB" "$upg_work/pkg"
sed -i "s/^Version: .*/Version: $new_version/" "$upg_work/pkg/DEBIAN/control"
new_deb=towncompute_${new_version}_amd64.deb
dpkg-deb --root-owner-group -b "$upg_work/pkg" "$upg_work/$new_deb" >/dev/null
new_sha=$(sha256sum "$upg_work/$new_deb" | cut -d' ' -f1)
mkdir -p "$upg_work/srv/v$new_version"
printf '%s  %s\n' "$new_sha" "$new_deb" >"$upg_work/srv/v$new_version/SHA256SUMS.txt"
# The installed package carries the project's release public key. This runner is
# thrown away, so swap in a test key and sign the test checksum list with it.
keys_dir=/usr/share/towncompute/release-keys
record release_keys_shipped "$(find "$keys_dir" -name '*.pem' | wc -l)"
rm -f "$keys_dir"/*.pem
openssl genrsa -out "$upg_work/test-key.pem" 3072 2>/dev/null
openssl rsa -in "$upg_work/test-key.pem" -pubout -out "$keys_dir/test.pem" 2>/dev/null
chmod 0644 "$keys_dir/test.pem"
(cd "$upg_work/srv" && exec python3 -m http.server 18765 --bind 127.0.0.1 >/dev/null 2>&1) &
UPDATE_HTTP_PID=$!
sleep 2
# The root-owned test source: the root script reads it, the hub cannot write it.
printf 'http://127.0.0.1:18765\n' >/etc/towncompute/update-source
chown root:root /etc/towncompute/update-source
chmod 0644 /etc/towncompute/update-source
# A symlink with a good name, and a file that differs from the checksum list.
ln -s /etc/hostname "$UPD/towncompute_9.0.0_amd64.deb"
chown -h towncompute:towncompute "$UPD/towncompute_9.0.0_amd64.deb"
rm -f "$RES"
send_request towncompute_9.0.0_amd64.deb "$new_sha"
refused_for update_trigger_refuses_symlink "not a plain file"
rm -f "$UPD/towncompute_9.0.0_amd64.deb"
# A checksum list with no signature is refused; after that the list is signed.
install -o towncompute -g towncompute -m 0640 "$upg_work/$new_deb" "$UPD/$new_deb"
rm -f "$RES"
send_request "$new_deb" "$new_sha"
refused_for update_trigger_refuses_unsigned_list "has no signature"
openssl dgst -sha256 -sign "$upg_work/test-key.pem" \
    -out "$upg_work/srv/v$new_version/SHA256SUMS.txt.sig" "$upg_work/srv/v$new_version/SHA256SUMS.txt"
cp "$upg_work/$new_deb" "$upg_work/tampered.deb"
printf 'x' >>"$upg_work/tampered.deb"
install -o towncompute -g towncompute -m 0640 "$upg_work/tampered.deb" "$UPD/$new_deb"
rm -f "$RES"
send_request "$new_deb" "$(sha256sum "$upg_work/tampered.deb" | cut -d' ' -f1)"
refused_for update_trigger_refuses_wrong_sha "does not match the checksum published"
install -o towncompute -g towncompute -m 0640 "$upg_work/$new_deb" "$UPD/$new_deb"

# A wrong checksum in the request is a hint that must be refused.
rm -f "$RES"
send_request "$new_deb" "$(printf '0%.0s' $(seq 1 64))"
refused_for update_trigger_refuses_wrong_hint "not the one that was checked"
check_eq update_version_unchanged_after_refusal "$(dpkg-query -W -f='${Version}' towncompute)" "$old_version"

rm -f "$RES"
send_request "$new_deb" "$new_sha"
upgrade_state=$(wait_result)
check_eq update_trigger_upgrade_result "$upgrade_state" done
record update_trigger_result "$(tr -d '\n' <"$RES" 2>/dev/null | cut -c1-200)"
check_eq update_trigger_new_version "$(dpkg-query -W -f='${Version}' towncompute)" "$new_version"
check_eq update_path_still_active "$(systemctl is-active towncompute-update.path 2>&1)" active
read_ports
if wait_tcp "$DASHBOARD_PORT"; then pass update_trigger_hub_back; else fail update_trigger_hub_back "timeout"; fi
check_eq update_trigger_hub_active "$(systemctl is-active towncompute 2>&1)" active

kill "$UPDATE_HTTP_PID" 2>/dev/null || true
rm -f /etc/towncompute/update-source
rm -rf "$upg_work"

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

# --- Helper mode: LUCID only, no PostgreSQL, no TownCompute service ---------
record helper_tested_at "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
helper_install_rc=0
apt-get install -y "$DEB" >/tmp/tc-apt-helper.log 2>&1 || helper_install_rc=$?
check_eq helper_install_rc "$helper_install_rc" 0
# This is a fresh install (the purge removed hub.env) with no busy ports, so
# the defaults are expected.
read_ports
if wait_tcp "$DASHBOARD_PORT"; then pass helper_install_hub_up; else fail helper_install_hub_up "timeout after 300s"; fi
if wait_tcp "$LUCID_PORT"; then pass helper_install_lucid_up; else fail helper_install_lucid_up "timeout after 300s"; fi

helper_configure_rc=0
/opt/towncompute/bin/towncompute-configure --mode helper >/tmp/tc-helper-configure.log 2>&1 ||
    helper_configure_rc=$?
check_eq helper_configure_rc "$helper_configure_rc" 0
record helper_configure_log "$(tr '\n' ' ' </tmp/tc-helper-configure.log | cut -c1-300)"
# The conversion picks its own LUCID port (the hub's LUCID is still running on
# the old one), so read the helper's ports back before waiting on them.
read_ports
record helper_lucid_port "$LUCID_PORT"

helper_mode=$(sed -n 's/^TOWNCOMPUTE_MODE=//p' /etc/towncompute/hub.env | head -n 1)
check_eq helper_mode "$helper_mode" helper
sleep 5
check_eq helper_lucid_active "$(systemctl is-active towncompute-lucid 2>&1)" active
check_eq helper_service_active "$(systemctl is-active towncompute 2>&1)" inactive
check_eq helper_searxng_active "$(systemctl is-active towncompute-searxng 2>&1)" inactive
if grep -q '^TOWNCOMPUTE_SEARCH_URL=' /etc/towncompute/hub.env 2>/dev/null; then
    fail helper_no_search_url "hub.env still sets TOWNCOMPUTE_SEARCH_URL"
else
    pass helper_no_search_url
fi
record helper_service_enabled "$(systemctl is-enabled towncompute 2>&1)"
helper_postgres=$(systemctl is-active postgresql 2>&1 || true)
record helper_postgresql_state "$helper_postgres"
if [ "$helper_postgres" != active ]; then
    pass helper_no_postgresql_service
else
    fail helper_no_postgresql_service "postgresql is still active"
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

helper_join_out=$(/opt/towncompute/bin/towncompute-join 'lucid://join/not-a-real-code' 2>&1)
helper_join_rc=$?
record helper_join_invalid_exit "$helper_join_rc"
record helper_join_invalid_message "$(printf '%s' "$helper_join_out" | tr '\n' ' ' | cut -c1-300)"
if [ "$helper_join_rc" -ne 0 ] && printf '%s' "$helper_join_out" | grep -q 'Could not join'; then
    pass helper_join_invalid_plain_error
else
    fail helper_join_invalid_plain_error "exit=$helper_join_rc output=$helper_join_out"
fi

# A well-formed tcjoin1 code must get past the decoder. LUCID refuses this
# invitation, and the failed join must leave no hub address behind.
# (join-values.test.sh checks that LUCID is started with the address.)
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
helper_join_code_rc=0
helper_join_code_out=$(timeout 240 /opt/towncompute/bin/towncompute-join "$join_code" 2>&1) ||
    helper_join_code_rc=$?
record helper_join_code_exit "$helper_join_code_rc"
record helper_join_code_message "$(printf '%s' "$helper_join_code_out" | tr '\n' ' ' | cut -c1-300)"
if printf '%s' "$helper_join_code_out" | grep -q 'not a TownCompute join code'; then
    fail helper_join_code_decoded "the decoder rejected a well-formed code"
else
    pass helper_join_code_decoded
fi
if printf '%s' "$helper_join_code_out" | grep -q 'Could not join: [A-Z]'; then
    pass helper_join_code_reason
else
    fail helper_join_code_reason "no reason: $helper_join_code_out"
fi
if grep -q -- '--bootstrap-peer' \
    /etc/systemd/system/towncompute-lucid.service.d/bootstrap.conf 2>/dev/null; then
    fail helper_join_bootstrap_flag_undone "a failed join left the hub address in the unit"
else
    pass helper_join_bootstrap_flag_undone
fi
if grep -q '^LUCIDD_BOOTSTRAP_PEERS=/ip4/127.0.0.1/tcp/4002/p2p/12D3KooWFAKEHUB' \
    /etc/towncompute/hub.env 2>/dev/null; then
    fail helper_join_bootstrap_env_undone "a failed join left the hub address in hub.env"
else
    pass helper_join_bootstrap_env_undone
fi
if wait_tcp "$LUCID_PORT"; then pass helper_join_lucid_back; else fail helper_join_lucid_back "LUCID did not come back after the join restart"; fi
check_eq helper_kill_mode "$(systemctl show -p KillMode --value towncompute-lucid 2>&1)" control-group

# --- Helper models: download, verify, import and offer ----------------------
# A small fake GGUF served from 127.0.0.1. The fake list is passed with
# TOWNCOMPUTE_MODELS_LOCK, so the packaged models.lock is not touched.
MODELS_DIR=/var/lib/towncompute/models
FIXTURE=$(mktemp -d)
printf 'GGUF\003\000\000\000' >"$FIXTURE/ci-fake.gguf"
head -c 56 /dev/urandom >>"$FIXTURE/ci-fake.gguf"
MODEL_SIZE=$(stat -c %s "$FIXTURE/ci-fake.gguf")
MODEL_SHA=$(sha256sum "$FIXTURE/ci-fake.gguf" | cut -d' ' -f1)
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

get_out=$(TOWNCOMPUTE_MODELS_LOCK=$MODEL_LOCK /opt/towncompute/bin/towncompute-get-model 2>&1)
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
bad_out=$(TOWNCOMPUTE_MODELS_LOCK=$BAD_LOCK /opt/towncompute/bin/towncompute-get-model ci-bad 2>&1)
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
systemctl restart towncompute-lucid >/tmp/tc-models-restart.log 2>&1 || true
if wait_tcp "$LUCID_PORT"; then pass helper_offer_restart_lucid; else fail helper_offer_restart_lucid "LUCID did not come back"; fi
lucid_token=""
[ -f "$LUCID_TOKEN_FILE" ] && lucid_token=$(cat "$LUCID_TOKEN_FILE")
offer_out=$(/opt/towncompute/bin/towncompute-offer 2>&1)
offer_rc=$?
record helper_offer_exit "$offer_rc"
record helper_offer_message "$(printf '%s' "$offer_out" | tr '\n' ' ' | cut -c1-400)"
check_eq helper_offer_rc "$offer_rc" 0
if printf '%s' "$offer_out" | grep -q 'offers:.*ci-fake'; then
    pass helper_offer_after_restart
else
    fail helper_offer_after_restart "output=$offer_out"
fi
models_out=$(/opt/towncompute/bin/towncompute-models 2>&1)
record helper_models_message "$(printf '%s' "$models_out" | tr '\n' ';' | cut -c1-400)"
if printf '%s' "$models_out" | grep -q 'ci-fake' &&
    printf '%s' "$models_out" | grep -q 'offered to the circle'; then
    pass helper_models_lists_offered
else
    fail helper_models_lists_offered "output=$models_out"
fi

# A re-configure must keep the port the running LUCID already holds.
port_before=$(hub_env_value LUCIDD_PORT)
/opt/towncompute/bin/towncompute-configure --mode helper >/tmp/tc-helper-reconfigure.log 2>&1 ||
    true
port_after=$(hub_env_value LUCIDD_PORT)
check_eq helper_reconfigure_keeps_port "$port_after" "$port_before"

# The engine account must be in the GPU groups, or Vulkan sees no AMD/Intel GPU.
for gpu_group in render video; do
    if getent group "$gpu_group" >/dev/null 2>&1; then
        if id -nG towncompute | tr ' ' '\n' | grep -qx "$gpu_group"; then
            pass "service_user_in_${gpu_group}_group"
        else
            fail "service_user_in_${gpu_group}_group" "groups=$(id -nG towncompute)"
        fi
    fi
done

helper_status_out=$(/opt/towncompute/bin/towncompute-status 2>&1 || true)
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
apt-get purge -y towncompute >/tmp/tc-apt-helper-purge.log 2>&1 || helper_purge_rc=$?
check_eq helper_purge_rc "$helper_purge_rc" 0
if [ ! -e /var/lib/towncompute ]; then pass helper_data_removed_on_purge; else fail helper_data_removed_on_purge "still present"; fi

# --- Summary ----------------------------------------------------------------
if [ "$FAIL" -eq 0 ]; then
    record result pass
else
    record result fail
fi
rm -f "$JAR" "$BODY"
exit "$FAIL"
