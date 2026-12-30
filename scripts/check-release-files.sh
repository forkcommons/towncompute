#!/bin/sh
# Release gate: the folder of release files carries the source code of the LGPL
# libraries for this version, as scripts/third-party-sources.sh wrote it.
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
if command -v sha256sum >/dev/null 2>&1; then sha256sum -c "$name.SHA256SUMS" >/dev/null
else shasum -a 256 -c "$name.SHA256SUMS" >/dev/null; fi || die 'a checksum does not match'
echo "release check: the third-party sources for $version are there"
