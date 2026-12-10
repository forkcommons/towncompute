#!/bin/sh
# TownCompute macOS configuration. Runs as root from the package postinstall
# (and can be re-run by hand after an upgrade):
#
#   sudo /usr/local/towncompute/bin/towncompute-configure
#   sudo /usr/local/towncompute/bin/towncompute-configure --mode helper [--join CODE]
#
# Modes:
#   hub     (default) Creates the hidden service user, the hub data
#           directories, generates the secrets once (a re-run keeps them),
#           creates the PostgreSQL role and database through the Homebrew
#           PostgreSQL server that is already running, writes
#           /usr/local/etc/towncompute/hub.env, and loads the launchd jobs,
#           including the bundled SearXNG web search server on 127.0.0.1.
#   helper  Only LUCID and its launchd job: no PostgreSQL role or database,
#           no web search server, and the TownCompute service job is
#           unloaded. --join sends the code to this computer's LUCID once it
#           is listening.
# Secrets are never printed.
#
# PostgreSQL is not bundled. A hub install needs a running Homebrew PostgreSQL;
# a helper install does not.

set -eu

here=$(cd -- "$(dirname -- "$0")" && pwd)
# Shared with the Linux script: updates node.toml without losing its settings.
if [ -r "$here/../node-toml-update.sh" ]; then
    # shellcheck source=/dev/null
    . "$here/../node-toml-update.sh"
else
    # shellcheck source=/dev/null
    . "$here/towncompute-node-toml-lib"
fi

ROOT="/Library/Application Support/TownCompute"
CONFIG_DIR=/usr/local/etc/towncompute
ENV_FILE=$CONFIG_DIR/hub.env
INSTALL_DIR=/usr/local/towncompute
LOG_DIR=/Library/Logs/TownCompute
SERVICE_PORT=8090
LUCID_PORT=11435
PG_PORT=5432
PG_HOST=127.0.0.1
USER_NAME=_towncompute
GROUP_NAME=_towncompute
SERVICE_LABEL=org.towncompute.service
LUCID_LABEL=org.towncompute.lucid
SEARXNG_LABEL=org.towncompute.searxng
LUCID_PLIST=/Library/LaunchDaemons/org.towncompute.lucid.plist
SEARXNG_PORT=18888

MODE=
JOIN=
DRY_RUN=0

usage() {
    sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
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

die() { echo "towncompute: $*" >&2; exit 1; }

random_hex() { openssl rand -hex "$1"; }
random_b64() { openssl rand -base64 "$1" | tr -d '\n'; }

existing() {
    [ -f "$ENV_FILE" ] || return 0
    sed -n "s/^$1=//p" "$ENV_FILE" | head -n 1
}

# Saved by towncompute-join: the hub's addresses. A re-configure keeps them.
BOOTSTRAP_PEERS=$(existing LUCIDD_BOOTSTRAP_PEERS)
# Also saved by towncompute-join: the hub's web address, used by the helper's
# update agent. A re-configure keeps it.
HUB_URL=$(existing TOWNCOMPUTE_HUB_URL)
# Set by whoever looks after the computer: 0 turns automatic model offering
# off. A re-configure keeps it.
OFFER_MODELS=$(existing TOWNCOMPUTE_OFFER_MODELS)
# Set by whoever looks after the computer: a small model that plans web
# searches. Never set here; a re-configure keeps it.
SEARCH_PLAN_MODEL=$(existing TOWNCOMPUTE_SEARCH_PLAN_MODEL)

if [ -z "$MODE" ]; then
    MODE=$(existing TOWNCOMPUTE_MODE)
    [ -n "$MODE" ] || MODE=hub
fi
case "$MODE" in
hub | helper) ;;
*) echo "towncompute-configure: unknown mode '$MODE'; use hub or helper" >&2; exit 2 ;;
esac

