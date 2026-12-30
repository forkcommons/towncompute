#!/bin/sh
# Show what this TownCompute computer is doing:
#
#   sudo /usr/local/towncompute/bin/towncompute-status
#
# Prints the mode (hub or helper), whether LUCID is running, whether its engine
# is ready, how many approved peers are linked (and how many computers were seen
# on the network), and the TownCompute service state on a hub.

set -eu

ENV_FILE=/usr/local/etc/towncompute/hub.env
SERVICE_LABEL=org.towncompute.service
LUCID_LABEL=org.towncompute.lucid

if [ "$(id -u)" -ne 0 ] && [ ! -r "$ENV_FILE" ]; then
    echo "Run this with sudo: sudo /usr/local/towncompute/bin/towncompute-status" >&2
    exit 1
fi

if [ ! -f "$ENV_FILE" ]; then
    echo "TownCompute is not configured on this computer." >&2
    exit 1
fi

read_env() {
    sed -n "s/^$1=//p" "$ENV_FILE" | head -n 1 | sed 's/^"//; s/"$//'
}

launch_state() {
    launchctl print "system/$1" 2>&1 |
        awk -F'= ' '/^[[:space:]]*state = /{ print $2; exit }'
}

# --- dashboard address ---
# Where the hub's dashboard answers, from the address it listens on (BIND_ADDR,
# the last line, as the service gets it).
dashboard_url() {
    bind=$(tr -d '\r"\047' <"$ENV_FILE" | sed -n 's/^[[:space:]]*//; s/^export[[:space:]][[:space:]]*//; s/^BIND_ADDR=[[:space:]]*//p' | tail -n 1 | sed 's/[[:space:]].*//')
    port=${bind##*:}
    host=${bind%:*}
    case "$port" in '' | *[!0-9]*) port=8090 ;; esac
    case "$host" in
    '' | 0.0.0.0 | '[::]') host=$(hostname 2>/dev/null || echo localhost) ;;
    127.0.0.1 | '[::1]') host=localhost ;;
    esac
    echo "http://$host:$port/"
}
# --- end dashboard address ---

MODE=$(read_env TOWNCOMPUTE_MODE)
[ -n "$MODE" ] || MODE=hub
PORT=$(read_env LUCIDD_PORT)
[ -n "$PORT" ] || PORT=11435
TOKEN_FILE=$(read_env TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE)
[ -n "$TOKEN_FILE" ] || TOKEN_FILE="/Library/Application Support/TownCompute/lucid/identity.key.control-token"

echo "mode:      $MODE"

LUCID_STATE=$(launch_state "$LUCID_LABEL")
if [ "$LUCID_STATE" = running ]; then
    echo "lucid:     running on 127.0.0.1:$PORT"
    LUCID_UP=1
elif /usr/bin/nc -z 127.0.0.1 "$PORT" >/dev/null 2>&1; then
    echo "lucid:     running on 127.0.0.1:$PORT"
    LUCID_UP=1
else
    echo "lucid:     down"
    LUCID_UP=0
fi

if [ "$LUCID_UP" = 1 ] && [ -f "$TOKEN_FILE" ] && command -v curl >/dev/null 2>&1; then
    TOKEN=$(cat "$TOKEN_FILE")
    RUNTIME=$(curl -s --max-time 15 -H "Authorization: Bearer $TOKEN" \
        "http://127.0.0.1:$PORT/api/lucid/runtime" 2>/dev/null || true)
    ENGINE=$(printf '%s' "$RUNTIME" | sed -n 's/.*"runtime"[^}]*"status"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$ENGINE" ] || ENGINE=unknown
    echo "engine:    $ENGINE"

    PEERS=$(curl -s --max-time 15 -H "Authorization: Bearer $TOKEN" \
        "http://127.0.0.1:$PORT/api/lucid/peers" 2>/dev/null || true)
    COUNT=$(printf '%s' "$PEERS" | sed -n 's/.*"peer_count"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' | head -n 1)
    [ -n "$COUNT" ] || COUNT=unknown
    # peer_count is every open link, including unapproved helpers that come and
    # go; authorized_peer_count is the real circle. Fall back to the old line
    # when LUCID does not report it.
    STATUS=$(curl -s --max-time 15 -H "Authorization: Bearer $TOKEN" \
        "http://127.0.0.1:$PORT/api/lucid/status" 2>/dev/null || true)
    APPROVED=$(printf '%s' "$STATUS" | sed -n 's/.*"authorized_peer_count"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' | head -n 1)
    if [ -n "$APPROVED" ]; then
        echo "circle:    $APPROVED approved peers linked ($COUNT computers seen)"
    else
        echo "circle:    $COUNT peers"
    fi
else
    if [ "$LUCID_UP" = 0 ]; then
        echo "engine:    unknown (LUCID is down)"
        echo "circle:    unknown (LUCID is down)"
    else
        echo "engine:    unknown"
        echo "circle:    unknown"
    fi
fi

if [ "$MODE" = hub ]; then
    URL=$(dashboard_url)
    DASH_PORT=${URL##*:}
    DASH_PORT=${DASH_PORT%/}
    if [ "$(launch_state "$SERVICE_LABEL")" = running ]; then
        echo "service:   running"
        echo "dashboard: $URL"
    else
        echo "service:   down"
        echo "dashboard: down (port $DASH_PORT)"
    fi
else
    echo "service:   not used (helper computer)"
fi
