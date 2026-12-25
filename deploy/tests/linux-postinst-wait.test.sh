#!/bin/sh
# On a clean computer apt may configure TownCompute before PostgreSQL, because
# PostgreSQL is only recommended. The hub setup must then wait: postinst asks
# dpkg to call it again at the end of the install. A helper never waits.
#
# This runs the whole postinst with stub commands and a temporary config
# directory: no package is installed, nothing is changed.
#
#   sh deploy/tests/linux-postinst-wait.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
linux=$here/../linux

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0

check() {
    if [ "$3" = "$2" ]; then
        echo "ok - $1"
    else
        echo "not ok - $1"
        echo "  expected: $2"
        echo "  actual:   $3"
        failures=$((failures + 1))
    fi
}

mkdir "$tmp/bin"
for name in getent usermod install systemctl deb-systemd-helper deb-systemd-invoke; do
    printf '#!/bin/sh\nexit 0\n' >"$tmp/bin/$name"
done
printf '#!/bin/sh\necho "configure $*" >>"%s/calls"\n' "$tmp" >"$tmp/bin/towncompute-configure"
printf '#!/bin/sh\necho "trigger $*" >>"%s/calls"\n' "$tmp" >"$tmp/bin/dpkg-trigger"
printf '#!/bin/sh\ncat "%s/states"\n' "$tmp" >"$tmp/bin/dpkg-query"
chmod +x "$tmp/bin/"*
sed "s|/opt/towncompute/bin/towncompute-configure|$tmp/bin/towncompute-configure|" \
    "$linux/debian/postinst" >"$tmp/postinst"

# run ACTION MODE STATE... -> what postinst called, on one line
run() {
    action=$1
    mode=$2
    shift 2
    printf '%s\n' "$@" >"$tmp/states"
    : >"$tmp/calls"
    PATH="$tmp/bin:$PATH" TOWNCOMPUTE_CONFIG_DIR="$tmp/none" TOWNCOMPUTE_INSTALL_MODE=$mode \
        sh "$tmp/postinst" "$action" >/dev/null
    sed 's/ *$//' "$tmp/calls" | tr '\n' ';'
}

wait_call='trigger --no-await towncompute-setup;'
check "hub, PostgreSQL unpacked: wait" "$wait_call" "$(run configure hub installed unpacked)"
check "hub, PostgreSQL half configured: wait" "$wait_call" "$(run configure hub half-configured)"
check "hub, PostgreSQL ready: set up now" 'configure;' "$(run configure hub installed installed)"
check "hub, no PostgreSQL package: set up now" 'configure;' "$(run configure hub '')"
check "hub, called again by dpkg: set up now" 'configure;' "$(run triggered hub unpacked)"
check "helper never waits" 'configure --mode helper;' "$(run configure helper unpacked)"

check "the package listens for its own trigger" yes \
    "$(grep -qx 'interest-noawait towncompute-setup' "$linux/debian/triggers" && echo yes || echo no)"
# shellcheck disable=SC2016
check "the build puts the trigger file in the package" yes \
    "$(grep -q 'debian/triggers" "$pkgroot/DEBIAN/triggers"' "$linux/build-deb.sh" && echo yes || echo no)"

if [ "$failures" -ne 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all wait checks passed"
