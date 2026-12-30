#!/bin/sh
# TownCompute update installer for macOS. Runs as root, started by the
# org.towncompute.update LaunchDaemon (WatchPaths) when the hub service writes
# an install request.
#
# The hub service is an unprivileged account and is never given root. It only
# asks: it writes <data>/updates/install-request.json naming a downloaded .pkg.
# Nothing in that request is trusted. This script
#   1. accepts only a plain file name, only in the updates folder, only a
#      regular file (not a symlink);
#   2. copies the file into a root-only folder and checks THAT copy;
#   3. checks the copy's SHA-256 against the SHA256SUMS.txt it downloads itself
#      over HTTPS from the GitHub release of that version;
#   4. checks the package is signed by the TownCompute Developer ID, is
#      accepted by Gatekeeper (notarized), and is newer than the installed one;
#   5. installs it with installer(8).
# It writes a small result file the hub service can read, so the dashboard can
# say what happened. The test deploy/tests/apply-update.test.sh sources this
# file with TOWNCOMPUTE_APPLY_UPDATE_NO_MAIN=1 and runs the pieces.

set -u

UPDATES_DIR=${TOWNCOMPUTE_UPDATES_DIR:-/Library/Application Support/TownCompute/data/updates}
STATUS_DIR=${TOWNCOMPUTE_UPDATE_STATUS_DIR:-/var/run/towncompute-update}
RELEASE_BASE=https://github.com/forkcommons/towncompute/releases/download
# Root-owned file, one line: another release-download address to use instead of
# GitHub (for testing before a release). Used only when owned by root and not
# writable by anyone else; the hub service account cannot create or change it.
SOURCE_FILE=${TOWNCOMPUTE_UPDATE_SOURCE_FILE:-/usr/local/etc/towncompute/update-source}
WORK_PARENT=${TOWNCOMPUTE_UPDATE_WORK_PARENT:-/var/tmp}
LOG_FILE=${TOWNCOMPUTE_UPDATE_LOG:-/Library/Logs/TownCompute/update.log}
PACKAGE_ID=org.towncompute.hub
SIGNER="Developer ID Installer: SCOTT GREGORY CONVERSE"

WORK=
VERSION=
LAST_STATE=

log() { printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >>"$LOG_FILE" 2>/dev/null || true; }

cleanup() {
    [ -n "$WORK" ] && rm -rf "$WORK"
    WORK=
}

# Write the result file. The status folder is root-owned, so the hub service
# can read it but cannot swap it for a link that points somewhere else.
write_status() {
    state=$1
    LAST_STATE=$state
    message=$(printf '%s' "$2" | tr -d '"\\' | tr '\n\r' '  ' | cut -c1-300)
    mkdir -p "$STATUS_DIR" || return 0
    chmod 0755 "$STATUS_DIR" 2>/dev/null || true
    tmp=$(mktemp "$STATUS_DIR/.result.XXXXXX") || return 0
    printf '{"state":"%s","message":"%s","version":"%s"}\n' "$state" "$message" "$VERSION" >"$tmp"
    chmod 0644 "$tmp"
    mv -f "$tmp" "$STATUS_DIR/install-result.json"
}

# If the script stops while still "running" (killed, timed out), say so, so the
# dashboard is not left waiting for ever.
on_exit() {
    if [ "$LAST_STATE" = running ]; then
        write_status failed "The update stopped before it finished. Nothing more will happen; check the update log on the hub computer."
    fi
    cleanup
}

refuse() {
    log "refused: $1"
    write_status failed "$1"
    cleanup
    exit "${REFUSE_RC:-0}"
}

# The SHA-256 of a file, or nothing.
file_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# A field from the request file. Only a hint; the value is checked again.
request_field() {
    head -c 4096 "$2" 2>/dev/null \
        | sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" | head -n 1
}

# Succeeds for a plain package file name: no slash, no "..", no leading dot,
# only safe characters, named TownCompute-<version>-<arch>.pkg.
plain_package_name() {
    case "$1" in
    "" | *[!A-Za-z0-9._+~-]* | .* | *..*) return 1 ;;
    TownCompute-*-*.pkg) return 0 ;;
    esac
    return 1
}

