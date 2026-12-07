#!/bin/sh
# A package upgrade installs the shipped LUCID plist again, which has no
# --bootstrap-peer flag. towncompute-configure must put the hub addresses the
# join saved in hub.env back into the plist, quoted, exactly once each.
#
# This extracts the bootstrap-flag functions from towncompute-configure and
# runs them on a stub plist and a stub hub.env: nothing is installed.
#
#   sh deploy/tests/macos-bootstrap-flags.test.sh

set -eu

here=$(cd -- "$(dirname -- "$0")" && pwd)
configure=$here/../macos/towncompute-configure.sh

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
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

contains() {
    case "$2" in
    *"$1"*) echo present ;;
    *) echo missing ;;
    esac
}

logic=$(sed -n '/^# --- bootstrap flags (deploy\/tests\/macos-bootstrap-flags.test.sh runs this) ---$/,/^# --- end bootstrap flags ---$/p' "$configure")
if [ -z "$logic" ]; then
    echo "not ok - bootstrap flags block found in towncompute-configure.sh"
    exit 1
fi

plist=$tmp/org.towncompute.lucid.plist
env=$tmp/hub.env
cat >"$plist" <<'PLIST'
<plist version="1.0">
<dict>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>-c</string>
		<string>exec /usr/local/towncompute/lucid/lucidd --listen-address /ip4/0.0.0.0/tcp/$LUCIDD_P2P_PORT --no-default-bootstrap</string>
	</array>
</dict>
</plist>
PLIST

# The way towncompute-configure reads a saved value.
peers() {
    sed -n 's/^LUCIDD_BOOTSTRAP_PEERS=//p' "$env" 2>/dev/null | head -n 1
}

apply() {
    (
        eval "$logic"
        apply_bootstrap_flags "$plist" "$(peers)"
    )
}

count_flags() { grep -o -- '--bootstrap-peer' "$plist" | wc -l | tr -d ' '; }

# --- One address is added, quoted, after --no-default-bootstrap ------------
printf 'LUCIDD_BOOTSTRAP_PEERS=/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWFAKEHUB\n' >"$env"
apply
check "the hub address is written once" 1 "$(count_flags)"
check "the hub address is quoted" present \
    "$(contains '--bootstrap-peer "/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWFAKEHUB"' "$(cat "$plist")")"
check "the flag follows --no-default-bootstrap" present \
    "$(contains '--no-default-bootstrap --bootstrap-peer' "$(cat "$plist")")"

# --- A re-run does not add a second flag -----------------------------------
apply
check "a re-run keeps exactly one flag" 1 "$(count_flags)"
check "a re-run keeps one --no-default-bootstrap" 1 \
    "$(grep -o -- '--no-default-bootstrap' "$plist" | wc -l | tr -d ' ')"

# --- A bad address is skipped, a good one is written -----------------------
printf 'LUCIDD_BOOTSTRAP_PEERS=/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWFAKEHUB,/tmp/evil;rm -rf /\n' >"$env"
out=$(apply 2>&1)
check "a bad address is not written" missing "$(contains '/tmp/evil' "$(cat "$plist")")"
check "the good address is still written" 1 "$(count_flags)"
check "a bad address is named in one line" present \
    "$(contains "skipping invalid hub address '/tmp/evil;rm -rf /'" "$out")"

# --- No saved address leaves the shipped plist alone -----------------------
# A fresh package upgrade installs the shipped plist (no flag); an empty
# hub.env adds nothing to it.
cat >"$plist" <<'PLIST'
<plist version="1.0">
<dict>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>-c</string>
		<string>exec /usr/local/towncompute/lucid/lucidd --listen-address /ip4/0.0.0.0/tcp/$LUCIDD_P2P_PORT --no-default-bootstrap</string>
	</array>
</dict>
</plist>
PLIST
printf 'LUCIDD_BOOTSTRAP_PEERS=\n' >"$env"
apply
check "an empty hub.env writes no flag" 0 "$(count_flags)"

if [ "$failures" -ne 0 ]; then
    echo "$failures bootstrap flag check(s) failed"
    exit 1
fi
echo "all bootstrap flag checks passed"
