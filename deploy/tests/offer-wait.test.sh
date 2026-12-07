#!/bin/sh
# The automatic offer must wait for LUCID's background model import: poll
# /models, offer a model as soon as it appears, report a too-big model once,
# and stop when every model file has been imported (or at the time limit).
# curl is stubbed; nothing talks to a real engine.
#
#   sh deploy/tests/offer-wait.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

failures=0
check() {
    label=$1
    expected=$2
    actual=$3
    if [ "$actual" = "$expected" ]; then
        echo "ok - $label"
    else
        echo "not ok - $label"
        echo "  expected: $expected"
        echo "  actual:   $actual"
        failures=$((failures + 1))
    fi
}

mkdir -p "$tmp/bin" "$tmp/models"
cat >"$tmp/bin/curl" <<'STUB'
#!/bin/sh
# Minimal curl stand-in: /models returns the next queued body (reusing the last
# one), /provide records the body and answers 200.
out=''; url=''; data=''
while [ $# -gt 0 ]; do
    case "$1" in
    -o) out=$2; shift 2 ;;
    -w) shift 2 ;;
    --data-binary) data=$2; shift 2 ;;
    -H | --max-time) shift 2 ;;
    -s) shift ;;
    *) url=$1; shift ;;
    esac
done
case "$url" in
*/models)
    n=$(cat "$STUB_DIR/counter" 2>/dev/null || echo 0)
    n=$((n + 1))
    printf '%s' "$n" >"$STUB_DIR/counter"
    [ "$n" -gt "$STUB_COUNT" ] && n=$STUB_COUNT
    cat "$STUB_DIR/models$n.json"
    ;;
*/provide)
    printf '%s\n' "$data" >>"$STUB_DIR/provided.log"
    [ -n "$out" ] && printf '{}' >"$out"
    printf '200'
    ;;
esac
STUB
chmod +x "$tmp/bin/curl"

printf 'test-token' >"$tmp/token"
cat >"$tmp/hub.env" <<EOF
TOWNCOMPUTE_MODE=helper
LUCIDD_PORT=11435
TOWNCOMPUTE_MODEL_DIR=$tmp/models
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$tmp/token
EOF

export TC_ENV_FILE="$tmp/hub.env"
export TC_BIN_DIR="$tmp"
export TC_DEFAULT_MODEL_DIR="$tmp/models"
export TC_MODEL_OWNER=none
export STUB_DIR="$tmp"
export PATH="$tmp/bin:$PATH"
# shellcheck source=/dev/null
. "$here/../model-tools.sh"
tc_init
trap 'rm -rf "$tmp" ${TC_BODY_FILE:+"$TC_BODY_FILE"}' EXIT INT TERM

# --- The import finishes on the third poll ---------------------------------
: >"$tmp/models/granite4.2-3b.gguf"
: >"$tmp/models/too-big.gguf"
printf '%s' '{"models":[]}' >"$tmp/models1.json"
cp "$tmp/models1.json" "$tmp/models2.json"
printf '%s' '{"pool":{"cluster_enabled":false},"models":[{"name":"granite4.2-3b","on_device":true,"source":"local","fits_local":true},{"name":"too-big","on_device":true,"source":"local","fits_local":false}]}' >"$tmp/models3.json"
export STUB_COUNT=3
: >"$tmp/provided.log"
printf '0' >"$tmp/counter"
export TOWNCOMPUTE_OFFER_POLL_SECONDS=0 TOWNCOMPUTE_OFFER_WAIT_SECONDS=20

out=$(tc_wait_offer 2>&1)

check "a model that appears after two empty polls is offered once" 1 \
    "$(grep -c 'granite4.2-3b' "$tmp/provided.log")"
check "a model that is too large is never offered" 0 \
    "$(grep -c 'too-big' "$tmp/provided.log" || true)"
check "a model that is too large is reported once" 1 \
    "$(printf '%s\n' "$out" | grep -c 'Not offered: too-big is larger than this computer can run\.')"
check "the poll stops once every model file is imported" 3 \
    "$(cat "$tmp/counter")"
check "the summary names the offered model" 1 \
    "$(printf '%s\n' "$out" | grep -c 'This computer offers: granite4.2-3b')"

# --- A split model counts once; a vision projector is not a model ----------
mkdir -p "$tmp/split"
: >"$tmp/split/model-00001-of-00002.gguf"
: >"$tmp/split/model-00002-of-00002.gguf"
: >"$tmp/split/mmproj-model.gguf"
: >"$tmp/split/single.gguf"
saved_model_dir=$TC_MODEL_DIR
TC_MODEL_DIR="$tmp/split"
check "a split model counts once and a vision projector is not counted" 2 \
    "$(tc_model_file_count)"
TC_MODEL_DIR=$saved_model_dir

# --- The time limit stops the wait and names what was offered --------------
# Three model files, but LUCID only ever reports the one it imported.
: >"$tmp/models/third.gguf"
printf '%s' '{"pool":{"cluster_enabled":false},"models":[{"name":"granite4.2-3b","on_device":true,"source":"local","fits_local":true}]}' >"$tmp/models1.json"
export STUB_COUNT=1
: >"$tmp/provided.log"
printf '0' >"$tmp/counter"
export TOWNCOMPUTE_OFFER_WAIT_SECONDS=2

timeout_out=$(tc_wait_offer 2>&1)

check "the offer check stops at the time limit and names what was offered" 1 \
    "$(printf '%s\n' "$timeout_out" | grep -c 'Offer check stopped after 10 minutes; offered: granite4.2-3b')"
check "the model found before the time limit was offered" 1 \
    "$(grep -c 'granite4.2-3b' "$tmp/provided.log")"

exit "$failures"