# --- Power, clock and firewall ---------------------------------------------
# A hub or helper has to stay awake and keep the right time: a sleeping Mac
# drops out of the circle, and a drifting clock breaks the tokens the computers
# exchange. Only the plugged-in (AC) sleep setting changes; battery sleep is
# left alone. macOS has no package manager to open ports, so the application
# firewall is told about the two binaries here (previously only documented).
# Every change is printed to the install log and uninstall.sh puts it back.
TUNING_STATE=$CONFIG_DIR/system-tuning.state

configure_system_tuning() {
    state=""

    if command -v pmset >/dev/null 2>&1; then
        if [ "$DRY_RUN" = 1 ]; then
            echo "towncompute: would run: pmset -c sleep 0 (never sleep on AC power)"
        else
            prior=$(pmset -g custom 2>/dev/null |
                awk '/^AC Power:/{ ac = 1; next } /^Battery Power:/{ ac = 0 } ac && $1 == "sleep" { print $2; exit }')
            if pmset -c sleep 0 >/dev/null 2>&1; then
                echo "towncompute: plugged-in sleep turned off (pmset -c sleep 0)"
                [ -z "$prior" ] || state="$state
PMSET_SLEEP_PRIOR=$prior"
            else
                echo "towncompute: could not turn off plugged-in sleep (pmset -c sleep 0)" >&2
            fi
        fi
    else
        echo "towncompute: pmset is not available; leaving the sleep settings alone"
    fi

    if command -v systemsetup >/dev/null 2>&1; then
        if [ "$DRY_RUN" = 1 ]; then
            echo "towncompute: would run: systemsetup -setusingnetworktime on"
        else
            prior=$(systemsetup -getusingnetworktime 2>/dev/null | sed -n 's/.*: //p')
            if systemsetup -setusingnetworktime on >/dev/null 2>&1; then
                echo "towncompute: network time is on (systemsetup -setusingnetworktime on)"
                [ "$prior" != Off ] || state="$state
NETWORKTIME_PRIOR=off"
            else
                echo "towncompute: could not turn on network time (systemsetup -setusingnetworktime on)" >&2
            fi
        fi
    else
        echo "towncompute: systemsetup is not available; leaving clock sync alone"
    fi

    sfw=/usr/libexec/ApplicationFirewall/socketfilterfw
    if [ ! -x "$sfw" ]; then
        sfw=$(command -v socketfilterfw 2>/dev/null || true)
    fi
    if [ -z "$sfw" ]; then
        echo "towncompute: socketfilterfw is not available; skipping the macOS firewall step"
    else
        apps="$INSTALL_DIR/lucid/lucidd $INSTALL_DIR/service/towncompute-service"
        fw_apps=
        for app in $apps; do
            if [ "$DRY_RUN" != 1 ] && [ ! -x "$app" ]; then
                echo "towncompute: $app is not installed; skipping its firewall entry"
                continue
            fi
            if [ "$DRY_RUN" = 1 ]; then
                echo "towncompute: would run: $sfw --add $app"
                echo "towncompute: would run: $sfw --unblockapp $app"
                continue
            fi
            "$sfw" --add "$app" >/dev/null 2>&1 || true
            if "$sfw" --unblockapp "$app" >/dev/null 2>&1; then
                echo "towncompute: firewall allows incoming connections for $app"
                fw_apps="$fw_apps $app"
            else
                echo "towncompute: could not unblock $app in the firewall" >&2
            fi
        done
        if [ -n "$fw_apps" ]; then
            state="$state
FIREWALL_APPS='${fw_apps# }'"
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

launchd_bootout() { launchctl bootout "system/$1" >/dev/null 2>&1 || true; }
launchd_bootstrap() { launchctl bootstrap system "/Library/LaunchDaemons/$1.plist" >/dev/null 2>&1 || true; }

# The helper update agent. A helper loads it only when it is not loaded yet; it
# is never booted out on a helper, because an update it started is running the
# package installer (and this script) right now. A hub unloads it.
HELPER_AGENT_LABEL=org.towncompute.helper-agent
helper_agent_on() {
    chown root:wheel "/Library/LaunchDaemons/$HELPER_AGENT_LABEL.plist" 2>/dev/null || true
    chmod 644 "/Library/LaunchDaemons/$HELPER_AGENT_LABEL.plist" 2>/dev/null || true
    launchctl enable "system/$HELPER_AGENT_LABEL" >/dev/null 2>&1 || true
    if ! launchctl print "system/$HELPER_AGENT_LABEL" >/dev/null 2>&1; then
        launchd_bootstrap "$HELPER_AGENT_LABEL"
    fi
}
helper_agent_off() {
    launchctl disable "system/$HELPER_AGENT_LABEL" >/dev/null 2>&1 || true
    launchd_bootout "$HELPER_AGENT_LABEL"
}

wait_lucid() {
    tries=0
    until /usr/bin/nc -z 127.0.0.1 "$LUCID_PORT" >/dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 60 ] || return 1
        sleep 1
    done
    return 0
}

