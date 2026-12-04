#!/bin/sh
# TownCompute macOS configuration. Runs as root from the package postinstall
# (and can be re-run by hand after an upgrade):
#
#   sudo /usr/local/towncompute/bin/towncompute-configure
#
# It creates the hidden service user, the hub data directories, generates the
# secrets once (a re-run keeps them), creates the PostgreSQL role and database
# through the Homebrew PostgreSQL server that is already running, and writes
# /usr/local/etc/towncompute/hub.env, which both launchd jobs read.
# Secrets are never printed.
#
# PostgreSQL is not bundled. If no Homebrew PostgreSQL is found this prints what
# to install and exits nonzero; the package files stay installed.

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

die() { echo "towncompute: $*" >&2; exit 1; }

random_hex() { openssl rand -hex "$1"; }
random_b64() { openssl rand -base64 "$1" | tr -d '\n'; }

existing() {
    [ -f "$ENV_FILE" ] || return 0
    sed -n "s/^$1=//p" "$ENV_FILE" | head -n 1
}

# --- Homebrew PostgreSQL ----------------------------------------------------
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

TownCompute does not bundle PostgreSQL.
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

install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0750 \
    "$ROOT" "$ROOT/data" "$ROOT/lucid" "$ROOT/models" "$ROOT/backups"
install -d -o "$USER_NAME" -g "$GROUP_NAME" -m 0755 "$LOG_DIR"
install -d -o root -g "$GROUP_NAME" -m 0750 "$CONFIG_DIR"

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

address=$(ipconfig getifaddr en0 2>/dev/null || true)
[ -n "$address" ] || address=127.0.0.1
echo "TownCompute configured. Open http://$address:$SERVICE_PORT/setup"
