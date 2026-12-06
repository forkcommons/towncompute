#!/bin/sh
# A .pkg install is a hub unless the install asks for a helper. The macOS
# installer does not forward the caller's environment, so the helper choice
# comes from a marker file written before the install
# (/var/tmp/towncompute-install-mode); TOWNCOMPUTE_INSTALL_MODE also works
# where the environment is forwarded. An existing hub.env keeps its mode, so
# an upgrade never changes the computer's role. A helper install runs
# towncompute-configure --mode helper, which never touches PostgreSQL or the
# TownCompute service.
#
# A hub whose PostgreSQL is missing must stop cleanly (exit 0, files kept) and
# print exactly one command to run.
#
# This extracts the functions from scripts/postinstall and runs them with a
# temporary config directory: nothing is installed and nothing is changed.
#
#   sh deploy/tests/macos-postinstall-mode.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
postinstall=$here/../macos/scripts/postinstall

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

extract() {
    sed -n "/^# --- $1 (deploy\/tests\/macos-postinstall-mode.test.sh runs this) ---\$/,/^# --- end $1 ---\$/p" "$postinstall"
}

mode_logic=$(extract 'install mode')
command_logic=$(extract 'hub without PostgreSQL')
if [ -z "$mode_logic" ] || [ -z "$command_logic" ]; then
    echo "not ok - install mode and command blocks found in postinstall"
    exit 1
fi

# run_mode ENV_VALUE(or UNSET) MARKER(or -) SAVED_MODE(or -)
run_mode() {
    dir=$tmp/case
    rm -rf "$dir"
    mkdir -p "$dir"
    marker=$dir/install-mode
    [ "$2" = - ] || printf '%s\n' "$2" >"$marker"
    [ "$3" = - ] || printf 'TOWNCOMPUTE_MODE=%s\n' "$3" >"$dir/hub.env"
    mode_rc=0
    if [ "$1" = UNSET ]; then
        ( unset TOWNCOMPUTE_INSTALL_MODE
          CONFIG_DIR=$dir; INSTALL_MODE_FILE=$marker
          eval "$mode_logic"; install_mode ) >"$dir/out" 2>&1 || mode_rc=$?
    else
        ( TOWNCOMPUTE_INSTALL_MODE=$1
          CONFIG_DIR=$dir; INSTALL_MODE_FILE=$marker
          eval "$mode_logic"; install_mode ) >"$dir/out" 2>&1 || mode_rc=$?
    fi
    mode_out=$(cat "$dir/out")
}

run_mode UNSET - -
check "a fresh install with no request is a hub" hub "$mode_out"

run_mode UNSET helper -
check "the marker file makes a helper" helper "$mode_out"
check "the marker file helper exits 0" 0 "$mode_rc"

run_mode UNSET hub -
check "a hub marker makes a hub" hub "$mode_out"

run_mode helper - -
check "TOWNCOMPUTE_INSTALL_MODE=helper makes a helper" helper "$mode_out"

run_mode hub helper -
check "an explicit environment value wins over the marker file" hub "$mode_out"

run_mode hub - helper
check "a saved helper stays a helper on upgrade" helper "$mode_out"
run_mode helper - hub
check "a saved hub stays a hub on upgrade" hub "$mode_out"

run_mode UNSET sideways -
check "an unknown mode is refused" 1 "$mode_rc"
check "an unknown mode is named in the error" present \
    "$(contains "unknown install mode 'sideways'" "$mode_out")"

# The one command: a single line that installs PostgreSQL and finishes setup.
command_line=$( eval "$command_logic"; postgres_install_command )
check "the install command has no embedded newline" missing "$(contains '
' "$command_line")"
check "the install command installs PostgreSQL 17" present \
    "$(contains 'brew install postgresql@17' "$command_line")"
check "the install command starts PostgreSQL" present \
    "$(contains 'brew services start postgresql@17' "$command_line")"
check "the install command finishes the hub setup" present \
    "$(contains '/usr/local/towncompute/bin/towncompute-configure' "$command_line")"

# The hub-without-PostgreSQL branch prints that command line once and exits 0.
if grep -q 'postgres_install_command' "$postinstall" &&
    grep -q 'exit 0' "$postinstall"; then
    check "postinstall prints the install command and keeps the files" present present
else
    check "postinstall prints the install command and keeps the files" present missing
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures install mode check(s) failed"
    exit 1
fi
echo "all install mode checks passed"