# --- Port selection ---------------------------------------------------------
# The ports were once fixed. Another program (an Ollama daemon on 11435, for
# example) may already listen there, so check 127.0.0.1 and 0.0.0.0 and pick the
# next free port in the range. A port held by this install's own processes does
# not count on a re-install, and a port already saved in hub.env is kept when it
# is still usable. macOS has no ss; lsof lists the listeners.
# --- port selection (deploy/tests/macos-port-pid-exe.test.sh runs this) ---
port_open() {
    if command -v lsof >/dev/null 2>&1; then
        lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | grep -q .
    else
        return 1
    fi
}

port_pids() {
    lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | sort -u || true
}

port_pid_exe() {
    if [ -e "/proc/$1/exe" ]; then
        readlink "/proc/$1/exe" 2>/dev/null || true
    elif command -v lsof >/dev/null 2>&1; then
        # Ask for the text (executable) descriptor only: the plain `lsof -p`
        # lists the process's cwd first, so its first n-line is "/" for a
        # launchd job, never the program path.
        lsof -a -p "$1" -d txt -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1 || true
    fi
}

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
    detail=$(lsof -nP -iTCP:"$1" -sTCP:LISTEN 2>/dev/null | sed -n '2p' || true)
    if [ -n "$detail" ]; then
        echo "${name:-process $pid} (pid $pid): $detail"
    else
        echo "${name:-process $pid} (pid $pid)"
    fi
}

