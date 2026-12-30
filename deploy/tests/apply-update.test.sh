#!/bin/sh
# The root update script must trust nothing the hub service wrote. This sources
# the script with fake curl/dpkg/apt-get (Linux) or pkgutil/spctl/installer
# (macOS) on PATH and checks that it refuses a bad file name, a symlink, a wrong
# checksum, an unsigned or older package and an unsafe source setting, and that
# it installs a good package from a private copy.
#
#   sh deploy/tests/apply-update.test.sh linux
#   sh deploy/tests/apply-update.test.sh macos
#
# Runs as any user; the script's root-only checks use the file's owner.

set -eu
variant=${1:-linux}
here=$(cd -- "$(dirname -- "$0")" && pwd)
case "$variant" in
linux)
    script=$here/../linux/towncompute-apply-update.sh
    good=towncompute_0.2.0_amd64.deb
    other_name=towncompute_0.2.0_amd64.pkg
    ;;
macos)
    script=$here/../macos/towncompute-apply-update.sh
    good=TownCompute-0.2.0-arm64.pkg
    other_name=TownCompute-0.2.0-arm64.deb
    ;;
*) echo "usage: $0 linux|macos" >&2; exit 2 ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/updates" "$tmp/status" "$tmp/work"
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

# --- fake tools ---
cat >"$tmp/bin/curl" <<'FAKE'
#!/bin/sh
out=
url=
while [ $# -gt 0 ]; do
    case "$1" in
    -o) out=$2; shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
    esac
done
echo "$url" >>"$FAKE_DIR/curl.log"
[ -z "${FAKE_CURL_FAIL:-}" ] || exit 22
case "$url" in
*.sig)
    [ -z "${FAKE_SIG_MISSING:-}" ] || exit 22
    cp "$FAKE_DIR/sums.sig" "$out"
    ;;
*) cp "$FAKE_DIR/sums" "$out" ;;
esac
FAKE
cat >"$tmp/bin/dpkg-deb" <<'FAKE'
#!/bin/sh
case "$3" in
Package) echo "${FAKE_PKG_NAME:-towncompute}" ;;
Version) echo "${FAKE_PKG_VERSION:-0.2.0}" ;;
esac
FAKE
cat >"$tmp/bin/dpkg-query" <<'FAKE'
#!/bin/sh
[ -n "${FAKE_INSTALLED:-}" ] || exit 1
printf '%s' "$FAKE_INSTALLED"
FAKE
cat >"$tmp/bin/dpkg" <<'FAKE'
#!/bin/sh
# dpkg --compare-versions A gt B
[ "$2" != "$4" ] && [ "$(printf '%s\n%s\n' "$2" "$4" | sort -V | tail -n 1)" = "$2" ]
FAKE
cat >"$tmp/bin/apt-get" <<'FAKE'
#!/bin/sh
echo "$*" >>"$FAKE_DIR/install.log"
exit "${FAKE_INSTALL_RC:-0}"
FAKE
cat >"$tmp/bin/installer" <<'FAKE'
#!/bin/sh
echo "$*" >>"$FAKE_DIR/install.log"
exit "${FAKE_INSTALL_RC:-0}"
FAKE
cat >"$tmp/bin/pkgutil" <<'FAKE'
#!/bin/sh
case "$1" in
--check-signature) echo "${FAKE_SIGNATURE:-   1. Developer ID Installer: SCOTT GREGORY CONVERSE (TEAM)}" ;;
--pkg-info) [ -n "${FAKE_INSTALLED:-}" ] || exit 1; echo "version: $FAKE_INSTALLED" ;;
--expand)
    mkdir -p "$3/towncompute-component.pkg"
    echo "<pkg-info identifier=\"org.towncompute.hub\" version=\"${FAKE_PKG_VERSION:-0.2.0}\" auth=\"root\">" \
        >"$3/towncompute-component.pkg/PackageInfo" ;;
esac
FAKE
cat >"$tmp/bin/spctl" <<'FAKE'
#!/bin/sh
exit "${FAKE_SPCTL_RC:-0}"
FAKE
chmod +x "$tmp/bin/"*
PATH="$tmp/bin:$PATH"
export FAKE_DIR=$tmp

