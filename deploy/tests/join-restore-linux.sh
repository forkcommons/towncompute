#!/bin/sh
# A join that the hub refuses must leave the computer as it was: hub.env without
# the hub's address, and LUCID's service without the extra start option.
#
#   sh deploy/tests/join-restore-linux.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
script=$here/../linux/towncompute-join.sh

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"

# The control API answers, and then refuses the code.
cat >"$tmp/bin/curl" <<'FAKE'
#!/bin/sh
for arg in "$@"; do url=$arg; done
case "$url" in
*/api/lucid/status) printf '%s' '{"enrollment":{"state":"idle","refused":true}}' ;;
*) printf '200' ;;
esac
FAKE
cat >"$tmp/bin/systemctl" <<'FAKE'
#!/bin/sh
[ "$1" = cat ] && echo 'ExecStart=/opt/towncompute/lucid/lucidd'
echo "$1" >>"$TRIED/calls"
# Keep what LUCID was first started with.
if [ "$1" = restart ] && [ ! -f "$TRIED/drop.conf" ]; then
    cp "$TOWNCOMPUTE_DROP_IN_DIR/bootstrap.conf" "$TRIED/drop.conf"
    cp "$TOWNCOMPUTE_ENV_FILE" "$TRIED/hub.env.tried"
fi
exit 0
FAKE
chmod +x "$tmp/bin/curl" "$tmp/bin/systemctl"

printf 'TOWNCOMPUTE_MODE=helper\n' >"$tmp/hub.env"
cp "$tmp/hub.env" "$tmp/before.env"
json='{"invitation":"i","back_token":"b","hub_url":"https://192.168.0.2","bootstrap":["/ip4/192.168.0.2/tcp/4002"]}'
code=tcjoin1.$(printf '%s' "$json" | base64 | tr '+/' '-_' | tr -d '=\n')

status=0
PATH="$tmp/bin:$PATH" TRIED="$tmp" TOWNCOMPUTE_ENV_FILE="$tmp/hub.env" TOWNCOMPUTE_DROP_IN_DIR="$tmp/drop" \
    sh "$script" "$code" >"$tmp/out" 2>&1 || status=$?

failures=0
check() {
    if [ "$2" = "$3" ]; then echo "ok - $1"; else
        echo "not ok - $1 (expected $2, got $3)"
        failures=$((failures + 1))
    fi
}
check "the join fails" 1 "$status"
check "the hub refused it" yes "$(grep -q 'did not accept' "$tmp/out" && echo yes || echo no)"
check "the hub address is used while it is tried" yes \
    "$(grep -q -- '--bootstrap-peer /ip4/192.168.0.2/tcp/4002' "$tmp/drop.conf" && grep -q '^LUCIDD_BOOTSTRAP_PEERS=' "$tmp/hub.env.tried" 2>/dev/null && echo yes || echo no)"
check "hub.env is as before" yes "$(cmp -s "$tmp/hub.env" "$tmp/before.env" && echo yes || echo no)"
check "no extra start option is left" no "$([ -e "$tmp/drop/bootstrap.conf" ] && echo yes || echo no)"
check "LUCID is started again after the undo" "daemon-reload restart" "$(tail -n 2 "$tmp/calls" | tr '\n' ' ' | sed 's/ $//')"

# A computer that has joined keeps its own settings when a second join fails.
printf 'TOWNCOMPUTE_MODE=helper\nLUCIDD_BOOTSTRAP_PEERS=/ip4/10.0.0.1/tcp/4002\n' >"$tmp/hub.env"
cp "$tmp/hub.env" "$tmp/before.env"
mkdir -p "$tmp/drop"
echo 'the old start option' >"$tmp/drop/bootstrap.conf"
status=0
PATH="$tmp/bin:$PATH" TRIED="$tmp" TOWNCOMPUTE_ENV_FILE="$tmp/hub.env" TOWNCOMPUTE_DROP_IN_DIR="$tmp/drop" \
    sh "$script" "$code" >"$tmp/out" 2>&1 || status=$?
check "the second join fails" 1 "$status"
check "the old settings are back" yes "$(cmp -s "$tmp/hub.env" "$tmp/before.env" && echo yes || echo no)"
check "the old start option is back" "the old start option" "$(cat "$tmp/drop/bootstrap.conf")"
[ "$failures" = 0 ]