select_port() {
    label=$1 saved=$2 default=$3 first=$4 last=$5
    if [ -n "$saved" ] && port_available "$saved"; then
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
# --- end port selection ---

# --- bootstrap flags (deploy/tests/macos-bootstrap-flags.test.sh runs this) ---
# towncompute-join saves the hub's addresses in hub.env and adds one
# `--bootstrap-peer "<addr>"` to the LUCID job. A package upgrade installs the
# shipped plist again, so put the saved addresses back before the job is
# loaded. Same multiaddr check and same quoting as towncompute-join.
valid_multiaddr() {
    printf '%s' "$1" | grep -Eq \
        '^/(ip4/[0-9]{1,3}(\.[0-9]{1,3}){3}|ip6/[0-9A-Fa-f:]+|dns4?/[A-Za-z0-9.-]+|dns6/[A-Za-z0-9.-]+)/tcp/[0-9]{1,5}(/p2p/[1-9A-HJ-NP-Za-km-z]+)?$'
}

apply_bootstrap_flags() {
    plist=$1
    peers=$2
    [ -n "$peers" ] || return 0
    [ -f "$plist" ] || return 0
    flags=""
    set -f
    OLD_IFS=$IFS
    IFS=','
    for address in $peers; do
        IFS=$OLD_IFS
        [ -n "$address" ] || continue
        if ! valid_multiaddr "$address"; then
            echo "towncompute: skipping invalid hub address '$address'" >&2
            continue
        fi
        flags="$flags --bootstrap-peer \"$address\""
    done
    IFS=$OLD_IFS
    set +f
    [ -n "$flags" ] || return 0
    # Replace any flag from an earlier join, then add these. The addresses
    # passed the multiaddr check, so the sed text cannot carry a quote, space
    # or shell metacharacter into the plist.
    tmp=$(mktemp "${plist}.XXXXXX")
    sed -E 's/ --bootstrap-peer [^ <]+//g' "$plist" >"$tmp"
    sed "s|--no-default-bootstrap|--no-default-bootstrap$flags|" "$tmp" >"$tmp.new"
    cat "$tmp.new" >"$plist"
    rm -f "$tmp" "$tmp.new"
}
# --- end bootstrap flags ---

saved_service_port=""
saved_bind=$(existing BIND_ADDR)
if [ -n "$saved_bind" ]; then
    saved_service_port=${saved_bind##*:}
fi

LUCID_PORT=$(select_port 'LUCID API' "$(existing LUCIDD_PORT)" 11435 11436 11455)
SERVICE_PORT=$(select_port 'Dashboard' "$saved_service_port" 8090 8091 8110)
LUCID_P2P_PORT=$(select_port 'LUCID peer-to-peer' "$(existing LUCIDD_P2P_PORT)" 4002 4003 4022)
if [ "$MODE" = hub ]; then
    SEARXNG_PORT=$(select_port 'web search' "$(existing TOWNCOMPUTE_SEARXNG_PORT)" \
        18888 18889 18908)
fi

# HTTPS is turned on later by the setup wizard. Record a busy 443 now; do not
# fail the install over it.
if port_open 443; then
    echo "towncompute: port 443 is already in use by $(port_holder_desc 443); the setup wizard will need a different HTTPS port"
fi

# --- User and directories ---------------------------------------------------
next_id() {
    used=""
    used=$(dscl . -list /Users UniqueID 2>/dev/null || true)
    used="$used
$(dscl . -list /Groups PrimaryGroupID 2>/dev/null || true)"
    id=${1:-350}
    while printf '%s\n' "$used" | awk 'NF >= 2 { print $2 }' | grep -qx "$id"; do
        id=$((id + 1))
    done
    echo "$id"
}

if ! dscl . -read "/Groups/$GROUP_NAME" >/dev/null 2>&1; then
    gid=$(next_id 350)
    dscl . -create "/Groups/$GROUP_NAME"
    dscl . -create "/Groups/$GROUP_NAME" PrimaryGroupID "$gid"
    dscl . -create "/Groups/$GROUP_NAME" RealName "TownCompute"
    dscl . -create "/Groups/$GROUP_NAME" Password "*"
fi
gid=$(dscl . -read "/Groups/$GROUP_NAME" PrimaryGroupID | awk '{ print $2 }')

if ! dscl . -read "/Users/$USER_NAME" >/dev/null 2>&1; then
    uid=$(next_id $((gid + 250)))
    dscl . -create "/Users/$USER_NAME"
    dscl . -create "/Users/$USER_NAME" UniqueID "$uid"
    dscl . -create "/Users/$USER_NAME" PrimaryGroupID "$gid"
    dscl . -create "/Users/$USER_NAME" RealName "TownCompute"
    dscl . -create "/Users/$USER_NAME" UserShell /usr/bin/false
    dscl . -create "/Users/$USER_NAME" NFSHomeDirectory "$ROOT"
    dscl . -create "/Users/$USER_NAME" IsHidden 1
fi

if [ "$MODE" = hub ]; then
    install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0750 \
        "$ROOT" "$ROOT/data" "$ROOT/lucid" "$ROOT/models" "$ROOT/backups"
else
    install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0750 \
        "$ROOT" "$ROOT/lucid" "$ROOT/models"
fi
install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0755 "$LOG_DIR"
install -d -o root -g "$GROUP_NAME" -m 0750 "$CONFIG_DIR"

# --- llama.cpp runtime and LUCID node config --------------------------------
LLAMA_SERVER_BINARY=$INSTALL_DIR/lucid/runtime/llama-server
[ -x "$LLAMA_SERVER_BINARY" ] || die "no llama-server at $LLAMA_SERVER_BINARY"

# --- Hardware check ---------------------------------------------------------
# Warn, never block. The advice also goes to the install log (stdout) and is
# saved for the dashboard's "Your computers" page.
if [ -x "$INSTALL_DIR/bin/hardware-check" ]; then
    "$INSTALL_DIR/bin/hardware-check" --data-dir "$ROOT/data" \
        --models-lock "$INSTALL_DIR/bin/models.lock" \
        --llama-server "$LLAMA_SERVER_BINARY" || true
    chown "$USER_NAME:$GROUP_NAME" "$ROOT/data" "$ROOT/data/hardware-check.json" 2>/dev/null || true
else
    echo "towncompute: hardware-check is missing; skipping the hardware check"
fi

# LUCID's /api/lucid/runtime reports the binary recorded in node.toml, not the
# --llama-server-binary flag. Pin the shipped runtime here and pass this file
# with --node-config so the dashboard shows the engine as ready.
llama_sha=$(shasum -a 256 "$LLAMA_SERVER_BINARY" | awk '{ print $1 }')
# Keep what LUCID and the admin saved there (model folders, approved models,
# peer labels, cluster settings, [[model_profiles]]); only the runtime keys
# change. On a fresh install the file is created as before.
tc_node_toml_update "$ROOT/lucid/node.toml" "$LLAMA_SERVER_BINARY" "$llama_sha" \
    "$USER_NAME:$GROUP_NAME"

# --- Helper: LUCID only -----------------------------------------------------
if [ "$MODE" = helper ]; then
    umask 077
    tmp=$(mktemp "$CONFIG_DIR/.hub.env.XXXXXX")
    cat >"$tmp" <<EOF
TOWNCOMPUTE_MODE=helper
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME="$ROOT"
TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LUCID_PORT/v1
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE="$ROOT/lucid/identity.key.control-token"
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
LUCIDD_P2P_PORT=$LUCID_P2P_PORT
LUCIDD_BOOTSTRAP_PEERS=$BOOTSTRAP_PEERS
EOF
    if [ -n "$OFFER_MODELS" ]; then
        echo "TOWNCOMPUTE_OFFER_MODELS=$OFFER_MODELS" >>"$tmp"
    fi
    if [ -n "$HUB_URL" ]; then
        echo "TOWNCOMPUTE_HUB_URL=$HUB_URL" >>"$tmp"
    fi
    if [ -n "$SEARCH_PLAN_MODEL" ]; then
        echo "TOWNCOMPUTE_SEARCH_PLAN_MODEL=$SEARCH_PLAN_MODEL" >>"$tmp"
    fi
    chown "root:$GROUP_NAME" "$tmp"
    chmod 640 "$tmp"
    mv -f "$tmp" "$ENV_FILE"

    # A helper keeps no TownCompute service or web search, at boot either.
    launchctl disable "system/$SERVICE_LABEL" >/dev/null 2>&1 || true
    launchctl disable "system/$SEARXNG_LABEL" >/dev/null 2>&1 || true
    launchd_bootout "$SERVICE_LABEL"
    launchd_bootout "$SEARXNG_LABEL"
    launchd_bootout "$LUCID_LABEL"
    launchctl enable "system/$LUCID_LABEL" >/dev/null 2>&1 || true
    apply_bootstrap_flags "$LUCID_PLIST" "$BOOTSTRAP_PEERS"
    launchd_bootstrap "$LUCID_LABEL"
    helper_agent_on

    configure_system_tuning

    if [ -n "$JOIN" ]; then
        if wait_lucid; then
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
# settings and launchd job are hub-only; a helper never loads them.
searxng_available() { [ -x "$INSTALL_DIR/searxng/python/bin/python3" ]; }

configure_searxng() {
    searxng_dir=$ROOT/searxng
    settings=$searxng_dir/settings.yml
    template=$INSTALL_DIR/searxng/settings.template.yml
    if [ ! -f "$template" ]; then
        echo "towncompute: the bundled SearXNG settings template is missing; web search is off" >&2
        return 1
    fi
    install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0750 "$searxng_dir"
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
    chown "$USER_NAME:$GROUP_NAME" "$tmp"
    chmod 600 "$tmp"
    mv -f "$tmp" "$settings"
}

SEARXNG_OK=0
if searxng_available && configure_searxng; then
    SEARXNG_OK=1
else
    echo "towncompute: the bundled web search server is not available; the hub runs without web search" >&2
fi

# --- Hub: Homebrew PostgreSQL ----------------------------------------------
pg_bin_dir() {
    dirs=""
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
        if [ -x "$d/psql" ] && [ -x "$d/pg_isready" ]; then
            echo "$d"
            return 0
        fi
    done
    return 1
}

# The Homebrew server trusts local connections but you still have to name an
# existing role. Try the usual owners of the cluster.
pg_superuser() {
    bin=$1
    candidates="postgres ${SUDO_USER:-} $(stat -f %Su /dev/console 2>/dev/null || true)"
    candidates="$candidates $(stat -f %Su /opt/homebrew/var/postgresql@17 2>/dev/null || true)"
    if command -v brew >/dev/null 2>&1; then
        candidates="$candidates $(stat -f %Su "$(brew --prefix 2>/dev/null)" 2>/dev/null || true)"
    fi
    candidates="$candidates root"
    for u in $candidates; do
        [ -n "$u" ] || continue
        if "$bin/psql" -h "$PG_HOST" -p "$PG_PORT" -U "$u" -d postgres -tAc 'SELECT 1' >/dev/null 2>&1; then
            echo "$u"
            return 0
        fi
    done
    return 1
}

PG_BIN=$(pg_bin_dir) || {
    cat >&2 <<'MSG'
towncompute: PostgreSQL is not installed.

Install Homebrew PostgreSQL 17 and start it, then run this again:

    brew install postgresql@17
    brew services start postgresql@17
    sudo /usr/local/towncompute/bin/towncompute-configure

TownCompute does not bundle PostgreSQL. A helper install does not need it:
    sudo /usr/local/towncompute/bin/towncompute-configure --mode helper
MSG
    exit 1
}

if ! "$PG_BIN/pg_isready" -q -h "$PG_HOST" -p "$PG_PORT" >/dev/null 2>&1; then
    cat >&2 <<'MSG'
towncompute: PostgreSQL is installed but not answering on 127.0.0.1:5432.

Start it, then run this again:

    brew services start postgresql@17
    sudo /usr/local/towncompute/bin/towncompute-configure
MSG
    exit 1
fi

PG_SUPER=$(pg_superuser "$PG_BIN") ||
    die "no PostgreSQL superuser role could sign in on $PG_HOST:$PG_PORT"

run_psql() {
    "$PG_BIN/psql" -h "$PG_HOST" -p "$PG_PORT" -U "$PG_SUPER" -v ON_ERROR_STOP=1 "$@"
}

# --- Secrets: keep on re-run, generate on first install ---------------------
ENC_KEY=$(existing TOWNCOMPUTE_KEY_ENC_KEY)
DB_PASSWORD=$(existing PG_APP_PASSWORD)
[ -n "$ENC_KEY" ] || ENC_KEY=$(random_b64 32)
[ -n "$DB_PASSWORD" ] || DB_PASSWORD=$(random_hex 24)

role_exists=$(run_psql -tAq -d postgres \
    -c "SELECT 1 FROM pg_roles WHERE rolname = 'towncompute'")
if [ "$role_exists" = "1" ]; then
    run_psql -q -d postgres -c "ALTER ROLE towncompute WITH LOGIN CREATEDB PASSWORD '$DB_PASSWORD'"
else
    run_psql -q -d postgres -c "CREATE ROLE towncompute LOGIN CREATEDB PASSWORD '$DB_PASSWORD'"
fi

db_exists=$(run_psql -tAq -d postgres \
    -c "SELECT 1 FROM pg_database WHERE datname = 'towncompute'")
if [ "$db_exists" != "1" ]; then
    run_psql -q -d postgres -c "CREATE DATABASE towncompute OWNER towncompute"
fi

# --- Config -----------------------------------------------------------------
umask 077
tmp=$(mktemp "$CONFIG_DIR/.hub.env.XXXXXX")
cat >"$tmp" <<EOF
TOWNCOMPUTE_MODE=hub
DATABASE_URL=postgres://towncompute:$DB_PASSWORD@$PG_HOST:$PG_PORT/towncompute
PG_APP_PASSWORD=$DB_PASSWORD
TOWNCOMPUTE_KEY_ENC_KEY=$ENC_KEY
BIND_ADDR=0.0.0.0:$SERVICE_PORT
TOWNCOMPUTE_COOKIE_SECURE=0
TOWNCOMPUTE_DASHBOARD_DIR=$INSTALL_DIR/dashboard
TOWNCOMPUTE_DATA_DIR="$ROOT/data"
TOWNCOMPUTE_PG_BIN_DIR=$PG_BIN
TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LUCID_PORT/v1
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE="$ROOT/lucid/identity.key.control-token"
TOWNCOMPUTE_MODEL_DIR="$ROOT/models"
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
LUCIDD_P2P_PORT=$LUCID_P2P_PORT
LUCIDD_BOOTSTRAP_PEERS=$BOOTSTRAP_PEERS
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME="$ROOT"
TOWNCOMPUTE_SEARXNG_PORT=$SEARXNG_PORT
TOWNCOMPUTE_SEARCH_URL=http://127.0.0.1:$SEARXNG_PORT
EOF
if [ -n "$SEARCH_PLAN_MODEL" ]; then
    echo "TOWNCOMPUTE_SEARCH_PLAN_MODEL=$SEARCH_PLAN_MODEL" >>"$tmp"
fi
chown "root:$GROUP_NAME" "$tmp"
chmod 640 "$tmp"
mv -f "$tmp" "$ENV_FILE"

helper_agent_off
launchd_bootout "$SERVICE_LABEL"
launchd_bootout "$LUCID_LABEL"
launchd_bootout "$SEARXNG_LABEL"
launchctl enable "system/$LUCID_LABEL" >/dev/null 2>&1 || true
launchctl enable "system/$SERVICE_LABEL" >/dev/null 2>&1 || true
if [ "$SEARXNG_OK" = 1 ]; then
    launchctl enable "system/$SEARXNG_LABEL" >/dev/null 2>&1 || true
fi
apply_bootstrap_flags "$LUCID_PLIST" "$BOOTSTRAP_PEERS"
launchd_bootstrap "$LUCID_LABEL"
launchd_bootstrap "$SERVICE_LABEL"
if [ "$SEARXNG_OK" = 1 ]; then
    launchd_bootstrap "$SEARXNG_LABEL"
else
    launchctl disable "system/$SEARXNG_LABEL" >/dev/null 2>&1 || true
fi

configure_system_tuning

if [ -n "$JOIN" ]; then
    if wait_lucid; then
        if [ -x "$INSTALL_DIR/bin/towncompute-join" ]; then
            "$INSTALL_DIR/bin/towncompute-join" "$JOIN" || true
        else
            echo "towncompute: towncompute-join is missing; join later with it" >&2
        fi
    else
        echo "towncompute: LUCID is not listening yet; run towncompute-join later" >&2
    fi
fi

address=$(ipconfig getifaddr en0 2>/dev/null || true)
[ -n "$address" ] || address=127.0.0.1
echo "towncompute: LUCID API port: $LUCID_PORT"
echo "towncompute: LUCID peer-to-peer port: $LUCID_P2P_PORT"
echo "towncompute: dashboard port: $SERVICE_PORT"
echo "towncompute: web search port: $SEARXNG_PORT"
echo "TownCompute configured. Open http://$address:$SERVICE_PORT/setup"
