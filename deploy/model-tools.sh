# shellcheck shell=sh
# Shared helpers for towncompute-models, towncompute-get-model and
# towncompute-offer. Not run directly: each command sets the paths for its
# system (TC_ENV_FILE, TC_BIN_DIR, TC_DEFAULT_MODEL_DIR, TC_MODEL_OWNER,
# TC_SHA256) and sources this file.

tc_msg() {
    printf '%s\n' "$*"
}

tc_die() {
    printf '%s\n' "$*" >&2
    exit 1
}

tc_read_env() {
    sed -n "s/^$1=//p" "$TC_ENV_FILE" 2>/dev/null | head -n 1 | sed 's/^"//; s/"$//'
}

# Load the settings every command needs. The model list is the packaged
# models.lock; TOWNCOMPUTE_MODELS_LOCK points the commands at another file
# (used by the package tests).
tc_init() {
    [ -f "$TC_ENV_FILE" ] || tc_die "TownCompute is not configured on this computer."
    command -v curl >/dev/null 2>&1 || tc_die "curl is not installed."

    TC_MODE=$(tc_read_env TOWNCOMPUTE_MODE)
    [ -n "$TC_MODE" ] || TC_MODE=hub
    TC_PORT=$(tc_read_env LUCIDD_PORT)
    [ -n "$TC_PORT" ] || TC_PORT=11435
    TC_TOKEN_FILE=$(tc_read_env TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE)
    [ -n "$TC_TOKEN_FILE" ] || TC_TOKEN_FILE=$TC_DEFAULT_TOKEN_FILE
    TC_MODEL_DIR=$(tc_read_env TOWNCOMPUTE_MODEL_DIR)
    [ -n "$TC_MODEL_DIR" ] || TC_MODEL_DIR=$TC_DEFAULT_MODEL_DIR
    TC_LOCK=${TOWNCOMPUTE_MODELS_LOCK:-$TC_BIN_DIR/models.lock}
    TC_BODY_FILE=$(mktemp)
    TC_PART=''
    TC_CURL_ERR=''
    trap 'rm -f "$TC_BODY_FILE" ${TC_PART:+"$TC_PART"} ${TC_CURL_ERR:+"$TC_CURL_ERR"}' EXIT INT TERM
}

tc_sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

tc_token() {
    cat "$TC_TOKEN_FILE" 2>/dev/null | tr -d '\r\n' || true
}

tc_api_up() {
    [ -f "$TC_TOKEN_FILE" ] || return 1
    curl -s --max-time 3 -H "Authorization: Bearer $(tc_token)" \
        "http://127.0.0.1:$TC_PORT/api/lucid/status" >/dev/null 2>&1
}

tc_get() {
    curl -s --max-time 15 -H "Authorization: Bearer $(tc_token)" \
        "http://127.0.0.1:$TC_PORT/api/lucid$1" 2>/dev/null || true
}

# POST a control-API path; prints the HTTP status and leaves the body in
# $TC_BODY_FILE.
tc_post() {
    curl -s -o "$TC_BODY_FILE" -w '%{http_code}' --max-time 120 \
        -H "Authorization: Bearer $(tc_token)" \
        -H 'content-type: application/json' \
        --data-binary "$2" \
        "http://127.0.0.1:$TC_PORT/api/lucid$1" 2>/dev/null || true
}

# POST LUCID's Ollama-compatible root API (the local model import).
tc_post_root() {
    curl -s -o "$TC_BODY_FILE" -w '%{http_code}' --max-time 600 \
        -H "Authorization: Bearer $(tc_token)" \
        -H 'content-type: application/json' \
        --data-binary "$2" \
        "http://127.0.0.1:$TC_PORT$1" 2>/dev/null || true
}

# A plain message from a JSON error body.
tc_body_message() {
    message=$(sed -n 's/.*"message"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$TC_BODY_FILE" 2>/dev/null | head -n 1)
    [ -n "$message" ] || message=$(sed -n 's/.*"error"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$TC_BODY_FILE" 2>/dev/null | head -n 1)
    [ -n "$message" ] || message='the AI engine did not accept it'
    printf '%s\n' "$message"
}

# --- Enrollment -------------------------------------------------------------
tc_enrollment_state() {
    status=$(tc_get /status)
    printf '%s' "$status" \
        | sed -n 's/.*"enrollment":{\([^}]*\)}.*/\1/p' \
        | sed -n 's/.*"state":"\([^"]*\)".*/\1/p'
}

tc_is_joined() {
    case "$(tc_enrollment_state)" in
    connected | authorized | enrolled) return 0 ;;
    *) return 1 ;;
    esac
}

