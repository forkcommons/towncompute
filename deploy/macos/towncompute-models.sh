#!/bin/sh
# List the AI models on this computer and whether each is offered to the circle:
#
#   sudo /usr/local/towncompute/bin/towncompute-models

set -eu

export TC_ENV_FILE=/usr/local/etc/towncompute/hub.env
export TC_BIN_DIR=/usr/local/towncompute/bin
export TC_DEFAULT_MODEL_DIR="/Library/Application Support/TownCompute/models"
export TC_DEFAULT_TOKEN_FILE="/Library/Application Support/TownCompute/lucid/identity.key.control-token"
export TC_MODEL_OWNER=_towncompute:_towncompute

[ "$(id -u)" = 0 ] || {
    echo "Run this with sudo." >&2
    exit 1
}

# shellcheck source=/dev/null
. "$TC_BIN_DIR/towncompute-model-lib"

tc_init

if ! tc_api_up; then
    tc_die "LUCID is not running on this computer. Start TownCompute first."
fi

names=$(tc_on_device_models)
if [ -z "$names" ]; then
    tc_msg "This computer has no models yet."
    tc_msg "Download one with: towncompute-get-model"
else
    tc_msg "Models on this computer:"
    printf '%s\n' "$names" | while read -r name; do
        if tc_is_providing "$name"; then
            state="offered to the circle"
        else
            state="not offered"
        fi
        printf '  %-32s %s\n' "$name" "$state"
    done
fi

network=$(tc_network_models)
if [ -n "$network" ]; then
    tc_msg ""
    tc_msg "Offered by other computers:"
    printf '%s\n' "$network" | while read -r name; do
        printf '  %s\n' "$name"
    done
fi
