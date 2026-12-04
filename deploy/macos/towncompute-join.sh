#!/bin/sh
# Join a hub's circle with a code made on the hub's "Your machines" page:
#
#   sudo /usr/local/towncompute/bin/towncompute-join 'lucid://join/...'
#
# Sends the code to this computer's LUCID and prints the result in plain words.

set -eu

ENV_FILE=/usr/local/etc/towncompute/hub.env

if [ $# -ne 1 ] || [ -z "$1" ]; then
    echo "usage: towncompute-join <lucid://join/...>" >&2
    exit 2
fi
CODE=$1

if [ ! -f "$ENV_FILE" ]; then
    echo "Could not join: TownCompute is not configured on this computer." >&2
    exit 1
fi

read_env() {
    sed -n "s/^$1=//p" "$ENV_FILE" | head -n 1 | sed 's/^"//; s/"$//'
}

PORT=$(read_env LUCIDD_PORT)
[ -n "$PORT" ] || PORT=11435
TOKEN_FILE=$(read_env TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE)
[ -n "$TOKEN_FILE" ] || TOKEN_FILE="/Library/Application Support/TownCompute/lucid/identity.key.control-token"

if [ ! -f "$TOKEN_FILE" ]; then
    echo "Could not join: LUCID is not running on this computer yet." >&2
    exit 1
fi
if ! command -v curl >/dev/null 2>&1; then
    echo "Could not join: curl is not installed." >&2
    exit 1
fi

TOKEN=$(cat "$TOKEN_FILE")
ESCAPED=$(printf '%s' "$CODE" | sed 's/\\/\\\\/g; s/"/\\"/g')
BODY=$(mktemp)
trap 'rm -f "$BODY"' EXIT

HTTP=$(curl -s -o "$BODY" -w '%{http_code}' --max-time 60 \
    -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
    --data-binary "{\"invitation\":\"$ESCAPED\"}" \
    "http://127.0.0.1:$PORT/api/lucid/enroll" 2>/dev/null || true)
[ -n "$HTTP" ] || HTTP=000

MESSAGE=$(sed -n 's/.*"message"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY" | head -n 1)
STATE=$(sed -n 's/.*"state"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY" | head -n 1)

case "$HTTP" in
202)
    if [ "$STATE" = connected ]; then
        echo "Joined."
    elif [ -n "$MESSAGE" ]; then
        echo "Waiting for the hub to accept. $MESSAGE"
    else
        echo "Waiting for the hub to accept."
    fi
    exit 0
    ;;
000)
    echo "Could not join: LUCID is not running on this computer." >&2
    exit 1
    ;;
*)
    [ -n "$MESSAGE" ] || MESSAGE="the hub did not accept the code (HTTP $HTTP)"
    echo "Could not join: $MESSAGE" >&2
    exit 1
    ;;
esac
