#!/bin/sh
# A .deb install is a hub unless the install asks for a helper with
# TOWNCOMPUTE_INSTALL_MODE=helper. An existing hub.env keeps its mode, so an
# upgrade never changes the computer's role. A helper install runs
# towncompute-configure --mode helper, which skips PostgreSQL and the
# TownCompute service.
#
# This extracts the install_mode function from DEBIAN/postinst and runs it with
# a temporary config directory: no package is installed, nothing is changed.
#
#   sh deploy/tests/linux-postinst-mode.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
postinst=$here/../linux/debian/postinst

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

logic=$(sed -n '/^# --- install mode (deploy\/tests\/linux-postinst-mode.test.sh runs this) ---$/,/^# --- end install mode ---$/p' "$postinst")
if [ -z "$logic" ]; then
    echo "not ok - install_mode block found in postinst"
    exit 1
fi

# run_mode ENV_VALUE(or UNSET) SAVED_MODE(or -) -> sets mode_out and mode_rc
run_mode() {
    dir=$tmp/case
    rm -rf "$dir"
    mkdir -p "$dir"
    [ "$2" = - ] || printf 'TOWNCOMPUTE_MODE=%s\n' "$2" >"$dir/hub.env"
    mode_rc=0
    if [ "$1" = UNSET ]; then
        ( unset TOWNCOMPUTE_INSTALL_MODE; CONFIG_DIR=$dir; eval "$logic"; install_mode ) \
            >"$dir/out" 2>&1 || mode_rc=$?
    else
        ( TOWNCOMPUTE_INSTALL_MODE=$1; CONFIG_DIR=$dir; eval "$logic"; install_mode ) \
            >"$dir/out" 2>&1 || mode_rc=$?
    fi
    mode_out=$(cat "$dir/out")
}

run_mode UNSET -
check "a fresh install with no request is a hub" hub "$mode_out"
check "a fresh install with no request exits 0" 0 "$mode_rc"
check "hub.env is not needed to make the decision" missing \
    "$(contains 'No such file' "$mode_out")"

run_mode helper -
check "TOWNCOMPUTE_INSTALL_MODE=helper makes a helper" helper "$mode_out"
check "helper exits 0" 0 "$mode_rc"

run_mode hub -
check "TOWNCOMPUTE_INSTALL_MODE=hub makes a hub" hub "$mode_out"

run_mode hub helper
check "a saved helper stays a helper on upgrade" helper "$mode_out"
run_mode helper hub
check "a saved hub stays a hub on upgrade" hub "$mode_out"
run_mode UNSET helper
check "a saved helper survives an upgrade with no request" helper "$mode_out"

run_mode sideways -
check "an unknown request is refused" 1 "$mode_rc"
check "an unknown request is named in the error" present \
    "$(contains "unknown TOWNCOMPUTE_INSTALL_MODE 'sideways'" "$mode_out")"

# The postinstall must pass the mode to towncompute-configure, because that is
# what skips PostgreSQL and the hub service for a helper.
if grep -q 'towncompute-configure --mode helper' "$postinst"; then
    check "postinst runs configure with --mode helper" present present
else
    check "postinst runs configure with --mode helper" present missing
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures install mode check(s) failed"
    exit 1
fi
echo "all install mode checks passed"
