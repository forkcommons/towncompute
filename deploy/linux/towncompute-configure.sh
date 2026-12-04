#!/bin/sh
# TownCompute Linux configuration. Runs as root from the package postinst (and
# can be re-run by hand after an upgrade):
#
#   sudo /opt/towncompute/bin/towncompute-configure
#
# It creates the hub data directories, generates the secrets once (a re-run
# keeps them), creates the PostgreSQL role and database with the distribution's
# PostgreSQL, and writes /etc/towncompute/hub.env, which both systemd units read.
# Secrets are never printed.

set -eu

ROOT=/var/lib/towncompute
CONFIG_DIR=/etc/towncompute
ENV_FILE=$CONFIG_DIR/hub.env
INSTALL_DIR=/opt/towncompute
SERVICE_PORT=8090
LUCID_PORT=11435
PG_PORT=5432
PG_HOST=127.0.0.1

random_hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
random_b64() { head -c "$1" /dev/urandom | base64 | tr -d '\n'; }

existing() {
    [ -f "$ENV_FILE" ] || return 0
    sed -n "s/^$1=//p" "$ENV_FILE" | head -n 1
}

pg_bin_dir() {
    find /usr/lib/postgresql -mindepth 2 -maxdepth 2 -type d -name bin 2>/dev/null |
        sort -V | tail -n 1
}

# --- User and directories ---------------------------------------------------
if ! getent group towncompute >/dev/null 2>&1; then
    addgroup --system towncompute
fi
if ! getent passwd towncompute >/dev/null 2>&1; then
    adduser --system --ingroup towncompute --home "$ROOT" --no-create-home \
        --shell /usr/sbin/nologin --gecos "TownCompute" towncompute
fi
install -d -o towncompute -g towncompute -m 0750 \
    "$ROOT" "$ROOT/data" "$ROOT/lucid" "$ROOT/models" "$ROOT/backups"
install -d -o root -g towncompute -m 0750 "$CONFIG_DIR"

# --- PostgreSQL -------------------------------------------------------------
PG_BIN=$(pg_bin_dir)
if [ -z "$PG_BIN" ] || [ ! -x "$PG_BIN/psql" ]; then
    echo "towncompute: no PostgreSQL server tools under /usr/lib/postgresql/*/bin" >&2
    exit 1
fi

if [ -d /run/systemd/system ]; then
    systemctl start postgresql.service 2>/dev/null || true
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
        -c "ALTER ROLE towncompute WITH LOGIN PASSWORD '$DB_PASSWORD'"
else
    runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -q -d postgres \
        -c "CREATE ROLE towncompute LOGIN PASSWORD '$DB_PASSWORD'"
fi

db_exists=$(runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -tAq -d postgres \
    -c "SELECT 1 FROM pg_database WHERE datname = 'towncompute'")
if [ "$db_exists" != "1" ]; then
    runuser -u postgres -- "$PG_BIN/psql" -v ON_ERROR_STOP=1 -q -d postgres \
        -c "CREATE DATABASE towncompute OWNER towncompute"
fi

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
TOWNCOMPUTE_DATA_DIR=$ROOT/data
TOWNCOMPUTE_PG_BIN_DIR=$PG_BIN
TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LUCID_PORT/v1
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$ROOT/lucid/identity.key.control-token
LUCIDD_HOST=127.0.0.1
LUCIDD_PORT=$LUCID_PORT
LUCIDD_LLAMA_RUNTIME_FLAVOR=$LLAMA_RUNTIME_FLAVOR
LUCIDD_LLAMA_SERVER_BINARY=$LLAMA_SERVER_BINARY
TOWNCOMPUTE_INSTALL_DIR=$INSTALL_DIR
TOWNCOMPUTE_HOME=$ROOT
EOF
chown root:towncompute "$tmp"
chmod 600 "$tmp"
mv -f "$tmp" "$ENV_FILE"

address=$(hostname -I 2>/dev/null | awk '{print $1}')
[ -n "$address" ] || address=127.0.0.1
echo "TownCompute configured. Open http://$address:$SERVICE_PORT/setup"
