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
# and removes the user and group. The PostgreSQL that ships with the hub is
# stopped by both; its database folder goes only with --purge.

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
for label in org.towncompute.service org.towncompute.lucid org.towncompute.searxng org.towncompute.update org.towncompute.role org.towncompute.helper-agent; do
    launchctl bootout "system/$label" 2>/dev/null || true
done
# The bundled PostgreSQL stops last, after the service that uses it: a fast
# shutdown first, then its job is unloaded (a clean exit is not restarted).
# Its data stays in pgdata, like the rest of the hub data, unless --purge.
PG_DATA="$ROOT/pgdata"
if [ -x "$INSTALL_DIR/postgres/bin/pg_ctl" ] && [ -f "$PG_DATA/postmaster.pid" ]; then
    (cd / && sudo -u "$USER_NAME" "$INSTALL_DIR/postgres/bin/pg_ctl" stop -D "$PG_DATA" -m fast -s) >/dev/null 2>&1 || true
fi
launchctl bootout "system/org.towncompute.postgres" 2>/dev/null || true
rm -f /Library/LaunchDaemons/org.towncompute.postgres.plist \
    /Library/LaunchDaemons/org.towncompute.service.plist \
    /Library/LaunchDaemons/org.towncompute.lucid.plist \
    /Library/LaunchDaemons/org.towncompute.searxng.plist \
    /Library/LaunchDaemons/org.towncompute.update.plist \
    /Library/LaunchDaemons/org.towncompute.role.plist \
    /Library/LaunchDaemons/org.towncompute.helper-agent.plist

# --- Put back the power, clock and firewall settings ------------------------
# towncompute-configure saved what it changed in config/system-tuning.state.
undo_system_tuning() {
    state_file=$CONFIG_DIR/system-tuning.state
    [ -f "$state_file" ] || return 0
    PMSET_SLEEP_PRIOR=
    NETWORKTIME_PRIOR=
    FIREWALL_APPS=
    # shellcheck source=/dev/null
    . "$state_file" 2>/dev/null || true
    if [ -n "$PMSET_SLEEP_PRIOR" ] && command -v pmset >/dev/null 2>&1; then
        pmset -c sleep "$PMSET_SLEEP_PRIOR" >/dev/null 2>&1 || true
        echo "TownCompute: plugged-in sleep restored to $PMSET_SLEEP_PRIOR minutes."
    fi
    if [ "$NETWORKTIME_PRIOR" = off ] && command -v systemsetup >/dev/null 2>&1; then
        systemsetup -setusingnetworktime off >/dev/null 2>&1 || true
        echo "TownCompute: network time turned off again (it was off before the install)."
    fi
    if [ -n "$FIREWALL_APPS" ]; then
        sfw=/usr/libexec/ApplicationFirewall/socketfilterfw
        [ -x "$sfw" ] || sfw=$(command -v socketfilterfw 2>/dev/null || true)
        if [ -n "$sfw" ]; then
            for app in $FIREWALL_APPS; do
                "$sfw" --remove "$app" >/dev/null 2>&1 || true
            done
            echo "TownCompute: firewall entries removed."
        fi
    fi
    rm -f "$state_file"
}

undo_system_tuning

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

PURGE_FAILED=0
# A hub on the bundled PostgreSQL keeps its database in $ROOT/pgdata, which the
# purge below removes with the rest of the data; nothing to drop by hand.
PG_BIN=
if ! grep -qx 'TOWNCOMPUTE_PG_BUNDLED=1' "$CONFIG_DIR/hub.env" 2>/dev/null; then
    PG_BIN=$(pg_bin_dir || true)
fi
if [ -n "$PG_BIN" ] && "$PG_BIN/pg_isready" -q -h 127.0.0.1 -p 5432 >/dev/null 2>&1; then
    PG_SUPER=$(pg_superuser "$PG_BIN" || true)
    DROP_DB=0
    DROP_ROLE=0
    # Prefer the local socket (the administrator who installed PostgreSQL is
    # normally its superuser there); fall back to the passwordless TCP attempt.
    if "$PG_BIN/dropdb" --if-exists towncompute >/dev/null 2>&1; then
        DROP_DB=1
    elif [ -n "$PG_SUPER" ] &&
        "$PG_BIN/dropdb" -h 127.0.0.1 -p 5432 -U "$PG_SUPER" --if-exists towncompute >/dev/null 2>&1; then
        DROP_DB=1
    fi
    if "$PG_BIN/dropuser" --if-exists towncompute >/dev/null 2>&1; then
        DROP_ROLE=1
    elif [ -n "$PG_SUPER" ] &&
        "$PG_BIN/dropuser" -h 127.0.0.1 -p 5432 -U "$PG_SUPER" --if-exists towncompute >/dev/null 2>&1; then
        DROP_ROLE=1
    fi
    if [ "$DROP_DB" -ne 1 ] || [ "$DROP_ROLE" -ne 1 ]; then
        PURGE_FAILED=1
        echo "TownCompute: could not drop the 'towncompute' database and role." >&2
        echo "TownCompute: PostgreSQL did not accept a passwordless connection. Drop them as a superuser:" >&2
        echo "    $PG_BIN/dropdb --if-exists towncompute" >&2
        echo "    $PG_BIN/dropuser --if-exists towncompute" >&2
    fi
fi

# --- Purge: data, configuration, user --------------------------------------
rm -rf "$ROOT" "$CONFIG_DIR" "$LOG_DIR"
dscl . -delete "/Users/$USER_NAME" >/dev/null 2>&1 || true
dscl . -delete "/Groups/$GROUP_NAME" >/dev/null 2>&1 || true

if [ "$PURGE_FAILED" -ne 0 ]; then
    echo "TownCompute files were removed, but the database or role could not be dropped. See the messages above." >&2
    exit 1
fi

echo "TownCompute purged. Data, configuration, database, user and group removed."
exit 0
