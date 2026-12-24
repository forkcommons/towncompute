#!/bin/sh
# Join a hub with the one code from the hub's "Your computers" page:
#
#   sudo /usr/local/towncompute/bin/towncompute-join 'tcjoin1....'
#
# The code carries the hub's network address, its peer id, a single-use back
# token and an invitation. This script saves the address, restarts LUCID with
# it, enrolls, asks the hub to enroll back, then offers this computer's models.

set -eu

# The two paths are overridable so the join logic can be tested without a
# macOS install; the defaults are the installed locations.
ENV_FILE=${TOWNCOMPUTE_ENV_FILE:-/usr/local/etc/towncompute/hub.env}
PLIST=${TOWNCOMPUTE_PLIST:-/Library/LaunchDaemons/org.towncompute.lucid.plist}
LABEL=org.towncompute.lucid

usage() {
    echo "usage: towncompute-join <tcjoin1...>" >&2
    exit 2
}

[ $# -eq 1 ] || usage
[ -n "$1" ] || usage
CODE=$1

die() {
    echo "Could not join: $*" >&2
    exit 1
}

read_env() {
    sed -n "s/^$1=//p" "$ENV_FILE" 2>/dev/null | head -n 1 | sed 's/^"//; s/"$//'
}

# --- Decode the one join code ------------------------------------------------
case "$CODE" in
tcjoin1.*) BODY=${CODE#tcjoin1.} ;;
*) die "That is not a TownCompute join code. It should start with tcjoin1." ;;
esac
[ -n "$BODY" ] || die "That is not a TownCompute join code. It should start with tcjoin1."
case $((${#BODY} % 4)) in
2) BODY="$BODY==" ;;
3) BODY="$BODY=" ;;
esac
URLSAFE=$(printf '%s' "$BODY" | tr '_-' '/+')
if printf '%s' "$URLSAFE" | base64 -d >/dev/null 2>&1; then
    JSON=$(printf '%s' "$URLSAFE" | base64 -d 2>/dev/null)
elif printf '%s' "$URLSAFE" | base64 -D >/dev/null 2>&1; then
    JSON=$(printf '%s' "$URLSAFE" | base64 -D 2>/dev/null)
else
    die "That is not a TownCompute join code. Ask the hub for a new one."
fi
[ -n "$JSON" ] || die "That is not a TownCompute join code. Ask the hub for a new one."

json_field() {
    printf '%s' "$JSON" | sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p" | head -n 1
}

INVITATION=$(json_field invitation)
BACK_TOKEN=$(json_field back_token)
HUB_URL=$(json_field hub_url)
[ -n "$INVITATION" ] || die "That join code is incomplete. Ask the hub for a new one."
[ -n "$BACK_TOKEN" ] || die "That join code is incomplete. Ask the hub for a new one."
[ -n "$HUB_URL" ] || die "That join code is incomplete. Ask the hub for a new one."

BOOTSTRAP=$(printf '%s' "$JSON" | sed -n 's/.*"bootstrap":\[\([^]]*\)\].*/\1/p' | sed 's/"//g; s/ //g')
[ -n "$BOOTSTRAP" ] || die "That join code has no hub address. Ask the hub for a new one."

# Every address comes from an untrusted code and ends up in hub.env and in the
# launchd plist, which launchd runs through /bin/sh -c. Accept only a libp2p
# multiaddr with a host, a TCP port and, optionally, the hub's peer ID
# (/p2p/<base58>, which every real join code carries); anything else is
# rejected before a file is touched.
valid_multiaddr() {
    printf '%s' "$1" | grep -Eq \
        '^/(ip4/[0-9]{1,3}(\.[0-9]{1,3}){3}|ip6/[0-9A-Fa-f:]+|dns4?/[A-Za-z0-9.-]+|dns6/[A-Za-z0-9.-]+)/tcp/[0-9]{1,5}(/p2p/[1-9A-HJ-NP-Za-km-z]+)?$'
}
BOOTSTRAP_FLAGS=""
set -f
OLD_IFS=$IFS
IFS=','
for address in $BOOTSTRAP; do
    IFS=$OLD_IFS
    [ -n "$address" ] || continue
    valid_multiaddr "$address" || die "That join code has an invalid hub address. Ask the hub for a new one."
    BOOTSTRAP_FLAGS="$BOOTSTRAP_FLAGS --bootstrap-peer \"$address\""
    BOOTSTRAP_OK="${BOOTSTRAP_OK:+$BOOTSTRAP_OK,}$address"
done
IFS=$OLD_IFS
set +f
[ -n "${BOOTSTRAP_OK:-}" ] || die "That join code has no hub address. Ask the hub for a new one."
BOOTSTRAP=$BOOTSTRAP_OK

if [ ! -f "$ENV_FILE" ]; then
    die "TownCompute is not configured on this computer."
fi
PORT=$(read_env LUCIDD_PORT)
[ -n "$PORT" ] || PORT=11435
TOKEN_FILE=$(read_env TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE)
[ -n "$TOKEN_FILE" ] || TOKEN_FILE="/Library/Application Support/TownCompute/lucid/identity.key.control-token"
command -v curl >/dev/null 2>&1 || die "curl is not installed."
[ -f "$PLIST" ] || die "The LUCID service file is missing. Reinstall TownCompute."

# --- Save the hub's addresses and restart LUCID with them -------------------
# Keep a backup of both files the join changes (the Linux join keeps one for
# its drop-in). A failed join puts them back, so LUCID never keeps hunting a hub
# this computer did not join.
ENV_BACKUP=$(mktemp)
PLIST_BACKUP=$(mktemp)
cp "$ENV_FILE" "$ENV_BACKUP"
cp "$PLIST" "$PLIST_BACKUP"
ENV_CHANGED=0
PLIST_CHANGED=0
restore_on_failure() {
    status=$?
    if [ "$status" -ne 0 ]; then
        if [ "$ENV_CHANGED" = 1 ]; then cp "$ENV_BACKUP" "$ENV_FILE"; fi
        if [ "$PLIST_CHANGED" = 1 ]; then cp "$PLIST_BACKUP" "$PLIST"; fi
    fi
    rm -f "$ENV_BACKUP" "$PLIST_BACKUP" "${BODY_FILE:-}"
    exit "$status"
}
trap restore_on_failure EXIT

TMP_ENV=$(mktemp)
awk -v k=LUCIDD_BOOTSTRAP_PEERS -v v="$BOOTSTRAP" '
    BEGIN { done = 0 }
    $0 ~ "^" k "=" { print k "=" v; done = 1; next }
    { print }
    END { if (!done) print k "=" v }
' "$ENV_FILE" >"$TMP_ENV"
cat "$TMP_ENV" >"$ENV_FILE"
ENV_CHANGED=1
rm -f "$TMP_ENV"

# Save the hub's web address too, for the helper's update agent. It is always
# https (the agent accepts the hub's certificate for its version call only).
# The value comes from the join code, so only plain address characters are kept.
SAVED_HUB_URL=$(printf '%s' "$HUB_URL" | sed 's|^http://|https://|; s|/*$||')
case "$SAVED_HUB_URL" in
https://?*)
    case "${SAVED_HUB_URL#https://}" in
    *[!A-Za-z0-9.:_\[\]-]*) SAVED_HUB_URL= ;;
    esac
    ;;
