#!/usr/bin/env bash
# Download, verify and unpack the pinned third-party release for one system.
#
#   deploy/third-party-fetch.sh <system> <dest_dir>
#
# <system> is windows-x64, linux-x64 or macos-arm64. The values come from
# deploy/third-party.lock next to this script.
#
# On success the caller uses:
#
#   <dest_dir>/unpacked/lucidd          (lucidd.exe on Windows)
#   <dest_dir>/unpacked/runtime/        llama-server on Windows and macOS
#   <dest_dir>/unpacked/runtime-cpu/    llama-server on Linux (CPU build)
#   <dest_dir>/unpacked/runtime-vulkan/ llama-server on Linux (Vulkan build)
#   <dest_dir>/unpacked/SOURCE.txt      exact source URLs and commits
#   <dest_dir>/unpacked/LICENSES/       AGPL and MIT texts
#
# The Linux archive ships both llama.cpp flavors so the installer can choose
# one on the host; Windows and macOS ship a single runtime/.
#
# Refuses a PENDING_RELEASE checksum, so an installer can never ship an
# unverified archive.

set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
lock=${THIRD_PARTY_LOCK:-$here/third-party.lock}

die() { echo "third-party-fetch: $*" >&2; exit 1; }

if [ $# -ne 2 ]; then
    sed -n '2,22p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
    exit 2
fi
system=$1
dest=$2
[ -f "$lock" ] || die "missing lock file $lock"

# Top-level scalar (the first `key = "value"` before any table).
lock_scalar() {
    awk -v key="$1" '
        /^\[/ { exit }
        $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
            line = $0
            sub(/^[^=]*=[[:space:]]*/, "", line)
            gsub(/^"|"[[:space:]]*$/, "", line)
            print line
            exit
        }' "$lock"
}

# One field from the [[archive]] block whose system matches.
lock_archive() {
    awk -v sys="$system" -v key="$1" '
        /^\[\[archive\]\]/ { inblk = 1; sysval = ""; next }
        /^\[/ { inblk = 0 }
        inblk && /^[[:space:]]*system[[:space:]]*=/ {
            line = $0
            sub(/^[^=]*=[[:space:]]*/, "", line)
            gsub(/"/, "", line)
            sysval = line
        }
        inblk && sysval == sys && $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
            line = $0
            sub(/^[^=]*=[[:space:]]*/, "", line)
            gsub(/^"|"[[:space:]]*$/, "", line)
            print line
            exit
        }' "$lock"
}

repo=$(lock_scalar repo)
tag=$(lock_scalar tag)
file=$(lock_archive file)
sha=$(lock_archive sha256)
[ -n "$repo" ] && [ -n "$tag" ] || die "lock file has no repo or tag"
[ -n "$file" ] || die "lock file has no archive for $system"
[ -n "$sha" ] || die "lock file has no sha256 for $system"
printf '%s' "$sha" | grep -Eq '^[0-9a-fA-F]{64}$' \
    || die "sha256 for $file is '$sha'; fill it from the release SHA256SUMS first"

mkdir -p "$dest"
archive="$dest/$file"
url="$repo/releases/download/$tag/$file"
if [ -f "$archive" ]; then
    echo "third-party-fetch: using cached $archive"
else
    echo "third-party-fetch: downloading $url"
    curl -fsSL --retry 3 -o "$archive" "$url"
fi

if command -v sha256sum >/dev/null 2>&1; then
    printf '%s  %s\n' "$sha" "$archive" | sha256sum -c -
else
    printf '%s  %s\n' "$sha" "$archive" | shasum -a 256 -c -
fi

rm -rf "$dest/unpacked"
mkdir -p "$dest/unpacked"
case "$file" in
    *.zip) unzip -q "$archive" -d "$dest/unpacked" ;;
    *.tar.gz) tar -xzf "$archive" -C "$dest/unpacked" ;;
    *) die "unsupported archive type: $file" ;;
esac

exe=lucidd
case "$system" in windows-*) exe=lucidd.exe ;; esac
[ -f "$dest/unpacked/$exe" ] || die "archive has no $exe"
case "$system" in
linux-*)
    [ -x "$dest/unpacked/runtime-cpu/llama-server" ] \
        || die "archive has no runtime-cpu/llama-server"
    [ -x "$dest/unpacked/runtime-vulkan/llama-server" ] \
        || die "archive has no runtime-vulkan/llama-server"
    ;;
*)
    [ -f "$dest/unpacked/runtime/llama-server" ] \
        || [ -f "$dest/unpacked/runtime/llama-server.exe" ] \
        || die "archive has no runtime/llama-server"
    ;;
esac
echo "third-party-fetch: ready in $dest/unpacked"