# --- The shipped model list -------------------------------------------------
tc_require_lock() {
    [ -f "$TC_LOCK" ] || tc_die "The model list (models.lock) is missing. Reinstall TownCompute."
}

# One value from the [[models]] entry whose name matches $1. `:latest` is
# ignored so `name` and `name:latest` find the same entry.
tc_lock_entry() {
    awk -v want="$1" -v key="$2" '
        function norm(s) { sub(/:latest$/, "", s); return s }
        BEGIN { matched = 0 }
        {
            line = $0
            sub(/#.*/, "", line)
            gsub(/^[ \t]+|[ \t]+$/, "", line)
            if (line == "") next
            i = index(line, "=")
            if (i == 0) next
            k = substr(line, 1, i - 1)
            v = substr(line, i + 1)
            gsub(/^[ \t]+|[ \t]+$/, "", k)
            gsub(/^[ \t]+|[ \t]+$/, "", v)
            gsub(/^"|"$/, "", v)
            if (k == "name" && norm(v) == norm(want)) matched = 1
            if (matched && k == key) { print v; exit }
        }' "$TC_LOCK"
}

tc_lock_default() {
    sed -n 's/^[[:space:]]*default[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$TC_LOCK" | head -n 1
}

tc_lock_names() {
    sed -n 's/^[[:space:]]*name[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$TC_LOCK" | tr '\n' ' '
}

tc_safe_name() {
    printf '%s' "$1" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9._:-]{0,119}$' || return 1
    printf '%s\n' "$1" | tr ':' '-'
}

# --- LUCID model state ------------------------------------------------------
# Models LUCID has available locally. Kept for callers that list state; this is
# NOT a safe "what to offer" list (see tc_offerable_models_from).
tc_local_models() {
    tc_get /models | tr '}' '\n' | grep '"available_locally":true' | while read -r row; do
        name=$(printf '%s' "$row" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] || name=$(printf '%s' "$row" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] && printf '%s\n' "$name"
    done
}

# Models this computer can really offer, from a /models JSON body on stdin.
# Offer only a model whose files are on this computer (on_device true, source
# not network) and that fits it (fits_local). When the circle pools memory
# (pool.cluster_enabled true), a model that fits the pool (fits_pool) counts.
# A local model that does not fit gets one "Not offered:" line on stderr, so a
# caller that reads the names from stdout still gets a clean list. Names in the
# optional first argument are not reported again (the caller already said so).
tc_offerable_models_from() {
    reported=${1:-}
    json=$(cat)
    cluster=false
    case "$json" in
    *'"cluster_enabled":true'* | *'"cluster_enabled": true'*) cluster=true ;;
    esac
    printf '%s' "$json" | tr '}' '\n' | while read -r row; do
        case "$row" in
        *'"on_device":true'* | *'"on_device": true'*) ;;
        *) continue ;;
        esac
        case "$row" in
        *'"source":"network"'* | *'"source": "network"'*) continue ;;
        esac
        name=$(printf '%s' "$row" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] || name=$(printf '%s' "$row" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] || continue
        fits=false
        case "$row" in
        *'"fits_local":true'* | *'"fits_local": true'*) fits=true ;;
        esac
        if [ "$fits" != true ] && [ "$cluster" = true ]; then
            case "$row" in
            *'"fits_pool":true'* | *'"fits_pool": true'*) fits=true ;;
            esac
        fi
        if [ "$fits" = true ]; then
            printf '%s\n' "$name"
        else
            if [ -z "$reported" ] || ! printf '%s\n' "$reported" | grep -Fxq "$name"; then
                printf 'Not offered: %s is larger than this computer can run.\n' "$name" >&2
            fi
        fi
    done
}

tc_offerable_models() {
    tc_get /models | tc_offerable_models_from
}

# Models whose files are on this computer. `on_device` is the honest signal;
# `available_locally` is also true for a network model that another computer
# can serve, which used to make an empty computer look full.
tc_on_device_models() {
    tc_get /models | tc_on_device_models_from
}

tc_on_device_models_from() {
    tr '}' '\n' | grep -E '"on_device":[[:space:]]*true' | while read -r row; do
        case "$row" in
        *'"source":"network"'*) continue ;;
        esac
        name=$(printf '%s' "$row" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] || name=$(printf '%s' "$row" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] && printf '%s\n' "$name"
    done
}

