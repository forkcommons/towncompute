#!/bin/sh
# Offer every model on this helper to the circle:
#
#   sudo /usr/local/towncompute/bin/towncompute-offer
#
# --auto is used when LUCID starts: it does nothing unless this is a helper,
# offering is not turned off in hub.env, and the computer has joined a hub.

set -eu

export TC_ENV_FILE=/usr/local/etc/towncompute/hub.env
export TC_BIN_DIR=/usr/local/towncompute/bin
export TC_DEFAULT_MODEL_DIR="/Library/Application Support/TownCompute/models"
export TC_DEFAULT_TOKEN_FILE="/Library/Application Support/TownCompute/lucid/identity.key.control-token"
export TC_MODEL_OWNER=_towncompute:_towncompute

AUTO=0
case "${1:-}" in
--auto) AUTO=1 ;;
'') ;;
*)
    echo "usage: towncompute-offer [--auto]" >&2
    exit 2
    ;;
esac

# --auto runs as the service user when LUCID starts (that user can read the
# settings and the control token); the manual command needs root.
if [ "$AUTO" = 0 ] && [ "$(id -u)" != 0 ]; then
    echo "Run this with sudo." >&2
    exit 1
fi

# shellcheck source=/dev/null
. "$TC_BIN_DIR/towncompute-model-lib"

tc_init

if [ "$TC_MODE" != helper ]; then
    if [ "$AUTO" = 1 ]; then
        exit 0
    fi
    tc_die "This computer is a main hub. Its models are offered from the dashboard."
fi

if [ "$AUTO" = 1 ]; then
    # TOWNCOMPUTE_OFFER_MODELS=0 turns automatic offering off.
    case "$(tc_read_env TOWNCOMPUTE_OFFER_MODELS)" in
    0 | false | no | off | FALSE | False | NO | No | OFF | Off) exit 0 ;;
    esac
    # LUCID restores its enrollment a few seconds after a start.
    i=0
    while [ $i -lt 45 ]; do
        if tc_api_up && tc_is_joined; then
            break
        fi
        i=$((i + 1))
        sleep 2
    done
    if [ $i -ge 45 ]; then
        exit 0
    fi
    # LUCID imports its model files after the API is up; wait for that import.
    tc_wait_offer
    exit 0
fi

tc_api_up || tc_die "LUCID is not running on this computer. Start TownCompute first."

names=$(tc_offerable_models)
if [ -z "$names" ]; then
    tc_msg "This computer has no models to offer yet."
    exit 0
fi

offered=""
while read -r name; do
    [ -n "$name" ] || continue
    if tc_offer_one "$name"; then
        if [ -n "$offered" ]; then offered="$offered, $name"; else offered=$name; fi
    else
        tc_msg "Could not offer $name: $(tc_body_message)"
    fi
done <<EOF
$names
EOF

if [ -n "$offered" ]; then
    tc_msg "This computer offers: $offered"
else
    tc_msg "No models could be offered."
fi
