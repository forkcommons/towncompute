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
            # An "allow" for the same port would replace the administrator's rule.
            if tcp_port_denied "$port"; then
                echo "towncompute: the firewall denies port $port; that rule stays, so the port is not opened"
                continue
            fi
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

# True when a distribution firewall is on, so opening a port makes a rule.
tcp_firewall_active() {
    { command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; } ||
        { command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; }
}

# True when the distribution firewall already has a rule for the port.
tcp_port_has_rule() {
    if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; then
        ufw status 2>/dev/null | grep -Eq "^$1/tcp( \(v6\))?[[:space:]]+ALLOW"
    elif command -v firewall-cmd >/dev/null 2>&1; then
        firewall-cmd --permanent --query-port="$1/tcp" >/dev/null 2>&1
    else
        return 1
    fi
}

# True when the administrator's rule keeps the port closed: an incoming one,
# from anywhere. A rule against one address, or for outgoing traffic, does not.
tcp_port_denied() {
    command -v ufw >/dev/null 2>&1 &&
        ufw status 2>/dev/null |
        grep -Eq "^$1(/tcp)?( \(v6\))?[[:space:]]+(DENY|REJECT)( IN)?[[:space:]]+Anywhere( \(v6\))?[[:space:]]*($|#|\()"
}

# sync_dashboard_ports RECORD DASHBOARD_PORT [PORT...]: with ports, open them and
# note in RECORD those that had no rule. With none (only this computer reaches
# the hub), remove the dashboard port's rule and the noted ones; a rule someone
# else made, a proxy's 443 for one, stays.
sync_dashboard_ports() {
    record=$1 dashboard=$2
    shift 2
    noted=$(cat "$record" 2>/dev/null | tr -cd '0-9\n' || true)
    if [ $# -eq 0 ]; then
        # With no firewall running nothing can be removed: the note stays.
        tcp_firewall_active || return 0
        # shellcheck disable=SC2046
        close_tcp_ports $(printf '%s\n' "$dashboard" $noted | sort -u -n)
        rm -f "$record"
        return 0
    fi
    # A port noted here that is not wanted any more is closed again.
    keep= stale=
    for port in $noted; do
        case " $* " in
        *" $port "*) keep="$keep $port" ;;
        *) stale="$stale $port" ;;
        esac
    done
    # With no firewall running a rule cannot be removed: it stays noted.
    if tcp_firewall_active; then
        # shellcheck disable=SC2086
        [ -z "$stale" ] || close_tcp_ports $stale
        noted=$keep
    fi
    for wanted in "$@"; do
        ! tcp_firewall_active || tcp_port_denied "$wanted" || tcp_port_has_rule "$wanted" || noted=$(printf '%s\n' $noted "$wanted" | sort -u -n)
    done
    open_tcp_ports "$@"
    if [ -n "$(printf '%s' $noted)" ]; then printf '%s\n' $noted >"$record"; else rm -f "$record"; fi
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
