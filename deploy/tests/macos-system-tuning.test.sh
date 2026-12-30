#!/bin/sh
# A TownCompute install on macOS must keep the Mac awake on AC power, keep its
# clock in sync, and put the two binaries through the application firewall.
# Runs towncompute-configure in its dry-run mode with fake pmset, systemsetup
# and socketfilterfw on PATH: nothing on the test machine is changed.
#
#   sh deploy/tests/macos-system-tuning.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
configure=$here/../macos/towncompute-configure.sh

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

contains() {
    case "$2" in
    *"$1"*) echo present ;;
    *) echo missing ;;
    esac
}

for tool in pmset systemsetup socketfilterfw; do
    cat >"$tmp/bin/$tool" <<'EOF'
#!/bin/sh
exit 0
EOF
    chmod +x "$tmp/bin/$tool"
done

PATH="$tmp/bin:$PATH"
export PATH

out=$(sh "$configure" --dry-run)
check "dry-run turns off plugged-in sleep only" "present" \
    "$(contains 'would run: pmset -c sleep 0' "$out")"
check "dry-run leaves the battery setting alone" "missing" \
    "$(contains 'pmset -b' "$out")"
check "dry-run turns on network time" "present" \
    "$(contains 'would run: systemsetup -setusingnetworktime on' "$out")"
check "dry-run adds LUCID to the firewall" "present" \
    "$(contains '--add /usr/local/towncompute/lucid/lucidd' "$out")"
check "dry-run unblocks LUCID in the firewall" "present" \
    "$(contains '--unblockapp /usr/local/towncompute/lucid/lucidd' "$out")"
check "dry-run adds the hub service to the firewall" "present" \
    "$(contains '--add /usr/local/towncompute/service/towncompute-service' "$out")"

# A helper install plans the same firewall entries; the existence check keeps
# an entry out when the binary was not installed.
out=$(sh "$configure" --mode helper --dry-run)
check "a helper still plans the LUCID firewall entry" "present" \
    "$(contains '--add /usr/local/towncompute/lucid/lucidd' "$out")"

# Without the tools: skip cleanly and change nothing. A Mac has the real ones,
# so removing the stand-ins does not make them missing: run a copy of the script
# that looks for names and a path that do not exist.
mkdir "$tmp/macos"
cp "$here/../node-toml-update.sh" "$tmp/"
sed -e 's/command -v pmset/command -v tc-no-pmset/' \
    -e 's/command -v systemsetup/command -v tc-no-systemsetup/' \
    -e 's/command -v socketfilterfw/command -v tc-no-socketfilterfw/' \
    -e "s|/usr/libexec/ApplicationFirewall/socketfilterfw|$tmp/no-socketfilterfw|" \
    "$configure" >"$tmp/macos/configure.sh"
out=$(sh "$tmp/macos/configure.sh" --dry-run)
check "missing pmset is a clean skip" "present" \
    "$(contains 'pmset is not available; leaving the sleep settings alone' "$out")"
check "missing systemsetup is a clean skip" "present" \
    "$(contains 'systemsetup is not available; leaving clock sync alone' "$out")"
check "missing socketfilterfw is a clean skip" "present" \
    "$(contains 'socketfilterfw is not available; skipping the macOS firewall step' "$out")"

exit "$failures"