export TOWNCOMPUTE_APPLY_UPDATE_NO_MAIN=1
export TOWNCOMPUTE_UPDATES_DIR=$tmp/updates
export TOWNCOMPUTE_UPDATE_STATUS_DIR=$tmp/status
export TOWNCOMPUTE_UPDATE_WORK_PARENT=$tmp/work
export TOWNCOMPUTE_UPDATE_LOG=$tmp/update.log
export TOWNCOMPUTE_UPDATE_SOURCE_FILE=$tmp/no-such-source
# No release key by default: the signature check stays off and every existing
# case below runs the old way.
export TOWNCOMPUTE_RELEASE_KEYS_DIR=$tmp/keys-empty
# shellcheck source=/dev/null
. "$script"

sha_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

state() { sed -n 's/.*"state":"\([^"]*\)".*/\1/p' "$STATUS_DIR/install-result.json" 2>/dev/null; }
installs() { if [ -f "$tmp/install.log" ]; then wc -l <"$tmp/install.log" | tr -d ' '; else echo 0; fi; }

# A good file, and a checksum list that matches it.
printf 'payload-%s\n' "$variant" >"$UPDATES_DIR/$good"
good_sha=$(sha_of "$UPDATES_DIR/$good")
printf '%s  %s\n' "$good_sha" "$good" >"$tmp/sums"

request() {
    printf '{\n  "file": "%s",\n  "sha256": "%s"\n}\n' "$1" "$2" >"$UPDATES_DIR/install-request.json"
}
reset() {
    rm -f "$STATUS_DIR/install-result.json" "$tmp/install.log" "$tmp/curl.log" "$UPDATES_DIR/install-request.json"
    unset FAKE_CURL_FAIL FAKE_SIG_MISSING FAKE_PKG_NAME FAKE_PKG_VERSION FAKE_INSTALLED FAKE_SIGNATURE FAKE_SPCTL_RC FAKE_INSTALL_RC
    TOWNCOMPUTE_UPDATE_SOURCE_FILE=$tmp/no-such-source
    SOURCE_FILE=$tmp/no-such-source
}
refused() { # label
    check "$1: state failed" failed "$(state)"
    check "$1: nothing installed" 0 "$(installs)"
    check "$1: request removed" no "$([ -e "$UPDATES_DIR/install-request.json" ] && echo yes || echo no)"
}

# No request: nothing happens, no result written.
reset
( apply_request )
check "no request writes no result" "" "$(state)"

# Bad names.
for bad in "../$good" "sub/$good" ".hidden-$good" "$other_name" "x y.$good" ""; do
    reset
    request "$bad" "$good_sha"
    ( apply_request )
    refused "bad name '$bad'"
done

# A symlink with a good name (skipped where the system cannot make one).
reset
mv "$UPDATES_DIR/$good" "$UPDATES_DIR/real.bin"
ln -s "$UPDATES_DIR/real.bin" "$UPDATES_DIR/$good" 2>/dev/null || true
if [ -L "$UPDATES_DIR/$good" ]; then
    request "$good" "$good_sha"
    ( apply_request )
    refused "symlink"
else
    echo "skip - symlink (this system cannot make one)"
fi
rm -f "$UPDATES_DIR/$good"
mv "$UPDATES_DIR/real.bin" "$UPDATES_DIR/$good"

# A missing file.
reset
request "TownCompute-9.9.9-arm64.pkg" "$good_sha"
case "$variant" in linux) request "towncompute_9.9.9_amd64.deb" "$good_sha" ;; esac
( apply_request )
refused "missing file"

# Wrong checksum: the file differs from what GitHub lists.
reset
printf '%s  %s\n' "$(printf 'x' | { sha256sum 2>/dev/null || shasum -a 256; } | cut -d' ' -f1)" "$good" >"$tmp/sums.bad"
cp "$tmp/sums" "$tmp/sums.good"
cp "$tmp/sums.bad" "$tmp/sums"
request "$good" "$good_sha"
( apply_request )
refused "wrong sha256"
cp "$tmp/sums.good" "$tmp/sums"

# A hint that does not match the file is refused too.
reset
request "$good" "0000000000000000000000000000000000000000000000000000000000000000"
( apply_request )
refused "wrong hint sha256"

# The file is not in the list.
reset
printf '%s  %s\n' "$good_sha" "other-file" >"$tmp/sums"
request "$good" "$good_sha"
( apply_request )
refused "file not listed"
cp "$tmp/sums.good" "$tmp/sums"

# GitHub cannot be reached.
reset
export FAKE_CURL_FAIL=1
request "$good" "$good_sha"
( apply_request )
refused "checksum list unreachable"

