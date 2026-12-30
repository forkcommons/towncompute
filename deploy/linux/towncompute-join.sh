#!/bin/sh
# Join a hub with the one code from the hub's "Your computers" page:
#
#   sudo /opt/towncompute/bin/towncompute-join 'tcjoin1....'
#
# The code carries the hub's network address, its peer id, a single-use back
# token and an invitation. This script saves the address, restarts LUCID with
# it, enrolls in both directions (an older hub is asked to enroll back), then
# offers this computer's models.

set -eu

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

# Every value comes from an untrusted code and ends up in hub.env, in a service
# definition or in a request: each must have exactly the shape a hub gives it.
# The same rules as the service; deploy/tests/join-values.tsv lists cases.
matches() {
    case "$1" in *[[:cntrl:]]*) return 1 ;; esac
    printf '%s\n' "$1" | LC_ALL=C grep -Eq "^($2)$"
}
# Octets up to 255, ports 1 to 65535.
in_range() {
    printf '%s\n' "$1" | awk -F/ '
        $2 == "ip4" { split($3, o, "."); for (i = 1; i <= 4; i++) if (o[i] + 0 > 255) exit 1 }
        $4 == "tcp" && ($5 + 0 < 1 || $5 + 0 > 65535) { exit 1 }'
}
valid_multiaddr() {
    in_range "$1" && matches "$1" '/(ip4/[0-9]{1,3}(\.[0-9]{1,3}){3}|ip6/[0-9A-Fa-f:]+|dns[46]?/[A-Za-z0-9.-]+)/tcp/[0-9]{1,5}(/p2p/[1-9A-HJ-NP-Za-km-z]+)?'
}
refused() {
    die "That join code holds something TownCompute does not accept. Ask the hub for a new one."
}
matches "$INVITATION" 'lucid://join/[A-Za-z0-9_-]+' || refused
matches "$BACK_TOKEN" '[A-Za-z0-9_-]+' || refused
matches "$HUB_URL" 'https?://(\[[0-9A-Fa-f:]+\]|[A-Za-z0-9._-]+)(:[0-9]{1,5})?/*' || refused
url_port=$(printf '%s\n' "$HUB_URL" | sed 's|/*$||' | sed -n 's|.*:\([0-9][0-9]*\)$|\1|p')
[ -z "$url_port" ] || { [ "$url_port" -ge 1 ] && [ "$url_port" -le 65535 ]; } || refused

BOOTSTRAP=$(printf '%s' "$JSON" | sed -n 's/.*"bootstrap":\[\([^]]*\)\].*/\1/p' | sed 's/"//g; s/ //g')
[ -n "$BOOTSTRAP" ] || die "That join code has no hub address. Ask the hub for a new one."
# One `--bootstrap-peer` flag per address.
BOOTSTRAP_FLAGS=""
case "$BOOTSTRAP" in *[[:cntrl:]]*) refused ;; esac
set -f
OLD_IFS=$IFS
IFS=','
for address in $BOOTSTRAP; do
    IFS=$OLD_IFS
    [ -n "$address" ] || continue
    valid_multiaddr "$address" || refused
    BOOTSTRAP_FLAGS="$BOOTSTRAP_FLAGS --bootstrap-peer $address"
done
IFS=$OLD_IFS
set +f
[ -n "$BOOTSTRAP_FLAGS" ] || die "That join code has no hub address. Ask the hub for a new one."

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
# One join at a time: each one saves hub.env and puts it back when it fails.
# Under /run, which a restart empties. (A test names its own settings file.)
LOCK_DIR=/run/towncompute-join.lock
[ -z "${TOWNCOMPUTE_ENV_FILE:-}" ] || LOCK_DIR=$ENV_FILE.joining
if ! mkdir "$LOCK_DIR" 2>/dev/null; then
    other=$(cat "$LOCK_DIR/pid" 2>/dev/null || true)
    if [ -z "$other" ] || kill -0 "$other" 2>/dev/null; then
        die "another join is running on this computer. Wait for it to finish. (If none is, remove $LOCK_DIR.)"
    fi
    rm -rf "$LOCK_DIR"
    mkdir "$LOCK_DIR" || die "another join is running on this computer. Wait for it to finish. (If none is, remove $LOCK_DIR.)"