# Models another computer offers to this one (files are not here).
tc_network_models() {
    tc_get /models | tc_network_models_from
}

tc_network_models_from() {
    tr '}' '\n' | grep '"source":"network"' | grep '"can_request":true' | while read -r row; do
        name=$(printf '%s' "$row" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] || name=$(printf '%s' "$row" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p' | head -n 1)
        [ -n "$name" ] && printf '%s\n' "$name"
    done
}

# Models LUCID says this computer offers (GET /api/lucid/status).
tc_providing_models() {
    tc_get /status \
        | sed -n 's/.*"providing_models":\[\([^]]*\)\].*/\1/p' \
        | tr ',' '\n' | tr -d '"' | sed 's/^ *//; s/ *$//' | grep -v '^$' || true
}

tc_is_providing() {
    tc_providing_models | grep -Fxq "$1"
}

tc_offer_one() {
    escaped=$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')
    code=$(tc_post /provide "{\"model_name\":\"$escaped\",\"enable\":true,\"confirm_permission\":true}")
    case "$code" in
    2*) return 0 ;;
    *) return 1 ;;
    esac
}

# Offer every model this computer can really run and print the names that were
# accepted.
tc_offer_all() {
    names=$(tc_offerable_models)
    [ -n "$names" ] || return 0
    while read -r name; do
        [ -n "$name" ] || continue
        tc_offer_one "$name" >/dev/null 2>&1 && printf '%s\n' "$name"
    done <<EOF
$names
EOF
}

# How many models LUCID imports from this computer's model folder: the *.gguf
# files directly in it, not vision projectors, and a split model
# ("name-00001-of-00004.gguf") counts once. Mirrors import_local_models.
tc_model_file_count() {
    count=0
    split_seen='
'
    for file in "$TC_MODEL_DIR"/*.gguf; do
        [ -f "$file" ] || continue
        base=${file##*/}
        stem=${base%.gguf}
        lower=$(printf '%s' "$stem" | tr '[:upper:]' '[:lower:]')
        case "$lower" in
        mmproj | mmproj-* | mmproj_* | mmproj.* | *-mmproj* | *_mmproj*) continue ;;
        esac
        split=$(printf '%s\n' "$stem" |
            sed -n 's/^\(.*\)-[0-9][0-9][0-9][0-9][0-9]-of-[0-9][0-9][0-9][0-9][0-9]$/\1/p')
        if [ -n "$split" ]; then
            case "$split_seen" in
            *"
$split
"*) continue ;;
            esac
            split_seen="$split_seen$split
"
        fi
        count=$((count + 1))
    done
    printf '%s\n' "$count"
}

# The engine opens its API first and imports its model files in the background,
# so one /models read right after a start often shows nothing. Poll until every
# model file has been imported or the time limit passes, offering each model as
# soon as it appears. TOWNCOMPUTE_OFFER_POLL_SECONDS and
# TOWNCOMPUTE_OFFER_WAIT_SECONDS let tests shorten the wait.
tc_wait_offer() {
    poll=${TOWNCOMPUTE_OFFER_POLL_SECONDS:-5}
    limit=${TOWNCOMPUTE_OFFER_WAIT_SECONDS:-600}
    target=$(tc_model_file_count)
    offered=''
    reported=''
    elapsed=0
    while :; do
        json=$(tc_get /models)
        err=$(mktemp)
        names=$(printf '%s' "$json" | tc_offerable_models_from "$reported" 2>"$err")
        if [ -s "$err" ]; then
            while IFS= read -r line; do
                [ -n "$line" ] || continue
                tc_msg "$line" >&2
                not_fit=${line#Not offered: }
                not_fit=${not_fit%% is larger than this computer can run.*}
                reported="$reported$not_fit
"
            done <"$err"
        fi
        rm -f "$err"
        if [ -n "$names" ]; then
            while read -r name; do
                [ -n "$name" ] || continue
                case "
$offered
" in
                *"
$name
"*) continue ;;
                esac
                if tc_offer_one "$name"; then
                    offered="$offered$name
"
                else
                    tc_msg "Could not offer $name: $(tc_body_message)"
                fi
            done <<EOF
$names
EOF
        fi
        on_device=$(printf '%s' "$json" | tc_on_device_models_from | sed '/^$/d' | wc -l | tr -d ' ')
        if [ "$on_device" -ge "$target" ]; then
            list=$(printf '%s\n' "$offered" | sed '/^$/d' |
                awk 'NR == 1 { out = $0; next } { out = out ", " $0 } END { print out }')
            if [ -n "$list" ]; then
                tc_msg "This computer offers: $list"
            else
                tc_msg "This computer has no models to offer yet."
            fi
            return 0
        fi
        if [ "$elapsed" -ge "$limit" ]; then
            list=$(printf '%s\n' "$offered" | sed '/^$/d' |
                awk 'NR == 1 { out = $0; next } { out = out ", " $0 } END { print out }')
            [ -n "$list" ] || list=none
            tc_msg "Offer check stopped after 10 minutes; offered: $list"
            return 0
        fi
        if [ "$poll" -gt 0 ]; then
            sleep "$poll"
            elapsed=$((elapsed + poll))
        else
            elapsed=$((elapsed + 1))
        fi
    done
}

# --- Download ---------------------------------------------------------------
# A model URL may be https anywhere, or http only for this computer (the
# package tests serve a small file from 127.0.0.1).
tc_url_ok() {
    case "$1" in
    https://?*) return 0 ;;
    http://127.0.0.1 | http://127.0.0.1/* | http://127.0.0.1:*) return 0 ;;
    http://localhost | http://localhost/* | http://localhost:*) return 0 ;;
    *) return 1 ;;
    esac
}

