#!/bin/sh
# Download one model from the shipped list, check it, save it in LUCID's model
# folder, import it and offer it to the circle:
#
#   sudo /usr/local/towncompute/bin/towncompute-get-model [name]
#
# With no name it downloads the list's default model. A failed download leaves
# no half file behind.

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
tc_require_lock

name=${1:-$(tc_lock_default)}
[ -n "$name" ] || tc_die "The model list does not name a default model."

canonical=$(tc_lock_entry "$name" name)
if [ -z "$canonical" ]; then
    tc_die "No model named $name is in the list. Available: $(tc_lock_names)"
fi

url=$(tc_lock_entry "$canonical" url)
sha=$(tc_lock_entry "$canonical" sha256 | tr 'A-F' 'a-f')
size=$(tc_lock_entry "$canonical" size_bytes)
[ -n "$url" ] && [ -n "$sha" ] && [ -n "$size" ] ||
    tc_die "The list entry for $canonical is incomplete."
tc_url_ok "$url" || tc_die "The download address for $canonical is not https."

tc_download_model "$canonical" "$url" "$sha" "$size"

if ! tc_api_up; then
    tc_die "The model is saved, but LUCID is not running. Start TownCompute, then run towncompute-offer."
fi

escaped=$(printf '%s' "$canonical" | sed 's/\\/\\\\/g; s/"/\\"/g')
code=$(tc_post_root /api/pull "{\"name\":\"$escaped\",\"stream\":false}")
case "$code" in
2*) ;;
*) tc_die "The model file is saved, but the AI engine did not import it: $(tc_body_message)" ;;
esac
tc_msg "The AI engine imported $canonical."

offered=$(tc_offer_all)
if printf '%s
' "$offered" | grep -Fxq "$canonical"; then
    tc_msg "This computer now offers $canonical."
else
    tc_msg "The model is ready. This computer has not joined a hub yet, so it is not offered."
fi
