#!/bin/sh
# TownCompute uninstall. Run as root:
#
#   sudo /usr/local/towncompute/uninstall.sh           # keeps data and config
#   sudo /usr/local/towncompute/uninstall.sh --purge   # removes everything
#
# A plain uninstall stops and unloads both daemons and deletes the program
# files. It keeps the hub data, hub.env (with its secrets), the database and the
# hidden _towncompute user, so a reinstall resumes with the same organization.
# --purge also drops the database and role, deletes the data and configuration,
# and removes the user and group.

set -u

PURGE=0
[ "${1:-}" = "--purge" ] && PURGE=1

ROOT="/Library/Application Support/TownCompute"
CONFIG_DIR=/usr/local/etc/towncompute
INSTALL_DIR=/usr/local/towncompute
LOG_DIR=/Library/Logs/TownCompute
USER_NAME=_towncompute
GROUP_NAME=_towncompute

# --- Stop and unload --------------------------------------------------------
for label in org.towncompute.service org.towncompute.lucid; do
    launchctl bootout "system/$label" 2>/dev/null || true
done
rm -f /Library/LaunchDaemons/org.towncompute.service.plist \
    /Library/LaunchDaemons/org.towncompute.lucid.plist

# --- Program files ----------------------------------------------------------
rm -rf "$INSTALL_DIR"
pkgutil --forget org.towncompute.hub >/dev/null 2>&1 || true

if [ "$PURGE" -ne 1 ]; then
    echo "TownCompute uninstalled. Data, configuration and the database were kept."
    echo "Run with --purge to remove them too."
    exit 0
fi

# --- Purge: database and role ----------------------------------------------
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
        if "$bin/psql" -h 127.0.0.1 -p 5432 -U "$u" -d postgres -tAc 'SELECT 1' >/dev/null 2>&1; then
            echo "$u"
            return 0
        fi
    done
    return 1
}

PG_BIN=$(pg_bin_dir || true)
if [ -n "$PG_BIN" ] && "$PG_BIN/pg_isready" -q -h 127.0.0.1 -p 5432 >/dev/null 2>&1; then
    PG_SUPER=$(pg_superuser "$PG_BIN" || true)
    if [ -n "$PG_SUPER" ]; then
        "$PG_BIN/dropdb" -h 127.0.0.1 -p 5432 -U "$PG_SUPER" --if-exists towncompute \
            >/dev/null 2>&1 || true
        "$PG_BIN/dropuser" -h 127.0.0.1 -p 5432 -U "$PG_SUPER" --if-exists towncompute \
            >/dev/null 2>&1 || true
    fi
fi

# --- Purge: data, configuration, user --------------------------------------
rm -rf "$ROOT" "$CONFIG_DIR" "$LOG_DIR"
dscl . -delete "/Users/$USER_NAME" >/dev/null 2>&1 || true
dscl . -delete "/Groups/$GROUP_NAME" >/dev/null 2>&1 || true

echo "TownCompute purged. Data, configuration, database, user and group removed."
exit 0