fi
echo "$$" >"$LOCK_DIR/pid"
trap 'rm -rf "$LOCK_DIR"' EXIT
ENV_BACKUP=$(mktemp)
cp "$ENV_FILE" "$ENV_BACKUP"
ENV_CHANGED=0
TMP_ENV=$(mktemp)
NEW_VALUE="$BOOTSTRAP" awk -v k=LUCIDD_BOOTSTRAP_PEERS '
    BEGIN { done = 0; v = ENVIRON["NEW_VALUE"] }
    $0 ~ "^" k "=" { print k "=" v; done = 1; next }
    { print }
    END { if (!done) print k "=" v }
' "$ENV_FILE" >"$TMP_ENV"
cat "$TMP_ENV" >"$ENV_FILE"
ENV_CHANGED=1
rm -f "$TMP_ENV"

# Save the hub's web address too, for the helper's update agent. It is always
# https (the agent accepts the hub's certificate for its version call only).
SAVED_HUB_URL=$(printf '%s' "$HUB_URL" | sed 's|^http://|https://|; s|/*$||')
if [ -n "$SAVED_HUB_URL" ]; then
    TMP_ENV=$(mktemp)
    NEW_VALUE="$SAVED_HUB_URL" awk -v k=TOWNCOMPUTE_HUB_URL '
        BEGIN { done = 0; v = ENVIRON["NEW_VALUE"] }
        $0 ~ "^" k "=" { print k "=" v; done = 1; next }
        { print }
        END { if (!done) print k "=" v }
    ' "$ENV_FILE" >"$TMP_ENV"
    cat "$TMP_ENV" >"$ENV_FILE"
    rm -f "$TMP_ENV"
fi

# Keep the old drop-in (if any) so a failed restart puts LUCID back as it was.
OLD_DROP_IN=$(mktemp)
DROP_IN_EXISTED=0
if [ -f "$DROP_IN" ]; then
    cp "$DROP_IN" "$OLD_DROP_IN"
    DROP_IN_EXISTED=1
fi
DROP_IN_CHANGED=0
restore_on_failure() {
    status=$?
    if [ "$status" -ne 0 ]; then
        if [ "$ENV_CHANGED" = 1 ]; then cp "$ENV_BACKUP" "$ENV_FILE"; fi
        if [ "$DROP_IN_CHANGED" = 1 ]; then
            if [ "$DROP_IN_EXISTED" = 1 ]; then cp "$OLD_DROP_IN" "$DROP_IN"; else rm -f "$DROP_IN"; fi
            systemctl daemon-reload || true
            # LUCID runs with the address of a hub that it did not join.
            systemctl restart "$UNIT_NAME" || true
        fi
    fi
    rm -rf "$OLD_DROP_IN" "$ENV_BACKUP" "${BODY_FILE:-}" "$LOCK_DIR"
    exit "$status"
}
trap restore_on_failure EXIT

mkdir -p "$DROP_IN_DIR"
{
    echo '[Service]'
    echo 'ExecStart='
    printf 'ExecStart=%s%s\n' "$EXEC_LINE" "$BOOTSTRAP_FLAGS"
} >"$DROP_IN"
DROP_IN_CHANGED=1

