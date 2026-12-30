#!/bin/sh
# TownCompute Linux configuration. Runs as root from the package postinst (and
# can be re-run by hand after an upgrade):
#
#   sudo /opt/towncompute/bin/towncompute-configure
#   sudo /opt/towncompute/bin/towncompute-configure --mode helper [--join CODE]
#
# Modes:
#   hub     (default) Creates the hub data directories, generates the secrets
#           once (a re-run keeps them), creates the PostgreSQL role and
#           database with the distribution's PostgreSQL, writes
#           /etc/towncompute/hub.env, and starts the systemd units, including
#           the bundled SearXNG web search server on 127.0.0.1.
#   helper  Only LUCID and its unit: no PostgreSQL role or database, no web
#           search server, the distribution's PostgreSQL is stopped and
#           disabled, and the TownCompute service is stopped and disabled.
#           --join sends the code to this computer's LUCID once it is
#           listening.
# Secrets are never printed.

set -eu

here=$(cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/towncompute-units.sh"
# Shared with the macOS script: updates node.toml without losing its settings.
if [ -r "$here/../node-toml-update.sh" ]; then
    # shellcheck source=/dev/null
    . "$here/../node-toml-update.sh"
else
    # shellcheck source=/dev/null
    . "$here/towncompute-node-toml-lib"
fi

ROOT=/var/lib/towncompute
CONFIG_DIR=/etc/towncompute
ENV_FILE=$CONFIG_DIR/hub.env
INSTALL_DIR=/opt/towncompute
SERVICE_PORT=8090
LUCID_PORT=11435
PG_PORT=5432
PG_HOST=127.0.0.1
LUCID_P2P_PORT=4002
SEARXNG_PORT=18888
SEARXNG_UNIT=towncompute-searxng.service

MODE=
JOIN=
DRY_RUN=0

usage() {
    sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
    case "$1" in
    --mode) MODE=${2:?--mode needs hub or helper}; shift 2 ;;
    --join) JOIN=${2:?--join needs the invitation code}; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "towncompute-configure: unknown argument: $1" >&2; exit 2 ;;
    esac
done

random_hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
random_b64() { head -c "$1" /dev/urandom | base64 | tr -d '\n'; }

existing() {
    saved_line "$1" | sed 's/^[^=]*=//'
}
# The line that counts for a name, as NAME=value: the last one, without a CR or
# outer blanks (systemd drops them too).
saved_line() {
    [ -f "$ENV_FILE" ] || return 0
    tr -d '\r' <"$ENV_FILE" | sed -n "s/^[[:space:]]*\($1=.*\)$/\1/p" | tail -n 1 | sed 's/[[:space:]]*$//'
}

