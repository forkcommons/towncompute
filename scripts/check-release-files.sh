#!/bin/sh
# Release gate: the folder of release files carries the source code of the LGPL
# libraries and MPL-2.0 crates for this version, with every file that
# scripts/third-party-sources.sh pins, each one with the pinned content.
#
#   sh scripts/check-release-files.sh FOLDER [VERSION]
#
# VERSION defaults to the one in service/Cargo.toml.

set -u
die() { echo "release check: $*" >&2; exit 1; }
dir=${1:?usage: check-release-files.sh FOLDER [VERSION]}
root=$(cd "$(dirname "$0")/.." && pwd)
version=${2:-$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$root/service/Cargo.toml" | head -n 1)}
[ -n "$version" ] || die 'no version'
name=TownCompute-$version-third-party-sources

cd "$dir" || die "no folder $dir"
for file in "$name.tar.gz" README.txt "$name.SHA256SUMS"; do
    [ -s "$file" ] || die "$file is missing"
done
for file in TownCompute-*-third-party-sources*; do
    case "$file" in
    "$name".*) ;;
    *) die "$file is for another version than $version" ;;
    esac
done
head -n 1 README.txt | grep -qF "TownCompute $version:" || die "README.txt is not for version $version"
for file in "$name.tar.gz" README.txt; do
    awk -v f="$file" '$2 == f || $2 == "*" f { found = 1 } END { exit !found }' "$name.SHA256SUMS" ||
        die "$name.SHA256SUMS does not list $file"
done
sum() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"
    else shasum -a 256 "$@"; fi
}
sum -c "$name.SHA256SUMS" >/dev/null || die 'a checksum does not match'
# The names are not enough: every pinned file in the archive must be the file
# that was pinned. An archive made before the list changed fails here too.
pinned=$(sed -n 's/^\([^|][^|]*\)|\([^|]*\)|\([0-9a-f]\{64\}\)|.*/\3 \1\/\2/p' "$root/scripts/third-party-sources.sh")
[ -n "$pinned" ] || die 'no pinned source was read from scripts/third-party-sources.sh'
work=$(mktemp -d) || die 'no temporary folder'
trap 'rm -rf "$work"' EXIT
tar -xzf "$name.tar.gz" -C "$work" || die "$name.tar.gz cannot be read"
printf '%s\n' "$pinned" | while read -r hash file; do
    [ -f "$work/$name/$file" ] || die "$name.tar.gz does not hold $file"
    got=$(sum "$work/$name/$file" | cut -d' ' -f1)
    [ "$got" = "$hash" ] || die "$name.tar.gz: $file is not the pinned file"
done || exit 1
echo "release check: the third-party sources for $version are there"
