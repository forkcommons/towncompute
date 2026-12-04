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
#           /usr/local/etc/towncompute/hub.env, and loads both launchd jobs.
#   helper  Only LUCID and its launchd job: no PostgreSQL role or database is
#           created, and the TownCompute service job is unloaded. --join sends
#           the code to this computer's LUCID once it is listening.
# Secrets are never printed.
#
# PostgreSQL is not bundled. A hub install needs a running Homebrew PostgreSQL;
# a helper install does not.

set -eu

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

MODE=
JOIN=

usage() {
    sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
    case "$1" in
    --mode) MODE=${2:?--mode needs hub or helper}; shift 2 ;;
    --join) JOIN=${2:?--join needs the invitation code}; shift 2 ;;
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

if [ -z "$MODE" ]; then
    MODE=$(existing TOWNCOMPUTE_MODE)
    [ -n "$MODE" ] || MODE=hub
fi
case "$MODE" in
hub | helper) ;;
*) echo "towncompute-configure: unknown mode '$MODE'; use hub or helper" >&2; exit 2 ;;
esac

launchd_bootout() { launchctl bootout "system/$1" >/dev/null 2>&1 || true; }
launchd_bootstrap() { launchctl bootstrap system "/Library/LaunchDaemons/$1.plist" >/dev/null 2>&1 || true; }

wait_lucid() {
    tries=0
    until /usr/bin/nc -z 127.0.0.1 "$LUCID_PORT" >/dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 60 ] || return 1
        sleep 1
    done
    return 0
}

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

# LUCID's /api/lucid/runtime reports the binary recorded in node.toml, not the
# --llama-server-binary flag. Pin the shipped runtime here and pass this file
# with --node-config so the dashboard shows the engine as ready.
llama_sha=$(shasum -a 256 "$LLAMA_SERVER_BINARY" | awk '{ print $1 }')
tmp=$(mktemp "$ROOT/lucid/.node.toml.XXXXXX")
cat >"$tmp" <<EOF
schema = 1
llama_server_binary = "$LLAMA_SERVER_BINARY"
llama_server_sha256 = "$llama_sha"
EOF
chown "$USER_NAME:$GROUP_NAME" "$tmp"
chmod 0640 "$tmp"
mv -f "$tmp" "$ROOT/lucid/node.toml"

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
EOF
    chown "root:$GROUP_NAME" "$tmp"
    chmod 640 "$tmp"
    mv -f "$tmp" "$ENV_FILE"

    # A helper keeps no TownCompute service, at boot either.
    launchctl disable "system/$SERVICE_LABEL" >/dev/null 2>&1 || true
    launchd_bootout "$SERVICE_LABEL"
    launchd_bootout "$LUCID_LABEL"
    launchctl enable "system/$LUCID_LABEL" >/dev/null 2>&1 || true
    launchd_bootstrap "$LUCID_LABEL"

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

    echo "TownCompute helper configured. This computer adds its AI power to a hub."
    echo "Add it to a hub with: sudo towncompute-join <code>"
    exit 0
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
    run_psql -q -d postgres -c "ALTER ROLE towncompute WITH LOGIN PASSWORD '$DB_PASSWORD'"
else
    run_psql -q -d postgres -c "CREATE ROLE towncompute LOGIN PASSWORD '$DB_PASSWORD'"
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
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME="$ROOT"
EOF
chown "root:$GROUP_NAME" "$tmp"
chmod 640 "$tmp"
mv -f "$tmp" "$ENV_FILE"

launchd_bootout "$SERVICE_LABEL"
launchd_bootout "$LUCID_LABEL"
launchctl enable "system/$LUCID_LABEL" >/dev/null 2>&1 || true
launchctl enable "system/$SERVICE_LABEL" >/dev/null 2>&1 || true
launchd_bootstrap "$LUCID_LABEL"
launchd_bootstrap "$SERVICE_LABEL"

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
echo "TownCompute configured. Open http://$address:$SERVICE_PORT/setup"