# Saved by towncompute-join: the hub's addresses. A re-configure keeps them.
BOOTSTRAP_PEERS=$(existing LUCIDD_BOOTSTRAP_PEERS)
# Also saved by towncompute-join: the hub's web address, used by the helper's
# update agent. Kept the same way.
HUB_URL=$(existing TOWNCOMPUTE_HUB_URL)
# Set by whoever looks after the computer: 0 turns automatic model offering
# off. A re-configure keeps it.
OFFER_MODELS=$(existing TOWNCOMPUTE_OFFER_MODELS)
# Hub settings an administrator adds by hand. This script never decides them; a
# re-configure (every update runs one) keeps them. Only these names, so old or
# broken lines do not live on.
KEPT_HUB_SETTINGS="TOWNCOMPUTE_TRUSTED_PROXIES TOWNCOMPUTE_TLS_DIRS TLS_CERT_PATH
TLS_KEY_PATH TOWNCOMPUTE_DEFAULT_MODEL TOWNCOMPUTE_LOCAL_ONLY
TOWNCOMPUTE_SEARCH_PLAN_MODEL TOWNCOMPUTE_RELEASES_URL"
# A saved value without the quotes it may have.
unquoted() {
    value=$(saved_line "$1")
    value=${value#*=}
    # systemd drops blanks after "=".
    value=${value#"${value%%[![:space:]]*}"}
    case "$value" in
    \'*\') value=${value#\'} value=${value%\'} ;;
    \"*\") value=${value#\"} value=${value%\"} ;;
    esac
    printf '%s' "$value"
}
# Read as systemd reads a value: quotes open only at the start of it or right
# after a closing quote. True when the line ends the value.
systemd_ends() {
    VALUE=$1 awk 'BEGIN {
        text = ENVIRON["VALUE"]; state = "start"
        for (i = 1; i <= length(text); i++) {
            c = substr(text, i, 1)
            if (state == "start") {
                if (c == "\047") state = "single"
                else if (c == "\"") state = "double"
                else if (c == "\\") state = "escaped"
                else if (c != " " && c != "\t") state = "plain"
            } else if (state == "plain") { if (c == "\\") state = "escaped" }
            else if (state == "escaped") state = "plain"
            else if (state == "single") { if (c == "\047") state = "start" }
            else if (state == "double") {
                if (c == "\"") state = "start"
                else if (c == "\\") state = "quoted"
            } else state = "double"
        }
        exit !(state == "start" || state == "plain")
    }'
}
# A line systemd reads on into the next one (a backslash at its end, or a quote
# that is not closed) stops the run before anything changes.
for key in $KEPT_HUB_SETTINGS BIND_ADDR TOWNCOMPUTE_COOKIE_SECURE TOWNCOMPUTE_SEARCH_URL \
    TOWNCOMPUTE_SEARXNG_PORT; do
    value=$(saved_line "$key")
    value=${value#*=}
    value=${value#"${value%%[![:space:]]*}"}
    open=0
    systemd_ends "$value" || open=1
    [ "$open" = 0 ] ||
        die "the setting $key in $ENV_FILE has an open quote or ends with a backslash. Put its value on one line, then run towncompute-configure again. Nothing was changed."
done
# Copied as written: systemd reads the text and runs none of it.
KEPT_SETTINGS=$(for key in $KEPT_HUB_SETTINGS; do saved_line "$key"; done)
# Web search is the administrator's choice: an empty address (off) stays empty
# and another server stays. The bundled address follows the current port, and a
# missing line gets it too.
unset SAVED_SEARCH_URL
if [ -n "$(saved_line TOWNCOMPUTE_SEARCH_URL)" ]; then
    search_url=$(unquoted TOWNCOMPUTE_SEARCH_URL)
    search_port=$(unquoted TOWNCOMPUTE_SEARXNG_PORT)
    # "localhost" and a slash at the end name the bundled server too.
    bundled=$(printf '%s\n' "$search_url" | sed 's|/*$||; s|^http://localhost:|http://127.0.0.1:|')
    if [ "$bundled" != "http://127.0.0.1:${search_port:-18888}" ]; then
        SAVED_SEARCH_URL=$([ -z "$search_url" ] || saved_line TOWNCOMPUTE_SEARCH_URL | sed 's/^[^=]*=//')
    fi
fi
# Off unless the administrator turned it on.
COOKIE_SECURE=0
[ "$(unquoted TOWNCOMPUTE_COOKIE_SECURE)" != 1 ] || COOKIE_SECURE=1
# Where the hub listens. An administrator may close it to this computer or to
# one network address; a re-configure keeps that. Text the service would not
# accept as an address stays closed to the network. A first install listens on
# every address.
ip_host() {
    printf '%s\n' "$1" | awk -F. 'NF != 4 { exit 1 }
        { for (i = 1; i <= 4; i++) if ($i !~ /^[0-9]+$/ || $i > 255) exit 1 }' ||
        { printf '%s\n' "$1" | grep -Eq '^\[[0-9A-Fa-f.]*:[0-9A-Fa-f:.]*\]$' && parses_as_address "$1"; }
}
# The service itself says whether it can listen on such text.
parses_as_address() {
    service=${INSTALL_DIR:-}/service/towncompute-service
    [ ! -x "$service" ] || "$service" check-address "$1:1" >/dev/null 2>&1
}
BIND_HOST=0.0.0.0
SAVED_BIND_PORT=
if [ -n "$(saved_line BIND_ADDR)" ]; then
    bind=$(unquoted BIND_ADDR)
    BIND_HOST=${bind%:*}
    case "$bind" in *:*) SAVED_BIND_PORT=${bind##*:} ;; esac
    case "$SAVED_BIND_PORT" in '' | *[!0-9]*) SAVED_BIND_PORT= BIND_HOST= ;; esac
    ip_host "$BIND_HOST" || BIND_HOST=127.0.0.1
fi
# How this computer asks its own hub.
case "$BIND_HOST" in
0.0.0.0 | '[::]' | 127.0.0.1 | '[::1]') LOCAL_HOST=localhost ;;
*) LOCAL_HOST=$BIND_HOST ;;
esac
# The HTTPS port the setup wizard saved, when HTTPS is on.
HTTPS_PORT_QUERY="SELECT public_port FROM org_settings WHERE id
    AND public_port BETWEEN 1 AND 65535 AND tls_mode IN ('cert', 'self_signed', 'acme')"