systemctl daemon-reload
if ! systemctl restart "$UNIT_NAME"; then
    if [ "$DROP_IN_EXISTED" = 1 ]; then
        cp "$OLD_DROP_IN" "$DROP_IN"
    else
        rm -f "$DROP_IN"
    fi
    systemctl daemon-reload || true
    systemctl start "$UNIT_NAME" || true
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
# The hub offers trust in both directions, and this accepts it: the hub may use
# this computer's models. A hub before 0.2.0 offers one direction only.
ENROLL="{\"invitation\":\"$ESCAPED_INVITATION\",\"accept_mutual\":true}"
BOTH_WAYS=0
if [ "$(lucid_post /invite/inspect "{\"invitation\":\"$ESCAPED_INVITATION\"}" || true)" = 200 ] &&
    grep -Eq '"mutual"[[:space:]]*:[[:space:]]*true' "$BODY_FILE"; then
    BOTH_WAYS=1
fi
HTTP=$(lucid_post /enroll "$ENROLL" || true)
[ -n "$HTTP" ] || HTTP=000
case "$HTTP" in
000) die "LUCID is not answering on this computer." ;;
2*) ;;
*)
    # LUCID names its reason "error".
    REASON=$(sed -n 's/.*"error"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY_FILE" | head -n 1)
    die "${REASON:-LUCID did not accept this code. Ask the hub for a new one.}"
    ;;
esac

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
# The enrollment's own state: the status also says "connected" as soon as any
# computer is connected, also one that has not approved this join.
while [ $i -lt 60 ]; do
    STATE=$(enrollment_state)
    case "$STATE" in
    connected | authorized | enrolled)
        joined=1
        break
        ;;
    failed) break ;;
    pending) was_pending=1 ;;
    idle)
        if [ "$was_pending" = 1 ] && [ "$resent" = 0 ]; then
            lucid_post /enroll "$ENROLL" >/dev/null || true
            resent=1
        fi
        ;;
    esac
    i=$((i + 1))
    sleep 2
done
[ "$joined" = 1 ] || die "the hub did not accept this computer. Ask the hub for a new code."

# --- An older hub: make our invitation and let the hub enroll back ----------
# LUCID makes one only once it has loaded a model, which takes a while after a
# restart.
HELPER_INVITATION=""
i=0
while [ "$BOTH_WAYS" = 0 ] && [ -z "$HELPER_INVITATION" ] && [ $i -lt "${TOWNCOMPUTE_INVITE_TRIES:-30}" ]; do
    [ $i -eq 0 ] || sleep 2
    i=$((i + 1))
    HTTP=$(lucid_post /invitations '{}' || true)
    if [ "$HTTP" = 201 ] || [ "$HTTP" = 200 ]; then
        HELPER_INVITATION=$(sed -n 's/.*"invitation"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$BODY_FILE" | head -n 1)
    fi
done
if [ "$BOTH_WAYS" = 0 ] && [ -z "$HELPER_INVITATION" ]; then
    echo "Joined, but the hub cannot use this computer's models yet. Update the hub, or get a model on this computer. Then make a new code on the hub and join again." >&2
fi
if [ "$BOTH_WAYS" = 1 ] || [ -n "$HELPER_INVITATION" ]; then
    # After a join in both directions this only closes the code at the hub.
    BACK_BODY="{\"back_token\":\"$BACK_TOKEN\",\"joined\":true}"
    if [ "$BOTH_WAYS" = 0 ]; then
        ESCAPED_HELPER=$(printf '%s' "$HELPER_INVITATION" | sed 's/\\/\\\\/g; s/"/\\"/g')
        BACK_BODY="{\"back_token\":\"$BACK_TOKEN\",\"invitation\":\"$ESCAPED_HELPER\"}"
    fi
    # The hub's certificate is usually its own, so the join code says which one
    # it is. A code without that has the certificate checked by the system.
    TRUST=""
    HUB_PIN=$(json_field hub_pin)
    case "${HUB_PIN#sha256//}" in
    "$HUB_PIN" | *[!A-Za-z0-9+/=]*) ;;
    *) TRUST="-k --pinnedpubkey $HUB_PIN" ;;
    esac
    BACK_EXIT=0
    # shellcheck disable=SC2086 # two or three words; the pin has no spaces
    BACK_HTTP=$(curl -s $TRUST -o "$BODY_FILE" -w '%{http_code}' --max-time 60 \
        -H 'content-type: application/json' \
        --data-binary "$BACK_BODY" \
        "${HUB_URL%/}/helper/enroll-back" 2>/dev/null) || BACK_EXIT=$?
    case "$BOTH_WAYS:$BACK_EXIT:$BACK_HTTP" in
    *:*:2*) ;;
    # 90: the hub shows another certificate than the code names.
    *:90:*) echo "Joined, but the hub's certificate is not the one in this join code, so nothing was sent to it. Make a new code on the hub and join again." >&2 ;;
    1:*) echo "Joined. The hub could not be told to close this code, so it stays valid until it ends by itself. Do not share it." >&2 ;;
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