*) SAVED_HUB_URL= ;;
esac
if [ -n "$SAVED_HUB_URL" ]; then
    TMP_ENV=$(mktemp)
    awk -v k=TOWNCOMPUTE_HUB_URL -v v="$SAVED_HUB_URL" '
        BEGIN { done = 0 }
        $0 ~ "^" k "=" { print k "=" v; done = 1; next }
        { print }
        END { if (!done) print k "=" v }
    ' "$ENV_FILE" >"$TMP_ENV"
    cat "$TMP_ENV" >"$ENV_FILE"
    rm -f "$TMP_ENV"
fi

# Replace any bootstrap flags from an earlier join, then add these. The
# addresses passed the multiaddr check above, so the sed text cannot carry a
# quote, space or shell metacharacter into the plist.
TMP_PLIST=$(mktemp)
sed -E 's/ --bootstrap-peer [^ <]+//g' "$PLIST" >"$TMP_PLIST"
sed "s|--no-default-bootstrap|--no-default-bootstrap$BOOTSTRAP_FLAGS|" \
    "$TMP_PLIST" >"$TMP_PLIST.new"
cat "$TMP_PLIST.new" >"$PLIST"
PLIST_CHANGED=1
rm -f "$TMP_PLIST" "$TMP_PLIST.new"

launchctl bootout system "$PLIST" 2>/dev/null || true
launchctl bootstrap system "$PLIST" 2>/dev/null || launchctl load -w "$PLIST" ||
    die "LUCID did not restart. See /Library/Logs/TownCompute/lucid.log."

i=0
while [ $i -lt 60 ]; do
    if curl -s --max-time 3 -H "Authorization: Bearer $(cat "$TOKEN_FILE" 2>/dev/null || true)" \
        "http://127.0.0.1:$PORT/api/lucid/status" >/dev/null 2>&1; then
        break
    fi
    i=$((i + 1))
    sleep 2
done
[ $i -lt 60 ] || die "LUCID did not come back after the restart. See the logs."