case "$variant" in
linux)
    reset
    export FAKE_PKG_NAME=other-package
    request "$good" "$good_sha"
    ( apply_request )
    refused "wrong package name"

    reset
    export FAKE_INSTALLED=0.2.0
    request "$good" "$good_sha"
    ( apply_request )
    refused "same version"

    reset
    export FAKE_INSTALLED=0.3.0
    request "$good" "$good_sha"
    ( apply_request )
    refused "older version"
    ;;
macos)
    reset
    export FAKE_PKG_VERSION=0.1.15
    request "$good" "$good_sha"
    ( apply_request )
    refused "an older package under a newer name"

    reset
    export FAKE_SIGNATURE="   Status: no signature"
    request "$good" "$good_sha"
    ( apply_request )
    refused "unsigned package"

    reset
    export FAKE_SIGNATURE="   1. Developer ID Installer: SOMEONE ELSE (ABC)"
    request "$good" "$good_sha"
    ( apply_request )
    refused "wrong signer"

    reset
    export FAKE_SPCTL_RC=3
    request "$good" "$good_sha"
    ( apply_request )
    refused "not notarized"

    reset
    export FAKE_INSTALLED=0.2.0
    request "$good" "$good_sha"
    ( apply_request )
    refused "same version"
    ;;
esac

# A source file the service could write is refused; a safe one is used.
reset
printf 'https://example.test/releases
' >"$tmp/source"
chmod 0666 "$tmp/source"
if [ -n "$(find "$tmp/source" -maxdepth 0 -perm -002)" ]; then
    SOURCE_FILE=$tmp/source
    request "$good" "$good_sha"
    ( apply_request )
    refused "world-writable source file"
else
    echo "skip - world-writable source file (this system has no file modes)"
fi
chmod 0644 "$tmp/source"
reset
SOURCE_FILE=$tmp/source
printf 'ftp://example.test/x\n' >"$tmp/source"
request "$good" "$good_sha"
( apply_request )
refused "source file with a non-https address"