# The ports the firewall opens for the dashboard: none when only this computer
# reaches it.
hub_tcp_ports() {
    case "$BIND_HOST" in
    127.* | '[::1]') return 0 ;;
    esac
    case "${HTTPS_PORT:-}" in
    '' | 443 | "$SERVICE_PORT") echo "$SERVICE_PORT 443" ;;
    *) echo "$SERVICE_PORT 443 $HTTPS_PORT" ;;
    esac
}

# The mode stays as installed unless --mode says otherwise.
if [ -z "$MODE" ]; then
    MODE=$(unquoted TOWNCOMPUTE_MODE)
    [ -n "$MODE" ] || MODE=hub
fi
case "$MODE" in
hub | helper) ;;
*) echo "towncompute-configure: unknown mode '$MODE'; use hub or helper" >&2; exit 2 ;;
esac

# --- Power and clock --------------------------------------------------------
# A hub or helper has to stay awake and keep the right time: a sleeping computer
# drops out of the circle, and a drifting clock breaks the tokens the computers
# exchange. systemd lets the machine sleep through its sleep targets, so a
# TownCompute install masks them. Clock sync is turned on with the service the
# system already uses (chrony or systemd-timesyncd). Both are printed to the
# install log; postrm puts the sleep targets and clock sync back.
TUNING_STATE=$ROOT/system-tuning.state

systemd_available() {
    [ -d "${TOWNCOMPUTE_SYSTEMD_DIR:-/run/systemd/system}" ]
}

unit_exists() {
    systemctl list-unit-files --no-legend "$1" 2>/dev/null |
        awk '{ print $1 }' | grep -qx "$1"
}

