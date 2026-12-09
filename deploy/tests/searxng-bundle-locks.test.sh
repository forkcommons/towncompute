#!/usr/bin/env bash
# Checks the pinned SearXNG inputs shared by every installer:
#   - deploy/searxng/pins.env names one SearXNG archive and one CPython archive
#     per platform, each with a 64-character SHA-256
#   - every wheel lock lists the same packages, and every line pins a version
#     with a sha256 hash (so `pip install --require-hashes` never resolves)
#   - the settings template still has both placeholders
#   - the three build scripts stage from deploy/searxng
#
# Runs anywhere with bash (no Python, no network):
#   bash deploy/tests/searxng-bundle-locks.test.sh

set -uo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root=$(cd -- "$here/../.." && pwd)
assets=$root/deploy/searxng
failures=0

ok() { echo "ok - $1"; }
not_ok() {
    echo "not ok - $1: $2"
    failures=$((failures + 1))
}

check() {
    if [ "$2" = "$3" ]; then ok "$1"; else not_ok "$1" "expected=[$3] actual=[$2]"; fi
}

# --- pins -------------------------------------------------------------------
pins=$assets/pins.env
if [ -f "$pins" ]; then ok 'pins.env exists'; else not_ok 'pins.env exists' 'missing'; fi
# shellcheck source=deploy/searxng/pins.env
. "$pins"

check 'the SearXNG commit is pinned' "${#SEARXNG_COMMIT}" 40
check 'the SearXNG archive name follows the commit' "$SEARXNG_ARCHIVE" "searxng-$SEARXNG_COMMIT.tar.gz"
case "$SEARXNG_SHA256" in
[a-f0-9][a-f0-9][a-f0-9][a-f0-9]*) check 'the SearXNG SHA-256 is 64 hex characters' "${#SEARXNG_SHA256}" 64 ;;
*) not_ok 'the SearXNG SHA-256 is 64 hex characters' "got [$SEARXNG_SHA256]" ;;
esac
for platform in LINUX_X86_64 MACOS_ARM64; do
    archive_var="PYTHON_${platform}_ARCHIVE"
    sha_var="PYTHON_${platform}_SHA256"
    archive=${!archive_var}
    sha=${!sha_var}
    case "$archive" in
    cpython-3.12.16+*-install_only.tar.gz) ok "the $platform CPython archive is pinned" ;;
    *) not_ok "the $platform CPython archive is pinned" "got [$archive]" ;;
    esac
    case "$sha" in
    [a-f0-9][a-f0-9][a-f0-9][a-f0-9]*) check "the $platform CPython SHA-256 is 64 hex characters" "${#sha}" 64 ;;
    *) not_ok "the $platform CPython SHA-256 is 64 hex characters" "got [$sha]" ;;
    esac
done

# --- wheel locks ------------------------------------------------------------
names() { sed -n 's/^\([^=]*\)==.*/\1/p' "$1" | sort; }

base=$assets/requirements-windows-x64.lock
for lock in "$assets"/requirements-*.lock; do
    label=$(basename "$lock")
    if [ -f "$lock" ]; then ok "$label exists"; else not_ok "$label exists" 'missing'; fi
    bad=$(awk '!/^[[:alnum:]_.-]+==[^ ]+ --hash=sha256:[a-f0-9]{64}$/' "$lock")
    check "$label pins a version and a sha256 on every line" "$bad" ''
    if [ -s "$base" ]; then
        check "$label has the same packages as the Windows lock" \
            "$(names "$lock" | paste -sd, -)" "$(names "$base" | paste -sd, -)"
    fi
done

# --- settings template ------------------------------------------------------
template=$assets/settings.template.yml
if [ -f "$template" ]; then ok 'settings.template.yml exists'; else not_ok 'settings.template.yml exists' 'missing'; fi
if grep -q '__SEARXNG_PORT__' "$template"; then ok 'the template has the port placeholder'; else not_ok 'the template has the port placeholder' 'missing'; fi
if grep -q '__SEARXNG_SECRET__' "$template"; then ok 'the template has the secret placeholder'; else not_ok 'the template has the secret placeholder' 'missing'; fi
if grep -q 'formats: \[html, json\]' "$template"; then ok 'the template turns on JSON search'; else not_ok 'the template turns on JSON search' 'missing'; fi

# --- build wiring -----------------------------------------------------------
for script in deploy/linux/build-deb.sh deploy/macos/build-pkg.sh deploy/windows/build.ps1; do
    if grep -q 'deploy/searxng\|deploy\\searxng' "$root/$script"; then
        ok "$script uses deploy/searxng"
    else
        not_ok "$script uses deploy/searxng" 'no reference'
    fi
done
if grep -q 'searxng_prepare linux-x86_64' "$root/deploy/linux/build-deb.sh"; then
    ok 'build-deb.sh stages the Linux bundle'
else
    not_ok 'build-deb.sh stages the Linux bundle' 'no searxng_prepare call'
fi
if grep -q 'searxng_prepare macos-arm64' "$root/deploy/macos/build-pkg.sh"; then
    ok 'build-pkg.sh stages the macOS bundle'
else
    not_ok 'build-pkg.sh stages the macOS bundle' 'no searxng_prepare call'
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures test(s) failed"
    exit 1
fi
echo 'all SearXNG lock tests passed'
exit 0
