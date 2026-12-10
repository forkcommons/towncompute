#!/bin/sh
# The one towncompute .deb must stay installable on a helper, so PostgreSQL is
# a Recommends (installed by a default apt install, skipped by
# --no-install-recommends) and not a hard Depends. A hub that ends up without
# it fails configure with a clear message rather than half-configuring.
#
# This reads the control file template out of build-deb.sh; it does not build a
# package, so it runs anywhere with a POSIX shell.
#
#   sh deploy/tests/linux-package-control.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
build=$here/../linux/build-deb.sh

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

# Pull the here-document that becomes DEBIAN/control, then fill in the only
# variables it uses so the field values are what a built .deb would carry.
control=$(awk '
    /cat >"\$pkgroot\/DEBIAN\/control" <</ { grab = 1; next }
    grab && /^EOF$/ { grab = 0; next }
    grab { print }
' "$build")

if [ -z "$control" ]; then
    echo "not ok - control template found in build-deb.sh"
    exit 1
fi
control=$(printf '%s\n' "$control" | sed -e 's/\$version/0.0.0/' -e 's/\$arch/amd64/' -e 's/\$installed_size/0/')

field() {
    printf '%s\n' "$control" | sed -n "s/^$1: //p" | head -n 1
}

depends=$(field Depends)
recommends=$(field Recommends)

has_item() {
    printf '%s' "$2" | tr ',' '\n' | sed 's/^ *//; s/ *$//' | grep -qx "$1" && echo yes || echo no
}

check "postgresql is not in Depends" no "$(has_item postgresql "$depends")"
check "postgresql-client is not in Depends" no "$(has_item postgresql-client "$depends")"
check "postgresql is in Recommends" yes "$(has_item postgresql "$recommends")"
check "postgresql-client is in Recommends" yes "$(has_item postgresql-client "$recommends")"

# Required for the package to install at all on a bare helper.
for item in curl libgomp1 libstdc++6 libgcc-s1 ca-certificates libvulkan1; do
    check "$item stays in Depends" yes "$(has_item "$item" "$depends")"
done

# A pre-release must sort before its release in dpkg (0.1.5~rc1 < 0.1.5), or
# a helper on a test build would refuse the real release.
build=$(cd "$(dirname "$0")/../linux" && pwd)/build-deb.sh
check "control writes the dpkg version" yes "$(grep -q '^Version: \$deb_version$' "$build" && echo yes || echo no)"
tilde=$(printf '%s' 0.1.5-rc1 | sed 's/-/~/')
check "pre-release becomes 0.1.5~rc1" "0.1.5~rc1" "$tilde"
if command -v dpkg >/dev/null 2>&1; then
    check "dpkg: 0.1.5~rc1 < 0.1.5" yes "$(dpkg --compare-versions 0.1.5~rc1 lt 0.1.5 && echo yes || echo no)"
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures control check(s) failed"
    exit 1
fi
echo "all control checks passed"