tc_human_size() {
    awk -v bytes="$1" 'BEGIN {
        if (bytes >= 1073741824) printf "%.1f GB", bytes / 1073741824;
        else printf "%d MB", (bytes + 524288) / 1048576;
    }'
}

# Download, verify and save one locked model as <name>.gguf. A failed download
# leaves no half file.
tc_download_model() {
    name=$1
    url=$2
    sha=$3
    size=$4
    filename=$(tc_safe_name "$name") || tc_die "That model name cannot be used as a file name."
    target=$TC_MODEL_DIR/$filename.gguf
    part=$target.part

    mkdir -p "$TC_MODEL_DIR" || tc_die "Could not create the model folder $TC_MODEL_DIR."

    if [ -f "$target" ]; then
        have_size=$(wc -c <"$target" | tr -d ' ')
        if [ "$have_size" = "$size" ] && [ "$(tc_sha256_file "$target")" = "$sha" ]; then
            return 0
        fi
    fi

    TC_PART=$part
    tc_msg "Downloading $name ($(tc_human_size "$size"))..."
    curl_err=$part.curl-error
    TC_CURL_ERR=$curl_err
    # --retry-max-time stays under the 2-minute stall window so a stalled
    # transfer is reported after that window instead of being retried into
    # more minutes of waiting.
    curl -fsSL --retry 3 --retry-delay 2 --retry-max-time 119 --connect-timeout 30 \
        --speed-limit 102400 --speed-time 120 -o "$part" "$url" 2>"$curl_err"
    curl_rc=$?
    TC_CURL_ERR=''
    if [ "$curl_rc" -ne 0 ]; then
        rm -f "$part"
        if grep -qi 'too slow' "$curl_err" 2>/dev/null; then
            rm -f "$curl_err"
            tc_die "The download stopped moving for 2 minutes. Check this computer's internet connection and run the command again."
        fi
        rm -f "$curl_err"
        tc_die "The model could not be downloaded. Check this computer's internet connection and try again."
    fi
    rm -f "$curl_err"
    got=$(wc -c <"$part" | tr -d ' ')
    if [ "$got" != "$size" ]; then
        rm -f "$part"
        tc_die "The downloaded model is $got bytes, but the list says $size bytes. It was discarded; try the download again."
    fi
    tc_msg "Checking the download..."
    if [ "$(tc_sha256_file "$part")" != "$sha" ]; then
        rm -f "$part"
        tc_die "The downloaded model did not match its checksum (sha256), so it was discarded. Try the download again."
    fi
    # Windows-style rename-over does not apply here; mv replaces the target.
    mv -f "$part" "$target" || tc_die "Could not save the model in $TC_MODEL_DIR."
    TC_PART=''
    if [ -n "${TC_MODEL_OWNER:-}" ]; then
        chown "$TC_MODEL_OWNER" "$target" 2>/dev/null || true
    fi
    tc_msg "Saved $filename.gguf."
}
