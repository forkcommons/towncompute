#!/bin/sh
# TownCompute role trigger for Linux and macOS. Runs as root, started by
# towncompute-role.path (Linux) or the org.towncompute.role LaunchDaemon
# (macOS, WatchPaths) when the hub service writes
# <data>/setup/role-request.json from the first-run setup page.
#
# The hub service is an unprivileged account and is never given root. It only
# asks. Nothing in the request is trusted: this script
#   1. removes the request first (so a bad request cannot fire again), and only
#      reads a plain file of a small size, never a link;
#   2. checks the join code itself: "tcjoin1." then base64url characters only,
#      at most 4096 characters;
#   3. refuses if this computer is already a helper;
#   4. runs `towncompute-configure --mode helper`, then `towncompute-join CODE`.
# It writes a small result file in a root-owned folder, so the dashboard can say
# what happened for as long as the hub service is still running. (Becoming a
# helper stops the hub service, so the page may lose contact first.)
# The test deploy/tests/apply-role.test.sh sources this file with
# TOWNCOMPUTE_APPLY_ROLE_NO_MAIN=1 and runs the pieces.

set -u

case "$(uname -s 2>/dev/null)" in
Darwin)
    DEFAULT_ROLE_DIR="/Library/Application Support/TownCompute/data/setup"
    DEFAULT_STATUS_DIR=/var/run/towncompute-role
    DEFAULT_BIN=/usr/local/towncompute/bin
    DEFAULT_ENV=/usr/local/etc/towncompute/hub.env
    DEFAULT_LOG=/Library/Logs/TownCompute/role.log
    ;;
*)
    DEFAULT_ROLE_DIR=/var/lib/towncompute/data/setup
    DEFAULT_STATUS_DIR=/run/towncompute-role
    DEFAULT_BIN=/opt/towncompute/bin
    DEFAULT_ENV=/etc/towncompute/hub.env
    DEFAULT_LOG=/var/log/towncompute-role.log
    ;;
esac
ROLE_DIR=${TOWNCOMPUTE_ROLE_DIR:-$DEFAULT_ROLE_DIR}
STATUS_DIR=${TOWNCOMPUTE_ROLE_STATUS_DIR:-$DEFAULT_STATUS_DIR}
BIN_DIR=${TOWNCOMPUTE_ROLE_BIN_DIR:-$DEFAULT_BIN}
ENV_FILE=${TOWNCOMPUTE_ROLE_ENV_FILE:-$DEFAULT_ENV}
LOG_FILE=${TOWNCOMPUTE_ROLE_LOG:-$DEFAULT_LOG}
REQUEST_NAME=role-request.json
MAX_CODE_LEN=4096
MAX_REQUEST_BYTES=16384

LAST_STATE=

log() { printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >>"$LOG_FILE" 2>/dev/null || true; }

write_status() {
    LAST_STATE=$1
    message=$(printf '%s' "$2" | tr -d '"\\' | tr '\n\r' '  ' | cut -c1-300)
    mkdir -p "$STATUS_DIR" || return 0
    chmod 0755 "$STATUS_DIR" 2>/dev/null || true
    tmp=$(mktemp "$STATUS_DIR/.result.XXXXXX") || return 0
    printf '{"state":"%s","message":"%s"}\n' "$1" "$message" >"$tmp"
    chmod 0644 "$tmp"
    mv -f "$tmp" "$STATUS_DIR/role-result.json"
}

on_exit() {
    if [ "$LAST_STATE" = running ]; then
        write_status failed "The change stopped before it finished. Check the log on this computer."
    fi
}

refuse() {
    log "refused: $1"
    write_status failed "$1"
    exit "${REFUSE_RC:-0}"
}

# Succeeds for a join code: tcjoin1. then base64url characters, within the
# length limit. (The hub service has already decoded it; this is the second,
# independent check by the root script.)
plain_join_code() {
    code=$1
    [ -n "$code" ] || return 1
    [ "${#code}" -le "$MAX_CODE_LEN" ] || return 1
    case "$code" in
    tcjoin1.*) ;;
    *) return 1 ;;
    esac
    body=${code#tcjoin1.}
    [ -n "$body" ] || return 1
    case "$body" in
    *[!A-Za-z0-9_-]*) return 1 ;;
    esac
    return 0
}

# The join_code field from the request text. Only a hint; checked again.
request_code() {
    printf '%s' "$1" \
        | sed -n 's/.*"join_code"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1
}

current_mode() {
    sed -n 's/^TOWNCOMPUTE_MODE=//p' "$ENV_FILE" 2>/dev/null | head -n 1 | tr -d '[:space:]'
}

# Remove the request, whatever it holds. Returns its text on stdout only when it
# is a plain, small file.
take_request() {
    request=$ROLE_DIR/$REQUEST_NAME
    if [ -L "$request" ] || [ ! -f "$request" ]; then
        rm -f "$request" 2>/dev/null || true
        return 1
    fi
    size=$(wc -c <"$request" 2>/dev/null | tr -d ' ')
    text=
    if [ -n "$size" ] && [ "$size" -le "$MAX_REQUEST_BYTES" ]; then
        text=$(head -c "$MAX_REQUEST_BYTES" "$request" 2>/dev/null)
    fi
    rm -f "$request" 2>/dev/null || true
    [ -n "$text" ] || return 2
    printf '%s' "$text"
}

main() {
    trap on_exit EXIT
    request=$ROLE_DIR/$REQUEST_NAME
    # The path unit and WatchPaths also fire when the file goes away: nothing
    # to do then.
    if [ ! -e "$request" ] && [ ! -L "$request" ]; then
        exit 0
    fi
    text=$(take_request)
    rc=$?
    [ "$rc" -eq 0 ] || refuse "The request was not a plain file, so it was ignored."
    code=$(request_code "$text")
    plain_join_code "$code" || refuse "That is not a TownCompute join code. It should start with tcjoin1."
    if [ "$(current_mode)" = helper ]; then
        refuse "This computer is already a helper."
    fi
    configure=$BIN_DIR/towncompute-configure
    join=$BIN_DIR/towncompute-join
    [ -x "$configure" ] && [ -x "$join" ] || refuse "TownCompute's helper tools are missing from this computer."

    write_status running "Making this computer a helper."
    log "starting helper conversion"
    if ! "$configure" --mode helper >>"$LOG_FILE" 2>&1; then
        write_status failed "TownCompute could not make this computer a helper. Check the log on this computer."
        exit 0
    fi
    if ! "$join" "$code" >>"$LOG_FILE" 2>&1; then
        # Put the hub back, so the setup page opens again and the person can
        # try another code. Nothing is left for anyone to fix by hand.
        log "join failed; restoring hub mode"
        if "$configure" --mode hub >>"$LOG_FILE" 2>&1; then
            write_status failed "TownCompute could not join the hub with that code. This computer is a new hub again. Get a new join code from the main hub and try again."
        else
            write_status failed "TownCompute could not join the hub, and could not switch this computer back. Restart the computer, then open the setup page again."
        fi
        exit 0
    fi
    write_status done "This computer is now a helper."
    log "helper conversion finished"
    exit 0
}

if [ -z "${TOWNCOMPUTE_APPLY_ROLE_NO_MAIN:-}" ]; then
    main
fi
