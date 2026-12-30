#!/bin/sh
# The macOS join reads an untrusted join code and writes its hub addresses into
# hub.env and the launchd plist, which launchd runs through /bin/sh -c. A
# crafted address must be rejected before any file changes, and a failed join
# must leave the old files in place.
#
#   sh deploy/tests/join-code-macos.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
script=$here/../macos/towncompute-join.sh

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"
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

cat >"$tmp/bin/curl" <<'EOF'
#!/bin/sh
url=
for arg in "$@"; do url=$arg; done
case "$url" in
*/api/lucid/status) printf '%s' '{"enrollment":{"state":"authorized"}}' ;;
*/api/lucid/models) printf '%s' '{"models":[]}' ;;
*) printf '200' ;;
esac
EOF
chmod +x "$tmp/bin/curl"
# No invitation from this stand-in: ask once.
TOWNCOMPUTE_INVITE_TRIES=1
export TOWNCOMPUTE_INVITE_TRIES

cat >"$tmp/bin/launchctl" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$tmp/bin/launchctl"
PATH="$tmp/bin:$PATH"
export PATH

make_code() {
    printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '=\n' | sed 's/^/tcjoin1./'
}

write_plist() {
    cat >"$1" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>-c</string>
		<string>set -a; . /usr/local/etc/towncompute/hub.env; set +a; exec /usr/local/towncompute/lucid/lucidd --listen-address /ip4/0.0.0.0/tcp/$LUCIDD_P2P_PORT --no-default-bootstrap</string>
	</array>
</dict>
</plist>
EOF
}

setup() {
    dir=$1
    mkdir -p "$dir"
    cat >"$dir/hub.env" <<'EOF'
TOWNCOMPUTE_MODE=helper
LUCIDD_PORT=11435
TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=/tmp/token
EOF
    printf 'token' >"$dir/token"
    write_plist "$dir/lucid.plist"
}

run_join() {
    dir=$1
    code=$2
    TOWNCOMPUTE_ENV_FILE="$dir/hub.env" TOWNCOMPUTE_PLIST="$dir/lucid.plist" \
        sh "$script" "$code" >"$dir/out" 2>&1
}

# --- A valid code adds exactly one quoted bootstrap flag ---------------------
dir=$tmp/valid
setup "$dir"
code=$(make_code '{"invitation":"lucid://join/inv1","back_token":"bt","hub_url":"http://hub:8090","bootstrap":["/ip4/10.0.0.5/tcp/4002"]}')
if run_join "$dir" "$code"; then
    check "a valid join code is accepted" "0" "0"
else
    echo "not ok - a valid join code is accepted"
    sed 's/^/  /' "$dir/out"
    failures=$((failures + 1))
fi
check "hub.env holds the validated address" \
    "LUCIDD_BOOTSTRAP_PEERS=/ip4/10.0.0.5/tcp/4002" \
    "$(grep '^LUCIDD_BOOTSTRAP_PEERS=' "$dir/hub.env")"
check "hub.env holds the hub web address, over https, for the update agent" \
    "TOWNCOMPUTE_HUB_URL=https://hub:8090" \
    "$(grep '^TOWNCOMPUTE_HUB_URL=' "$dir/hub.env")"
check "the plist holds one quoted bootstrap flag" \
    '1|--bootstrap-peer "/ip4/10.0.0.5/tcp/4002"' \
    "$(grep -c -- '--bootstrap-peer' "$dir/lucid.plist" | tr -d '\n')|$(sed -n 's/.*\(--bootstrap-peer "[^"]*"\).*/\1/p' "$dir/lucid.plist")"

# --- A crafted address is rejected and changes nothing ----------------------
dir=$tmp/injected
setup "$dir"
before_env=$(cat "$dir/hub.env")
before_plist=$(cat "$dir/lucid.plist")
malicious='{"invitation":"lucid://join/inv1","back_token":"bt","hub_url":"http://hub:8090","bootstrap":["/ip4/1.2.3.4/tcp/4002\"; touch /tmp/towncompute-pwned; echo \""]}'
code=$(make_code "$malicious")
if run_join "$dir" "$code"; then
    echo "not ok - an injected bootstrap address is rejected"
    failures=$((failures + 1))
else
    check "an injected bootstrap address is rejected" "0" "0"
fi
check "hub.env is unchanged after a rejected code" "$before_env" "$(cat "$dir/hub.env")"
check "the plist is unchanged after a rejected code" "$before_plist" "$(cat "$dir/lucid.plist")"
if [ -e /tmp/towncompute-pwned ]; then
    check "the injected command did not run" "absent" "present"
    rm -f /tmp/towncompute-pwned
else
    check "the injected command did not run" "absent" "absent"
fi

# A malformed address (no /tcp port) is rejected too.
dir=$tmp/malformed
setup "$dir"
code=$(make_code '{"invitation":"lucid://join/inv1","back_token":"bt","hub_url":"http://hub:8090","bootstrap":["http://example.com"]}')
if run_join "$dir" "$code"; then
    echo "not ok - a non-multiaddr hub address is rejected"
    failures=$((failures + 1))
else
    check "a non-multiaddr hub address is rejected" "0" "0"
fi

# A real hub code carries the hub's peer ID after the port (/p2p/<base58>).
dir=$tmp/withpeer
setup "$dir"
peer_addr=/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWKuDJiugm72ub79ys12XfSDsA5TZVZsogH6QfNB4JaoYG
code=$(make_code '{"invitation":"lucid://join/inv1","back_token":"bt","hub_url":"http://hub:8090","bootstrap":["'"$peer_addr"'"]}')
if run_join "$dir" "$code"; then
    check "a hub address with a peer ID is accepted" "0" "0"
else
    echo "not ok - a hub address with a peer ID is accepted"
    sed 's/^/  /' "$dir/out"
    failures=$((failures + 1))
fi
check "hub.env holds the address with its peer ID" \
    "LUCIDD_BOOTSTRAP_PEERS=$peer_addr" \
    "$(grep '^LUCIDD_BOOTSTRAP_PEERS=' "$dir/hub.env")"

# A peer ID with characters outside base58 is rejected.
dir=$tmp/badpeer
setup "$dir"
code=$(make_code '{"invitation":"lucid://join/inv1","back_token":"bt","hub_url":"http://hub:8090","bootstrap":["/ip4/10.0.0.5/tcp/4002/p2p/12D3Koo$(id)"]}')
if run_join "$dir" "$code"; then
    echo "not ok - a peer ID with bad characters is rejected"
    failures=$((failures + 1))
else
    check "a peer ID with bad characters is rejected" "0" "0"
fi

exit "$failures"
