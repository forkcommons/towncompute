#!/bin/sh
# The "Check this backup" button restores into a temporary database, which the
# service creates as the app role. Every installer must therefore give the
# towncompute role CREATEDB, on a new install (CREATE ROLE) and on an upgrade
# (ALTER ROLE), so hubs already installed get it at the next upgrade.
#
#   sh deploy/tests/createdb-role.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$here/../.." && pwd)
failures=0

check_role() {
    file=$1
    label=$2
    if grep -q "CREATE ROLE towncompute LOGIN CREATEDB" "$file" &&
        grep -q "ALTER ROLE towncompute WITH LOGIN CREATEDB" "$file"; then
        echo "ok - $label creates and upgrades the role with CREATEDB"
    else
        echo "not ok - $label does not give towncompute CREATEDB on new install and upgrade"
        grep -n "ROLE towncompute" "$file" || true
        failures=$((failures + 1))
    fi
}

check_role "$root/deploy/windows/scripts/configure.ps1" 'Windows'
check_role "$root/deploy/linux/towncompute-configure.sh" 'Linux'
check_role "$root/deploy/macos/towncompute-configure.sh" 'macOS'

if [ "$failures" -ne 0 ]; then
    exit 1
fi
echo 'all CREATEDB role tests passed'
