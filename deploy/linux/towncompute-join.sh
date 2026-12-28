#!/bin/sh
# Join a hub with the one code from the hub's "Your computers" page:
#
#   sudo /opt/towncompute/bin/towncompute-join 'tcjoin1....'
#
# The code carries the hub's network address, its peer id, a single-use back
# token and an invitation. This script saves the address, restarts LUCID with
# it, enrolls, asks the hub to enroll back, then offers this computer's models.

set -eu

# The two paths are overridable so the join logic can be tested without an
# install; the defaults are the installed locations.
ENV_FILE=${TOWNCOMPUTE_ENV_FILE:-/etc/towncompute/hub.env}
UNIT_NAME=towncompute-lucid.service
DROP_IN_DIR=${TOWNCOMPUTE_DROP_IN_DIR:-/etc/systemd/system/$UNIT_NAME.d}
DROP_IN=$DROP_IN_DIR/bootstrap.conf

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
    sed -n "s/^$1=//p" "$ENV_FILE" 2>/dev/null | head -n 1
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
# One `--bootstrap-peer` flag per address.
BOOTSTRAP_FLAGS=$(printf '%s' "$BOOTSTRAP" | awk -F, '{
    for (i = 1; i <= NF; i++) if ($i != "") printf " --bootstrap-peer %s", $i
}')

if [ ! -f "$ENV_FILE" ]; then
    die "TownCompute is not configured on this computer."
fi
PORT=$(read_env LUCIDD_PORT)
[ -n "$PORT" ] || PORT=11435
TOKEN_FILE=$(read_env TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE)
[ -n "$TOKEN_FILE" ] || TOKEN_FILE=/var/lib/towncompute/lucid/identity.key.control-token
command -v curl >/dev/null 2>&1 || die "curl is not installed."
command -v systemctl >/dev/null 2>&1 || die "systemctl is not available."

# --- Find the packaged LUCID unit before changing anything ------------------
# The .deb installs the unit under /lib/systemd/system, not /etc/systemd/system.
# Look where systemd looks, then fall back to systemd itself. Do this first so a
# computer without the unit is left exactly as it was.
find_unit_file() {
    for dir in /etc/systemd/system /lib/systemd/system /usr/lib/systemd/system; do
        if [ -f "$dir/$UNIT_NAME" ]; then
            printf '%s\n' "$dir/$UNIT_NAME"
            return 0
        fi
    done
    return 1
}

UNIT_FILE=$(find_unit_file || true)
EXEC_LINE=""
if [ -n "$UNIT_FILE" ]; then
    EXEC_LINE=$(sed -n 's/^ExecStart=//p' "$UNIT_FILE" | head -n 1)
fi
if [ -z "$EXEC_LINE" ]; then
    # `systemctl cat` also needs systemd, but it knows the install path.
    EXEC_LINE=$(systemctl cat "$UNIT_NAME" 2>/dev/null | sed -n 's/^ExecStart=//p' | head -n 1 || true)
fi
[ -n "$EXEC_LINE" ] || die "The LUCID service file is missing. Reinstall TownCompute."

# --- Save the hub's addresses and restart LUCID with them -------------------
# Keep the old environment file too: if the join fails, the next LUCID start
# must not hunt a hub this computer never joined.
ENV_CHANGED=0
ENV_BACKUP=""
TMP_ENV=""
# Keep the old drop-in (if any) so a failed restart puts LUCID back as it was.
OLD_DROP_IN=$(mktemp)
DROP_IN_EXISTED=0
if [ -f "$DROP_IN" ]; then
    cp "$DROP_IN" "$OLD_DROP_IN"
    DROP_IN_EXISTED=1
fi
restore_drop_in() {
    if [ "$DROP_IN_EXISTED" = 1 ]; then
        cp "$OLD_DROP_IN" "$DROP_IN"
    else
        rm -f "$DROP_IN"
    fi
}
# A failed join leaves this computer as it was: the settings, and LUCID started
# again without the address of a hub it did not join.
DROP_IN_CHANGED=0
BODY_FILE=""
restore_on_failure() {
    status=$?
    # One step that fails must not stop the others.
    set +e
    if [ "$status" -ne 0 ]; then
        if [ "$ENV_CHANGED" = 1 ]; then cp "$ENV_BACKUP" "$ENV_FILE"; fi
        if [ "$DROP_IN_CHANGED" = 1 ]; then
            restore_drop_in
            systemctl daemon-reload || true
            systemctl restart "$UNIT_NAME" || true
        fi
    fi
    rm -f ${OLD_DROP_IN:+"$OLD_DROP_IN"} ${ENV_BACKUP:+"$ENV_BACKUP"} ${TMP_ENV:+"$TMP_ENV"} ${BODY_FILE:+"$BODY_FILE"}
    exit "$status"
}
trap restore_on_failure EXIT
# dash runs the EXIT trap after a signal only when the signal is trapped too.
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

ENV_BACKUP=$(mktemp)
cp "$ENV_FILE" "$ENV_BACKUP"
TMP_ENV=$(mktemp)
awk -v k=LUCIDD_BOOTSTRAP_PEERS -v v="$BOOTSTRAP" '
    BEGIN { done = 0 }
    $0 ~ "^" k "=" { print k "=" v; done = 1; next }
    { print }
    END { if (!done) print k "=" v }
' "$ENV_FILE" >"$TMP_ENV"
ENV_CHANGED=1
cat "$TMP_ENV" >"$ENV_FILE"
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

mkdir -p "$DROP_IN_DIR"
DROP_IN_CHANGED=1
{
    echo '[Service]'
    echo 'ExecStart='
    printf 'ExecStart=%s%s\n' "$EXEC_LINE" "$BOOTSTRAP_FLAGS"
} >"$DROP_IN"

systemctl daemon-reload
if ! systemctl restart "$UNIT_NAME"; then
    die "LUCID did not restart. See 'systemctl status $UNIT_NAME'."
fi

# Wait for LUCID's control API (time limit 120 s).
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
# The hub has accepted this computer: nothing is undone from here on.
ENV_CHANGED=0
DROP_IN_CHANGED=0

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