# The version inside TownCompute-<version>-<arch>.pkg. The architecture is the
# last dash-separated part; the version may itself hold a dash (0.1.4-rc1).
version_from_name() {
    rest=${1#TownCompute-}
    rest=${rest%.pkg}
    printf '%s' "${rest%-*}"
}

# The version the package itself carries. Its signature covers that, not the
# file's name.
pkg_version() {
    rm -rf "$2"
    pkgutil --expand "$1" "$2" >/dev/null 2>&1 || return 0
    for info in "$2"/PackageInfo "$2"/*.pkg/PackageInfo; do
        [ -f "$info" ] || continue
        line=$(grep -o '<pkg-info[^>]*>' "$info" | head -n 1)
        case "$line" in
        *" identifier=\"$PACKAGE_ID\""*) printf '%s' "$line" | sed -n 's/.* version="\([^"]*\)".*/\1/p' ;;
        esac
    done
}

# Succeeds when version $1 is newer than $2 (numeric parts; a release is newer
# than its own pre-release).
version_gt() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        split(a, ab, "-"); split(b, bb, "-")
        na = split(ab[1], x, "."); nb = split(bb[1], y, ".")
        n = (na > nb) ? na : nb
        for (i = 1; i <= n; i++) {
            xi = x[i] + 0; yi = y[i] + 0
            if (xi > yi) exit 0
            if (xi < yi) exit 1
        }
        # Same core version: a release is newer than its pre-release, and
        # pre-releases compare part by part (rc10 > rc9 > rc1, beta < rc).
        if (ab[2] == "" && bb[2] != "") exit 0
        if (ab[2] == "" || bb[2] == "") exit 1
        pa = split(ab[2], p, "."); pb = split(bb[2], q, ".")
        n = (pa > pb) ? pa : pb
        for (i = 1; i <= n; i++) {
            if (i > pa) exit 1
            if (i > pb) exit 0
            sa = p[i]; sb = q[i]
            match(sa, /[0-9]+$/); ta = (RSTART ? substr(sa, 1, RSTART - 1) : sa); da = (RSTART ? substr(sa, RSTART) : "")
            match(sb, /[0-9]+$/); tb = (RSTART ? substr(sb, 1, RSTART - 1) : sb); db = (RSTART ? substr(sb, RSTART) : "")
            if (ta > tb) exit 0
            if (ta < tb) exit 1
            if (da == "" && db != "") exit 1
            if (da != "" && db == "") exit 0
            if (da + 0 > db + 0) exit 0
            if (da + 0 < db + 0) exit 1
        }
        exit 1
    }'
}

plain_version() {
    case "$1" in
    "" | *[!A-Za-z0-9._+~-]* | [!0-9]*) return 1 ;;
    esac
    return 0
}

# The expected hash for a file name in a SHA256SUMS file.
sums_hash() {
    awk -v f="$2" '
        { n = $2; sub(/^\*/, "", n)
          if (n == f && length($1) == 64) { print tolower($1); exit } }' "$1"
}

# Set BASE to the release-download address: GitHub, or the root-owned override.
resolve_release_base() {
    BASE=$RELEASE_BASE
    if [ ! -e "$SOURCE_FILE" ] && [ ! -L "$SOURCE_FILE" ]; then
        return 0
    fi
    if [ -L "$SOURCE_FILE" ] || [ ! -f "$SOURCE_FILE" ] || [ ! -O "$SOURCE_FILE" ] \
        || [ -n "$(find "$SOURCE_FILE" -maxdepth 0 \( -perm -020 -o -perm -002 \) 2>/dev/null)" ]; then
        return 1
    fi
    value=$(head -c 2048 "$SOURCE_FILE" | sed -n '1p' | tr -d '[:space:]')
    case "$value" in
    https://* | http://127.0.0.1[:/]* | http://localhost[:/]*) BASE=${value%/} ;;
    *) return 1 ;;
    esac
    return 0
}

# Download SHA256SUMS(.txt) for a version into $2. Plain http is allowed only
# for a loopback test address from the root-owned override file.
fetch_sums() {
    case "$BASE" in
    http://*) proto='=http' ;;
    *) proto='=https' ;;
    esac
    for name in SHA256SUMS.txt SHA256SUMS; do
        if curl -fsSL --proto "$proto" --tlsv1.2 --max-time 60 \
            -o "$2" "$BASE/v$1/$name" 2>/dev/null && [ -s "$2" ]; then
            return 0
        fi
    done
    return 1
}

apply_request() {
    request=$UPDATES_DIR/install-request.json
    if [ ! -e "$request" ] && [ ! -L "$request" ]; then
        return 0
    fi
    file=
    hint_sha=
    if [ -f "$request" ] && [ ! -L "$request" ]; then
        file=$(request_field file "$request")
        hint_sha=$(request_field sha256 "$request")
    fi
    # Say "running" before the request goes away, so the dashboard never sees
    # an old result in between. Then remove the request so it cannot start a
    # second run.
    write_status running "Checking the update."
    rm -f "$request"
    log "request for '$file'"

    plain_package_name "$file" || refuse "The update request did not name a TownCompute package file, so nothing was installed."
    src=$UPDATES_DIR/$file
    if [ -L "$src" ] || [ ! -f "$src" ]; then
        refuse "The downloaded update file is missing or is not a plain file, so nothing was installed."
    fi
    VERSION=$(version_from_name "$file")
    plain_version "$VERSION" || refuse "The update file name has no valid version, so nothing was installed."

    write_status running "Checking the update."
    umask 077
    WORK=$(mktemp -d "$WORK_PARENT/towncompute-update.XXXXXX") || refuse "TownCompute could not make a private work folder."
    chmod 0700 "$WORK"
    pkg=$WORK/$file
    cp -P "$src" "$pkg" || refuse "TownCompute could not copy the update file."
    if [ -L "$pkg" ] || [ ! -f "$pkg" ]; then
        refuse "The downloaded update file is not a plain file, so nothing was installed."
    fi

    verify_and_install "$pkg" "$file" "$hint_sha"
    cleanup
}