configure_system_tuning() {
    if ! systemd_available; then
        echo "towncompute: systemd is not running here; skipping the sleep and clock-sync settings"
        return 0
    fi

    state=""

    sleep_units=
    for unit in sleep.target suspend.target hibernate.target hybrid-sleep.target; do
        if unit_exists "$unit"; then
            sleep_units="$sleep_units $unit"
        fi
    done
    sleep_units=${sleep_units# }

    if [ -n "$sleep_units" ]; then
        if [ "$DRY_RUN" = 1 ]; then
            echo "towncompute: would run: systemctl mask $sleep_units"
        else
            unmask_later=
            for unit in $sleep_units; do
                [ "$(systemctl is-enabled "$unit" 2>/dev/null || true)" = masked ] ||
                    unmask_later="$unmask_later $unit"
            done
            # shellcheck disable=SC2086
            if systemctl mask $sleep_units >/dev/null 2>&1; then
                echo "towncompute: masked the sleep targets so this computer stays awake: $sleep_units"
                state="$state
SLEEP_UNITS_TO_UNMASK='${unmask_later# }'"
            else
                echo "towncompute: could not mask the sleep targets: $sleep_units" >&2
            fi
        fi
    else
        echo "towncompute: no sleep targets found; leaving the sleep settings alone"
    fi

    if unit_exists chronyd.service; then
        ntp_kind=chrony
        ntp_command="systemctl enable --now chronyd.service"
        ntp_prior=$(systemctl is-enabled chronyd.service 2>/dev/null || true)
    elif command -v timedatectl >/dev/null 2>&1; then
        ntp_kind=timedatectl
        ntp_command="timedatectl set-ntp true"
        ntp_prior=$(timedatectl show -p NTP --value 2>/dev/null || true)
    else
        echo "towncompute: no network time service found; skipping clock sync"
        ntp_kind=
    fi

    if [ -n "$ntp_kind" ]; then
        if [ "$DRY_RUN" = 1 ]; then
            echo "towncompute: would run: $ntp_command"
        else
            # shellcheck disable=SC2086
            if $ntp_command >/dev/null 2>&1; then
                echo "towncompute: clock sync on ($ntp_command)"
                state="$state
NTP_KIND=$ntp_kind
NTP_PRIOR='$ntp_prior'"
            else
                echo "towncompute: could not turn on clock sync ($ntp_command)" >&2
            fi
        fi
    fi

    if [ "$DRY_RUN" != 1 ] && [ -n "$state" ]; then
        umask 077
        printf '%s\n' "$state" >"$TUNING_STATE"
    fi
}

if [ "$DRY_RUN" = 1 ]; then
    configure_system_tuning
    exit 0
fi

pg_bin_dir() {
    find /usr/lib/postgresql -mindepth 2 -maxdepth 2 -type d -name bin 2>/dev/null |
        sort -V | tail -n 1
}

port_open() {
    if command -v ss >/dev/null 2>&1; then
        ss -ltn 2>/dev/null | awk '{ print $4 }' | grep -Eq "[:.]$1\$"
    elif command -v lsof >/dev/null 2>&1; then
        lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | grep -q .
    else
        return 1
    fi
}

# --- Port selection ---------------------------------------------------------
# The ports were once fixed. Another program (an Ollama daemon on 11435, for
# example) may already listen there, so check 127.0.0.1 and 0.0.0.0 and pick the
# next free port in the range. A port held by this install's own processes does
# not count on a re-install, and a port already saved in hub.env is kept when it
# is still usable.
port_pids() {
    if command -v ss >/dev/null 2>&1; then
        ss -H -ltnp 2>/dev/null |
            awk -v p="$1" '{ n = split($4, a, ":"); if (a[n] == p) print }' |
            grep -o 'pid=[0-9]*' | cut -d= -f2 | sort -u || true
    elif command -v lsof >/dev/null 2>&1; then
        lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | sort -u || true
    fi
}

port_pid_exe() {
    if [ -e "/proc/$1/exe" ]; then
        readlink "/proc/$1/exe" 2>/dev/null || true
    elif command -v lsof >/dev/null 2>&1; then
        lsof -p "$1" -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1 || true
    fi
}

# True when nothing foreign listens on the port (this install's own processes
# are allowed).
port_available() {
    port_open "$1" || return 0
    pids=$(port_pids "$1")
    [ -n "$pids" ] || return 1
    for pid in $pids; do
        exe=$(port_pid_exe "$pid")
        case "$exe" in
        "$INSTALL_DIR"/*) ;;
        *) return 1 ;;
        esac
    done
    return 0
}

port_holder_desc() {
    pid=$(port_pids "$1" | head -n 1)
    [ -n "$pid" ] || { echo "another program"; return 0; }
    name=$(ps -p "$pid" -o comm= 2>/dev/null | tr -d ' ' || true)
    detail=""
    if command -v ss >/dev/null 2>&1; then
        detail=$(ss -H -ltnp 2>/dev/null |
            awk -v p="$1" '{ n = split($4, a, ":"); if (a[n] == p) print }' | head -n 1 || true)
    fi
    if [ -z "$detail" ] && command -v lsof >/dev/null 2>&1; then
        detail=$(lsof -nP -iTCP:"$1" -sTCP:LISTEN 2>/dev/null | sed -n '2p' || true)
    fi
    if [ -n "$detail" ]; then
        echo "${name:-process $pid} (pid $pid): $detail"
    else
        echo "${name:-process $pid} (pid $pid)"
    fi
}

# Keeps the saved port when it is still usable; otherwise the default, then the
# first free port in the range. Prints the chosen port.
select_port() {
    label=$1 saved=$2 default=$3 first=$4 last=$5
    case "$saved" in *[!0-9]* | ??????*) saved= ;; esac
    if [ -n "$saved" ] && [ "$saved" -ge 1 ] && [ "$saved" -le 65535 ] && port_available "$saved"; then
        echo "$saved"
        return 0
    fi
    if port_available "$default"; then
        echo "$default"
        return 0
    fi
    p=$first
    while [ "$p" -le "$last" ]; do
        if port_available "$p"; then
            echo "$p"
            return 0
        fi
        p=$((p + 1))
    done
    echo "towncompute: $label port: no free port from $first to $last; port $default is held by $(port_holder_desc "$default")" >&2
    return 1
}

wait_port() {
    tries=0
    until port_open "$1"; do
        tries=$((tries + 1))
        [ "$tries" -lt 60 ] || return 1
        sleep 1
    done
    return 0
}

saved_service_port=$SAVED_BIND_PORT

LUCID_PORT=$(select_port 'LUCID API' "$(existing LUCIDD_PORT)" 11435 11436 11455)
SERVICE_PORT=$(select_port 'Dashboard' "$saved_service_port" 8090 8091 8110)
LUCID_P2P_PORT=$(select_port 'LUCID peer-to-peer' "$(existing LUCIDD_P2P_PORT)" 4002 4003 4022)

# HTTPS is turned on later by the setup wizard. Record a busy 443 now; do not
# fail the install over it.
if port_open 443; then
    echo "towncompute: port 443 is already in use by $(port_holder_desc 443); the setup wizard will need a different HTTPS port"
fi

# --- User and directories ---------------------------------------------------
if ! getent group towncompute >/dev/null 2>&1; then
    addgroup --system towncompute
fi
if ! getent passwd towncompute >/dev/null 2>&1; then
    adduser --system --ingroup towncompute --home "$ROOT" --no-create-home \
        --shell /usr/sbin/nologin --gecos "TownCompute" towncompute
fi
if [ "$MODE" = hub ]; then
    install -d -o towncompute -g towncompute -m 0750 \
        "$ROOT" "$ROOT/data" "$ROOT/lucid" "$ROOT/models" "$ROOT/backups"
else
    install -d -o towncompute -g towncompute -m 0750 \
        "$ROOT" "$ROOT/lucid" "$ROOT/models"
fi
install -d -o root -g towncompute -m 0750 "$CONFIG_DIR"

# --- llama.cpp runtime flavor ----------------------------------------------
# The package installs both builds. Pick the one LUCID can use here and pass
# it through hub.env (the unit expands LUCIDD_LLAMA_SERVER_BINARY). LUCID's
# Linux probe only treats Vulkan as usable when the Vulkan loader is installed,
# so require it, and require a real GPU device: a software Vulkan device
# (lavapipe, deviceType CPU) must stay on the CPU build.
VULKAN_LOADER=
for p in /usr/lib/x86_64-linux-gnu/libvulkan.so.1 /lib/x86_64-linux-gnu/libvulkan.so.1; do
    if [ -e "$p" ]; then
        VULKAN_LOADER=$p
        break
    fi
done

vulkan_gpu_present() {
    [ -n "$VULKAN_LOADER" ] || return 1
    if command -v vulkaninfo >/dev/null 2>&1; then
        vulkaninfo --summary 2>/dev/null |
            grep -Eq 'deviceType[[:space:]]*=[[:space:]]*PHYSICAL_DEVICE_TYPE_(DISCRETE|INTEGRATED)_GPU'
        return $?
    fi
    # No vulkaninfo: a DRM render node plus the loader means a GPU llama.cpp
    # can drive. The CI runner has neither.
    ls /dev/dri/renderD* >/dev/null 2>&1
}

LLAMA_RUNTIME_FLAVOR=cpu
LLAMA_SERVER_BINARY=$INSTALL_DIR/lucid/runtime-cpu/llama-server
if [ -x "$INSTALL_DIR/lucid/runtime-vulkan/llama-server" ] && vulkan_gpu_present; then
    LLAMA_RUNTIME_FLAVOR=vulkan
    LLAMA_SERVER_BINARY=$INSTALL_DIR/lucid/runtime-vulkan/llama-server
elif [ ! -x "$LLAMA_SERVER_BINARY" ] && [ -x "$INSTALL_DIR/lucid/runtime/llama-server" ]; then
    # Older layout with a single runtime/ directory.
    LLAMA_SERVER_BINARY=$INSTALL_DIR/lucid/runtime/llama-server
fi
if [ ! -x "$LLAMA_SERVER_BINARY" ]; then
    echo "towncompute: no llama-server under $INSTALL_DIR/lucid" >&2
    exit 1
fi
echo "towncompute: llama.cpp runtime: $LLAMA_RUNTIME_FLAVOR ($LLAMA_SERVER_BINARY)"

# --- Hardware check ---------------------------------------------------------
# Warn, never block. The advice also goes to the install log (stdout) and is
# saved for the dashboard's "Your computers" page.
if [ -x "$INSTALL_DIR/bin/hardware-check" ]; then
    "$INSTALL_DIR/bin/hardware-check" --data-dir "$ROOT/data" \
        --models-lock "$INSTALL_DIR/bin/models.lock" \
        --llama-server "$LLAMA_SERVER_BINARY" || true
    chown towncompute:towncompute "$ROOT/data" "$ROOT/data/hardware-check.json" 2>/dev/null || true
else
    echo "towncompute: hardware-check is missing; skipping the hardware check"
fi

# --- LUCID node config ------------------------------------------------------
# LUCID's /api/lucid/runtime reports the binary recorded in node.toml, not the
# --llama-server-binary flag. Pin the shipped runtime here and pass this file
# with --node-config so the dashboard shows the engine as ready.
llama_sha=$(sha256sum "$LLAMA_SERVER_BINARY" | awk '{ print $1 }')
# Keep what LUCID and the admin saved there (model folders, approved models,
# peer labels, cluster settings, [[model_profiles]]); only the runtime keys
# change. On a fresh install the file is created as before.
tc_node_toml_update "$ROOT/lucid/node.toml" "$LLAMA_SERVER_BINARY" "$llama_sha" \
    towncompute:towncompute

# --- Helper: LUCID only -----------------------------------------------------
if [ "$MODE" = helper ]; then
    if [ -d /run/systemd/system ]; then
        systemctl --system daemon-reload >/dev/null 2>&1 || true
        systemctl disable towncompute.service >/dev/null 2>&1 || true
        systemctl stop towncompute.service >/dev/null 2>&1 || true
        # Web search is a hub feature; a helper never runs SearXNG.
        systemctl disable "$SEARXNG_UNIT" >/dev/null 2>&1 || true
        systemctl stop "$SEARXNG_UNIT" >/dev/null 2>&1 || true
        # A helper keeps no database service. Stop only the units this package
        # enabled when it configured the hub; another cluster on this machine is
        # not ours to take down.
        if ! stop_recorded_postgres_units "$ROOT/postgres-units"; then
            echo "towncompute: no record of the PostgreSQL units this package started; leaving them running" >&2
        fi
    fi

    umask 077
    tmp=$(mktemp "$CONFIG_DIR/.hub.env.XXXXXX")
    cat >"$tmp" <<EOF
TOWNCOMPUTE_MODE=helper
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME=$ROOT
TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LUCID_PORT/v1
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$ROOT/lucid/identity.key.control-token
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
LUCIDD_P2P_PORT=$LUCID_P2P_PORT
LUCIDD_BOOTSTRAP_PEERS=$BOOTSTRAP_PEERS
LUCIDD_LLAMA_RUNTIME_FLAVOR=$LLAMA_RUNTIME_FLAVOR
LUCIDD_LLAMA_SERVER_BINARY=$LLAMA_SERVER_BINARY
EOF
    if [ -n "$HUB_URL" ]; then
        echo "TOWNCOMPUTE_HUB_URL=$HUB_URL" >>"$tmp"
    fi
    if [ -n "$OFFER_MODELS" ]; then
        echo "TOWNCOMPUTE_OFFER_MODELS=$OFFER_MODELS" >>"$tmp"
    fi
    chown root:towncompute "$tmp"
    chmod 600 "$tmp"
    mv -f "$tmp" "$ENV_FILE"

    # LUCID's peer-to-peer port must be reachable on the local network. Open it
    # when the distribution firewall is active; do nothing when there is none.
    open_tcp_ports "$LUCID_P2P_PORT"

    configure_system_tuning

    if [ -d /run/systemd/system ]; then
        systemctl enable towncompute-lucid.service >/dev/null 2>&1 || true
        systemctl restart towncompute-lucid.service >/dev/null 2>&1 || true
        # A helper follows the hub's version. Only the timer is enabled and
        # started; the agent service is never restarted here, because an
        # upgrade it started may be running this very script.
        systemctl enable --now towncompute-helper-agent.timer >/dev/null 2>&1 || true
    fi

    if [ -n "$JOIN" ]; then
        if wait_port "$LUCID_PORT"; then
            if [ -x "$INSTALL_DIR/bin/towncompute-join" ]; then
                "$INSTALL_DIR/bin/towncompute-join" "$JOIN" || true
            else
                echo "towncompute: towncompute-join is missing; join later with it" >&2
            fi
        else
            echo "towncompute: LUCID is not listening yet; run towncompute-join later" >&2
        fi
    fi

    echo "towncompute: LUCID API port: $LUCID_PORT"
    echo "towncompute: LUCID peer-to-peer port: $LUCID_P2P_PORT"
    echo "TownCompute helper configured. This computer adds its AI power to a hub."
    echo "Add it to a hub with: sudo towncompute-join <code>"
    exit 0
fi

# --- Hub: bundled web search (SearXNG) -------------------------------------
# The hub runs its own SearXNG on loopback with the bundled Python. Its
# settings and the unit are hub-only; a helper never starts them.
searxng_available() { [ -x "$INSTALL_DIR/searxng/python/bin/python3" ]; }

configure_searxng() {
    searxng_dir=$ROOT/searxng
    settings=$searxng_dir/settings.yml
    template=$INSTALL_DIR/searxng/settings.template.yml
    if [ ! -f "$template" ]; then
        echo "towncompute: the bundled SearXNG settings template is missing; web search is off" >&2
        return 1
    fi
    install -d -o towncompute -g towncompute -m 0750 "$searxng_dir"
    umask 077
    tmp=$searxng_dir/.settings.yml.$$
    if [ -f "$settings" ]; then
        # Keep the saved secret and the rest of the file; only the port
        # follows a port that moved.
        sed -E 's/^([[:space:]]*port:[[:space:]]*)[0-9]+/\1'"$SEARXNG_PORT"'/' \
            "$settings" >"$tmp"
    else
        sed -e "s/__SEARXNG_PORT__/$SEARXNG_PORT/g" \
            -e "s/__SEARXNG_SECRET__/$(random_hex 32)/g" "$template" >"$tmp"
    fi
    chown towncompute:towncompute "$tmp"
    chmod 600 "$tmp"
    mv -f "$tmp" "$settings"
}

SEARXNG_PORT=$(select_port 'web search' "$(existing TOWNCOMPUTE_SEARXNG_PORT)" \
    18888 18889 18908)
if [ -n "${TOWNCOMPUTE_SEARXNG_PORT:-}" ]; then
    case "$TOWNCOMPUTE_SEARXNG_PORT" in
    '' | *[!0-9]*)
        echo "towncompute: TOWNCOMPUTE_SEARXNG_PORT must be a port number, not '$TOWNCOMPUTE_SEARXNG_PORT'" >&2
        exit 2
        ;;
    *) SEARXNG_PORT=$TOWNCOMPUTE_SEARXNG_PORT ;;
    esac
fi

SEARXNG_OK=0
if searxng_available && configure_searxng; then
    SEARXNG_OK=1
else
    echo "towncompute: the bundled web search server is not available; the hub runs without web search" >&2
fi

# --- Hub: PostgreSQL --------------------------------------------------------
if [ -d /run/systemd/system ]; then
    systemctl enable postgresql.service >/dev/null 2>&1 || true
    postgres_instance_units=$(systemctl list-unit-files --type=service --no-legend 'postgresql@*.service' 2>/dev/null | awk '{ print $1 }')
    for unit in $postgres_instance_units; do
        systemctl enable "$unit" >/dev/null 2>&1 || true
        systemctl start "$unit" >/dev/null 2>&1 || true
    done
    systemctl start postgresql.service >/dev/null 2>&1 || true
    # Remember exactly what this package enabled, so a later helper conversion
    # touches only these units (postrm and a shared server depend on it).
    # shellcheck disable=SC2086
    record_postgres_units "$ROOT/postgres-units" postgresql.service $postgres_instance_units
fi

PG_BIN=$(pg_bin_dir)
if [ -z "$PG_BIN" ] || [ ! -x "$PG_BIN/psql" ]; then
    echo "towncompute: no PostgreSQL server tools under /usr/lib/postgresql/*/bin" >&2
    echo "towncompute: a hub needs PostgreSQL; install it with: apt install postgresql postgresql-client" >&2
    exit 1
fi

tries=0
until runuser -u postgres -- "$PG_BIN/pg_isready" -q -h "$PG_HOST" -p "$PG_PORT" >/dev/null 2>&1; do
    tries=$((tries + 1))
    if [ "$tries" -ge 60 ]; then
        echo "towncompute: PostgreSQL is not answering on $PG_HOST:$PG_PORT" >&2
        exit 1
    fi
    sleep 1
done

# --- Secrets: keep on re-run, generate on first install ---------------------
ENC_KEY=$(existing TOWNCOMPUTE_KEY_ENC_KEY)
DB_PASSWORD=$(existing PG_APP_PASSWORD)
[ -n "$ENC_KEY" ] || ENC_KEY=$(random_b64 32)
[ -n "$DB_PASSWORD" ] || DB_PASSWORD=$(random_hex 24)

role_exists=$(runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -tAq -d postgres \
    -c "SELECT 1 FROM pg_roles WHERE rolname = 'towncompute'")
if [ "$role_exists" = "1" ]; then
    runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -q -d postgres \
        -c "ALTER ROLE towncompute WITH LOGIN CREATEDB PASSWORD '$DB_PASSWORD'"
else
    runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -q -d postgres \
        -c "CREATE ROLE towncompute LOGIN CREATEDB PASSWORD '$DB_PASSWORD'"
fi

db_exists=$(runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -tAq -d postgres \
    -c "SELECT 1 FROM pg_database WHERE datname = 'towncompute'")
if [ "$db_exists" != "1" ]; then
    runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -q -d postgres \
        -c "CREATE DATABASE towncompute OWNER towncompute"
fi

# --- Config -----------------------------------------------------------------
umask 077
tmp=$(mktemp "$CONFIG_DIR/.hub.env.XXXXXX")
cat >"$tmp" <<EOF
TOWNCOMPUTE_MODE=hub
DATABASE_URL=postgres://towncompute:$DB_PASSWORD@$PG_HOST:$PG_PORT/towncompute
PG_APP_PASSWORD=$DB_PASSWORD
TOWNCOMPUTE_KEY_ENC_KEY=$ENC_KEY
BIND_ADDR=$BIND_HOST:$SERVICE_PORT
TOWNCOMPUTE_COOKIE_SECURE=$COOKIE_SECURE
TOWNCOMPUTE_DASHBOARD_DIR=$INSTALL_DIR/dashboard
TOWNCOMPUTE_DATA_DIR=$ROOT/data
TOWNCOMPUTE_PG_BIN_DIR=$PG_BIN
TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LUCID_PORT/v1
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$ROOT/lucid/identity.key.control-token
TOWNCOMPUTE_MODEL_DIR=$ROOT/models
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
LUCIDD_P2P_PORT=$LUCID_P2P_PORT
LUCIDD_BOOTSTRAP_PEERS=$BOOTSTRAP_PEERS
LUCIDD_LLAMA_RUNTIME_FLAVOR=$LLAMA_RUNTIME_FLAVOR
LUCIDD_LLAMA_SERVER_BINARY=$LLAMA_SERVER_BINARY
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME=$ROOT
TOWNCOMPUTE_SEARXNG_PORT=$SEARXNG_PORT
TOWNCOMPUTE_SEARCH_URL=${SAVED_SEARCH_URL-http://127.0.0.1:$SEARXNG_PORT}
EOF
if [ -n "$KEPT_SETTINGS" ]; then
    printf '%s\n' "$KEPT_SETTINGS" >>"$tmp"
fi
chown root:towncompute "$tmp"
chmod 600 "$tmp"
mv -f "$tmp" "$ENV_FILE"

# Listening on 0.0.0.0 does not open a distribution firewall. Open the dashboard
# port, the HTTPS port the wizard uses by default, and LUCID's peer-to-peer port.
HTTPS_PORT=$(runuser -u postgres -- "$PG_BIN/psql" -tAq -d towncompute -c "$HTTPS_PORT_QUERY" 2>/dev/null || true)
case "$HTTPS_PORT" in *[!0-9]*) HTTPS_PORT= ;; esac
# Word splitting is meant: none, or the dashboard ports.
# shellcheck disable=SC2046
sync_dashboard_ports "$ROOT/firewall.ports" "$SERVICE_PORT" $(hub_tcp_ports)
open_tcp_ports "$LUCID_P2P_PORT"

configure_system_tuning

if [ -d /run/systemd/system ]; then
    systemctl --system daemon-reload >/dev/null 2>&1 || true
    systemctl enable towncompute-lucid.service towncompute.service >/dev/null 2>&1 || true
    # A hub is the version helpers follow; it runs no helper agent.
    systemctl disable --now towncompute-helper-agent.timer >/dev/null 2>&1 || true
    if [ "$SEARXNG_OK" = 1 ]; then
        systemctl enable "$SEARXNG_UNIT" >/dev/null 2>&1 || true
        systemctl restart "$SEARXNG_UNIT" >/dev/null 2>&1 || true
    else
        systemctl disable --now "$SEARXNG_UNIT" >/dev/null 2>&1 || true
    fi
    systemctl restart towncompute-lucid.service >/dev/null 2>&1 || true
    systemctl restart towncompute.service >/dev/null 2>&1 || true
fi

if [ -n "$JOIN" ]; then
    if wait_port "$LUCID_PORT"; then
        if [ -x "$INSTALL_DIR/bin/towncompute-join" ]; then
            "$INSTALL_DIR/bin/towncompute-join" "$JOIN" || true
        else
            echo "towncompute: towncompute-join is missing; join later with it" >&2
        fi
    else
        echo "towncompute: LUCID is not listening yet; run towncompute-join later" >&2
    fi
fi

address=$(hostname -I 2>/dev/null | awk '{print $1}')
[ -n "$address" ] || address=127.0.0.1
echo "towncompute: LUCID API port: $LUCID_PORT"
echo "towncompute: LUCID peer-to-peer port: $LUCID_P2P_PORT"
echo "towncompute: dashboard port: $SERVICE_PORT"
echo "towncompute: web search port: $SEARXNG_PORT"
case "$BIND_HOST" in
0.0.0.0 | '[::]') open_host=$address ;;
*) open_host=$LOCAL_HOST ;;
esac
echo "TownCompute configured. Open http://$open_host:$SERVICE_PORT/setup"
