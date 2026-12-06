#!/bin/sh
# PostgreSQL-unit and firewall policy for towncompute-configure.
#
# Sourced by towncompute-configure (and sourced directly by the tests, with a
# fake systemctl/ufw/firewall-cmd on PATH). The package uses the distribution's
# PostgreSQL, so a helper conversion must only stop and disable the units this
# package itself enabled: every other cluster on a shared server keeps running.

# record_postgres_units STATE_FILE UNIT...: save the units this hub configure
# run enabled/started. A later helper conversion reads this list.
record_postgres_units() {
    state_file=$1
    shift
    {
        for unit in "$@"; do
            [ -n "$unit" ] || continue
            printf '%s\n' "$unit"
        done
    } >"$state_file"
}

# stop_recorded_postgres_units STATE_FILE: stop and disable exactly the units
# recorded when this package configured the hub. Without a record (an install
# from a version that did not keep one) nothing is touched: leaving a database
# running is safer than stopping someone else's.
stop_recorded_postgres_units() {
    state_file=$1
    [ -f "$state_file" ] || return 1
    while IFS= read -r unit; do
        [ -n "$unit" ] || continue
        systemctl disable "$unit" >/dev/null 2>&1 || true
        systemctl stop "$unit" >/dev/null 2>&1 || true
    done <"$state_file"
    return 0
}

# open_tcp_ports PORT...: open each port when a distribution firewall is active.
# Does nothing when there is none.
open_tcp_ports() {
    if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; then
        for port in "$@"; do
            [ -n "$port" ] || continue
            ufw allow "$port/tcp" >/dev/null 2>&1 || true
        done
    elif command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; then
        for port in "$@"; do
            [ -n "$port" ] || continue
            firewall-cmd --permanent --add-port="$port/tcp" >/dev/null 2>&1 || true
        done
        firewall-cmd --reload >/dev/null 2>&1 || true
    fi
}

# close_tcp_ports PORT...: remove the rules open_tcp_ports added (used by purge).
close_tcp_ports() {
    if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; then
        for port in "$@"; do
            [ -n "$port" ] || continue
            ufw delete allow "$port/tcp" >/dev/null 2>&1 || true
        done
    elif command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; then
        for port in "$@"; do
            [ -n "$port" ] || continue
            firewall-cmd --permanent --remove-port="$port/tcp" >/dev/null 2>&1 || true
        done
        firewall-cmd --reload >/dev/null 2>&1 || true
    fi
}