# A good install: from a private copy, checksum URL on GitHub by default.
reset
request "$good" "$good_sha"
( apply_request )
check "good: state done" done "$(state)"
check "good: installed once" 1 "$(installs)"
check "good: request removed" no "$([ -e "$UPDATES_DIR/install-request.json" ] && echo yes || echo no)"
installed_path=$(grep -o "[^ ]*$good" "$tmp/install.log" | head -n 1)
case "$installed_path" in
"$UPDATES_DIR"/*) check "good: installs the copy, not the shared file" copy shared ;;
"$tmp/work/"*) check "good: installs the copy, not the shared file" copy copy ;;
*) check "good: installs the copy, not the shared file" copy "other:$installed_path" ;;
esac
check "good: default checksum URL" \
    "https://github.com/forkcommons/towncompute/releases/download/v0.2.0/SHA256SUMS.txt" \
    "$(head -n 1 "$tmp/curl.log")"
check "good: private copy removed" 0 "$(find "$tmp/work" -mindepth 1 | wc -l | tr -d ' ')"

# A safe source file (owned by us, not group/world writable) is used.
reset
printf 'https://mirror.test/dl/\n' >"$tmp/source"
chmod 0644 "$tmp/source"
SOURCE_FILE=$tmp/source
request "$good" "$good_sha"
( apply_request )
check "source file: state done" done "$(state)"
check "source file: its address is used" "https://mirror.test/dl/v0.2.0/SHA256SUMS.txt" "$(head -n 1 "$tmp/curl.log")"

# The installer itself fails: the result says failed.
reset
export FAKE_INSTALL_RC=1
request "$good" "$good_sha"
( apply_request )
check "install failure: state failed" failed "$(state)"

# Helper mode (--local): a file in a root-only folder installs after the same
# checks. The test user stands in for root (the file must be owned by us).
reset
mkdir -p "$tmp/local" && cp "$UPDATES_DIR/$good" "$tmp/local/$good"
( apply_local "$tmp/local/$good" 0.2.0 )
check "local: state done" done "$(state)"
check "local: installed once" 1 "$(installs)"
reset
rc=0
( apply_local "$tmp/local/$good" 0.3.0 ) || rc=$?
check "local: a refusal exits non-zero" 1 "$rc"
refused_local() { check "$1: state failed" failed "$(state)"; check "$1: nothing installed" 0 "$(installs)"; }
refused_local "local: version does not match the file name"
reset
printf 'tampered\n' >"$tmp/local/$good"
( apply_local "$tmp/local/$good" 0.2.0 ) || true
refused_local "local: tampered file"
reset
( apply_local "$tmp/local/sub/$good" 0.2.0 ) || true
refused_local "local: missing file"

# Release signature check. A throwaway key pair is made in the test's own
# temporary folder; no real key and no committed key is involved.
case "$variant" in
linux)
    mkdir -p "$tmp/keys" "$tmp/other-keys"
    if command -v openssl >/dev/null 2>&1 \
        && openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/key.pem" 2>/dev/null; then
        openssl ec -in "$tmp/key.pem" -pubout -out "$tmp/keys/key.pem" 2>/dev/null
        openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/other.pem" 2>/dev/null
        openssl ec -in "$tmp/other.pem" -pubout -out "$tmp/other-keys/key.pem" 2>/dev/null
        cp "$tmp/sums" "$tmp/sums.good"
        openssl dgst -sha256 -sign "$tmp/key.pem" -out "$tmp/sums.sig" "$tmp/sums" 2>/dev/null

        # A key is installed and the signature is good: the update installs.
        reset
        RELEASE_KEYS_DIR=$tmp/keys
        request "$good" "$good_sha"
        ( apply_request )
        check "signature: state done" done "$(state)"
        check "signature: installed once" 1 "$(installs)"
        check "signature: fetched from the release" \
            "https://github.com/forkcommons/towncompute/releases/download/v0.2.0/SHA256SUMS.txt.sig" \
            "$(grep '\.sig$' "$tmp/curl.log" | head -n 1)"

        # The signature was made by a key that is not installed: refused.
        reset
        RELEASE_KEYS_DIR=$tmp/other-keys
        request "$good" "$good_sha"
        ( apply_request )
        refused "signature: wrong key"

        # The checksum list changed after it was signed: refused.
        reset
        RELEASE_KEYS_DIR=$tmp/keys
        printf '%s  %s\n' "$good_sha" "$good" >"$tmp/sums"
        printf 'extra\n' >>"$tmp/sums"
        request "$good" "$good_sha"
        ( apply_request )
        refused "signature: altered checksum list"
        cp "$tmp/sums.good" "$tmp/sums"

        # The release has no signature file: refused.
        reset
        RELEASE_KEYS_DIR=$tmp/keys
        export FAKE_SIG_MISSING=1
        request "$good" "$good_sha"
        ( apply_request )
        refused "signature: missing signature file"

        # The signature file is truncated: refused.
        reset
        RELEASE_KEYS_DIR=$tmp/keys
        head -c 20 "$tmp/sums.sig" >"$tmp/sums.sig.short"
        mv "$tmp/sums.sig" "$tmp/sums.sig.full"
        cp "$tmp/sums.sig.short" "$tmp/sums.sig"
        request "$good" "$good_sha"
        ( apply_request )
        refused "signature: truncated signature"
        mv "$tmp/sums.sig.full" "$tmp/sums.sig"

        # Empty key folder: the old behaviour, no signature needed.
        reset
        RELEASE_KEYS_DIR=$tmp/keys-empty
        request "$good" "$good_sha"
        ( apply_request )
        check "signature: no key keeps the old behaviour" done "$(state)"
        check "signature: no key does not fetch a signature" 0 \
            "$(grep -c '\.sig$' "$tmp/curl.log" 2>/dev/null || true)"

        # Helper path (--local) runs the same signed check.
        reset
        RELEASE_KEYS_DIR=$tmp/keys
        mkdir -p "$tmp/local" && cp "$UPDATES_DIR/$good" "$tmp/local/$good"
        ( apply_local "$tmp/local/$good" 0.2.0 )
        check "signature: local install done" done "$(state)"
        check "signature: local installed once" 1 "$(installs)"

        RELEASE_KEYS_DIR=$tmp/keys-empty
    elif [ -n "${CI:-}" ]; then
        # A CI runner without it must not pass with these checks left out.
        echo "not ok - release signature checks (openssl with ECDSA is not available)"
        failures=$((failures + 1))
    else
        echo "skip - release signature checks (openssl with ECDSA is not available)"
    fi
    ;;
esac

if [ "$failures" -ne 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all apply-update checks passed ($variant)"