lucid_post() {
    path=$1
    body=$2
    curl -s -o "$BODY_FILE" -w '%{http_code}' --max-time 60 \
        -H "Authorization: Bearer $(cat "$TOKEN_FILE")" \
        -H 'content-type: application/json' \
        --data-binary "$body" \
        "http://127.0.0.1:$PORT/api/lucid$path"
}

lucid_get() {
    curl -s --max-time 15 -H "Authorization: Bearer $(cat "$TOKEN_FILE")" \
        "http://127.0.0.1:$PORT/api/lucid$1"
}

# --- Enroll, and re-send once if a restart put it back to idle --------------
BODY_FILE=$(mktemp)
ESCAPED_INVITATION=$(printf '%s' "$INVITATION" | sed 's/\\/\\\\/g; s/"/\\"/g')
HTTP=$(lucid_post /enroll "{\"invitation\":\"$ESCAPED_INVITATION\"}" || true)
[ -n "$HTTP" ] || HTTP=000
case "$HTTP" in
000) die "LUCID is not answering on this computer." ;;
2*) ;;
*) die "$(sed -n 's/.*"message"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY_FILE" | head -n 1)" ;;
esac

# TownCompute's own engine says at once that the hub refused the code.
refused() {
    printf '%s' "$(lucid_get /status 2>/dev/null || true)" \
        | sed -n 's/.*"enrollment":{\([^}]*\)}.*/\1/p' \
        | grep -q '"refused":true'
}

enrollment_state() {
    status=$(lucid_get /status 2>/dev/null || true)
    printf '%s' "$status" \
        | sed -n 's/.*"enrollment":{\([^}]*\)}.*/\1/p' \
        | sed -n 's/.*"state":"\([^"]*\)".*/\1/p'
}

was_pending=0
resent=0
joined=0
i=0
while [ $i -lt 60 ]; do
    STATE=$(enrollment_state)
    if refused; then
        break
    fi
    case "$STATE" in
    connected | authorized | enrolled)
        joined=1
        break
        ;;
    pending) was_pending=1 ;;
    idle)
        if [ "$was_pending" = 1 ] && [ "$resent" = 0 ]; then
            lucid_post /enroll "{\"invitation\":\"$ESCAPED_INVITATION\"}" >/dev/null || true
            resent=1
        fi
        ;;
    esac
    if printf '%s' "$(lucid_get /status 2>/dev/null || true)" | grep -q '"state":"connected"'; then
        joined=1
        break
    fi
    i=$((i + 1))
    sleep 2
done
[ "$joined" = 1 ] || die "the hub did not accept this computer. Ask the hub for a new code."

# --- Trust both ways: make our invitation and let the hub enroll back -------
HELPER_INVITATION=""
HTTP=$(lucid_post /invitations '{}' || true)
if [ "$HTTP" = 201 ] || [ "$HTTP" = 200 ]; then
    HELPER_INVITATION=$(sed -n 's/.*"invitation"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY_FILE" | head -n 1)
fi
if [ -n "$HELPER_INVITATION" ]; then
    ESCAPED_HELPER=$(printf '%s' "$HELPER_INVITATION" | sed 's/\\/\\\\/g; s/"/\\"/g')
    BACK_HTTP=$(curl -s -o "$BODY_FILE" -w '%{http_code}' --max-time 60 \
        -H 'content-type: application/json' \
        --data-binary "{\"back_token\":\"$BACK_TOKEN\",\"invitation\":\"$ESCAPED_HELPER\"}" \
        "${HUB_URL%/}/helper/enroll-back" 2>/dev/null || true)
    case "$BACK_HTTP" in
    2*) ;;
    *) echo "Joined, but the hub could not enroll back. The hub may not be able to use this computer yet." >&2 ;;
    esac
fi

# --- Offer every model already on this computer -----------------------------
OFFERED=""
MODELS=$(lucid_get /models 2>/dev/null || true)
ROWS=$(printf '%s' "$MODELS" | tr '}' '\n' | grep '"available_locally":true' || true)
OLD_IFS=$IFS
IFS='
'
for row in $ROWS; do
    name=$(printf '%s' "$row" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$name" ] || name=$(printf '%s' "$row" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$name" ] || continue
    ESCAPED_NAME=$(printf '%s' "$name" | sed 's/\\/\\\\/g; s/"/\\"/g')
    lucid_post /provide "{\"model_name\":\"$ESCAPED_NAME\",\"enable\":true,\"confirm_permission\":true}" >/dev/null || true
    if [ -n "$OFFERED" ]; then OFFERED="$OFFERED, $name"; else OFFERED=$name; fi
done
IFS=$OLD_IFS

if [ -n "$OFFERED" ]; then
    echo "Joined the hub. This computer now offers: $OFFERED"
else
    echo "Joined the hub. This computer has no models to offer yet."
fi