# Check a copied package file against the GitHub checksum list and install it.
# $1 package copy in the private work folder, $2 file name, $3 optional SHA-256
# the caller saw when it downloaded the file. All checks are the same whether
# the request came from the hub dashboard or from the helper agent.
verify_and_install() {
    pkg=$1
    file=$2
    hint_sha=${3:-}
    resolve_release_base || refuse "The update source setting is not safe (it must be a root-owned file holding an https address), so nothing was installed."
    fetch_sums "$VERSION" "$WORK/sums" || refuse "TownCompute could not download the checksum list for version $VERSION from GitHub, so nothing was installed."
    expected=$(sums_hash "$WORK/sums" "$file")
    [ -n "$expected" ] || refuse "The GitHub checksum list for version $VERSION does not list this file, so nothing was installed."
    actual=$(file_sha256 "$pkg")
    [ "$actual" = "$expected" ] || refuse "The update file does not match the checksum published on GitHub, so nothing was installed."
    if [ -n "$hint_sha" ] && [ "$hint_sha" != "$actual" ]; then
        refuse "The update file is not the one that was checked when it was downloaded, so nothing was installed."
    fi

    signature=$(pkgutil --check-signature "$pkg" 2>&1 || true)
    case "$signature" in
    *"$SIGNER"*) ;;
    *) refuse "The update package is not signed by TownCompute, so nothing was installed." ;;
    esac
    spctl --assess --type install "$pkg" >/dev/null 2>&1 || refuse "macOS does not accept the update package (it is not notarized), so nothing was installed."
    [ "$(pkg_version "$pkg" "$WORK/expanded")" = "$VERSION" ] ||
        refuse "The package version does not match its file name, so nothing was installed."
    installed=$(pkgutil --pkg-info "$PACKAGE_ID" 2>/dev/null | sed -n 's/^version: //p' | head -n 1)
    if [ -n "$installed" ] && ! version_gt "$VERSION" "$installed"; then
        refuse "Version $VERSION is not newer than the installed version $installed, so nothing was installed."
    fi

    write_status running "Installing version $VERSION. TownCompute will restart."
    log "installing $file"
    if installer -pkg "$pkg" -target / >>"$LOG_FILE" 2>&1; then
        log "installed $VERSION"
        write_status done "TownCompute $VERSION is installed."
    else
        log "installer failed"
        write_status failed "The install did not finish. The log is $LOG_FILE on the hub computer."
    fi
}

# Helper mode: install a package the helper agent downloaded into a root-only
# folder. Usage: towncompute-apply-update --local FILE VERSION
# FILE must be a plain package file owned by root. The version must match the
# file name, and every check of a dashboard update runs again (checksum list
# from the release, package identity, signature on macOS, newer than installed).
apply_local() {
    src=$1
    VERSION=$2
    # The helper agent needs to know a refusal from an install.
    REFUSE_RC=1
    file=$(basename "$src")
    write_status running "Checking the update."
    plain_package_name "$file" || refuse "The file is not a TownCompute package name, so nothing was installed."
    plain_version "$VERSION" || refuse "The version is not valid, so nothing was installed."
    [ "$(version_from_name "$file")" = "$VERSION" ] || refuse "The file name does not match version $VERSION, so nothing was installed."
    if [ -L "$src" ] || [ ! -f "$src" ] || [ ! -O "$src" ]; then
        refuse "The package file is missing, is a link, or is not owned by root, so nothing was installed."
    fi
    log "local package '$file'"
    umask 077
    WORK=$(mktemp -d "$WORK_PARENT/towncompute-update.XXXXXX") || refuse "TownCompute could not make a private work folder."
    chmod 0700 "$WORK"
    pkg=$WORK/$file
    cp -P "$src" "$pkg" || refuse "TownCompute could not copy the update file."
    if [ -L "$pkg" ] || [ ! -f "$pkg" ]; then
        refuse "The update file is not a plain file, so nothing was installed."
    fi
    verify_and_install "$pkg" "$file" ""
    cleanup
}

if [ -z "${TOWNCOMPUTE_APPLY_UPDATE_NO_MAIN:-}" ]; then
    if [ "$(id -u)" -ne 0 ]; then
        echo "towncompute-apply-update: must run as root" >&2
        exit 1
    fi
    trap on_exit EXIT
    if [ "${1:-}" = "--local" ]; then
        [ $# -eq 3 ] || { echo "usage: towncompute-apply-update --local FILE VERSION" >&2; exit 2; }
        apply_local "$2" "$3"
        [ "$LAST_STATE" = done ] && exit 0
        exit 1
    fi
    apply_request
    exit 0
fi
