#!/bin/sh
# The release carries the source code of the LGPL libraries. This checks the
# gate that looks at the release folder (scripts/check-release-files.sh) and
# that the versions scripts/third-party-sources.sh collects are still the ones
# the installers are built with.
#
#   sh deploy/tests/release-files.test.sh

set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/tc-release.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0
ok() { echo "ok - $1"; }
not_ok() { echo "not ok - $1"; failures=$((failures + 1)); }

sum() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"
    else shasum -a 256 "$@"; fi
}
name=TownCompute-9.8.7-third-party-sources
sources=$root/scripts/third-party-sources.sh
# The gate runs from a copy of the repository whose pinned list carries the
# same folders and file names, with the hashes of the small files made here.
gatedir=$work/root/scripts
mkdir -p "$gatedir" && cp "$root/scripts/check-release-files.sh" "$gatedir/"
pin() { # folder, file: adds a line whose pinned content is the file name
    echo "$2" >"$work/content"
    echo "$1|$2|$(sum "$work/content" | cut -d' ' -f1)|https://example.invalid/$2" >>"$gatedir/third-party-sources.sh"
}
pins() {
    : >"$gatedir/third-party-sources.sh"
    sed -n 's/^\([^|][^|]*\)|\([^|]*\)|[0-9a-f]\{64\}|.*/\1 \2/p' "$sources" >"$work/pinned"
    while read -r folder pinned; do pin "$folder" "$pinned"; done <"$work/pinned"
}
pins
[ -s "$work/pinned" ] || not_ok 'no pinned file was read from third-party-sources.sh'
# An archive with the pinned files, all but those that match $1.
archive() {
    rm -rf "${work:?}/tree" && mkdir -p "$work/tree/$name" &&
        while read -r folder pinned; do
            case "$pinned" in "${1:-nothing}"*) continue ;; esac
            mkdir -p "$work/tree/$name/$folder" && echo "$pinned" >"$work/tree/$name/$folder/$pinned"
        done <"$work/pinned" &&
        tar -czf "$work/dir/$name.tar.gz" -C "$work/tree" "$name"
}
sums() { (cd "$work/dir" && sum $name.tar.gz README.txt >$name.SHA256SUMS); }
good() {
    rm -rf "${work:?}/dir" && mkdir "$work/dir" && archive &&
        echo 'TownCompute 9.8.7: source code of the LGPL libraries in the installers' >"$work/dir/README.txt" &&
        sums
}
gate() { sh "$gatedir/check-release-files.sh" "$work/dir" 9.8.7 >"$work/log" 2>&1; }
fails() {
    if gate; then not_ok "the gate stops $1"; else ok "the gate stops $1"; fi
}

good
if gate; then ok 'the gate passes a complete folder'; else not_ok "the gate passes a complete folder: $(cat "$work/log")"; fi
for file in $name.tar.gz README.txt $name.SHA256SUMS; do
    good && rm "$work/dir/$file"
    fails "a folder without $file"
done
good && echo changed >>"$work/dir/$name.tar.gz"
fails 'an archive that does not match its checksum'
good && (cd "$work/dir" && sum README.txt >$name.SHA256SUMS)
fails 'a checksum list that leaves the archive out'
good && (cd "$work/dir" && sed 's/9\.8\.7/9.8.6/' README.txt >r && mv r README.txt && sum $name.tar.gz README.txt >$name.SHA256SUMS)
fails 'a README of another version'
good && echo old >"$work/dir/TownCompute-9.8.6-third-party-sources.tar.gz"
fails 'an archive of another version beside it'
good && archive attohttpc && sums
fails 'an archive that leaves a source out'
# Right names, other content, and checksums made for that archive.
good && : >"$work/tree/$name/mpl/option-ext-0.2.0.crate" &&
    tar -czf "$work/dir/$name.tar.gz" -C "$work/tree" "$name" && sums
fails 'an archive whose file is not the pinned one'
good && pin Some-Folder_2 extra-1.0.tar.gz
fails 'an archive that leaves out a source of a folder with a dash or a capital'
pins

# Versions: third-party-sources.sh against what the installers are built from.
# The crates decided on one by one in the licence check have their source.
decided=$(sed -n "s/^  '\([^ ]*\) \([^:]*\): MPL-2.0',$/\1-\2/p" "$root/scripts/third-party-licenses.mjs")
[ -n "$decided" ] || not_ok 'no decided crate was read from third-party-licenses.mjs'
for crate in $decided; do
    if grep -qF "|$crate.crate|" "$sources"; then ok "$crate has its source"
    else not_ok "$crate has no source in third-party-sources.sh"; fi
done
locked=$(sed -n 's/^tag *= *"\([^"]*\)".*/\1/p' "$root/deploy/third-party.lock")
reviewed=$(sed -n 's/^third_party_tag=//p' "$sources")
if [ -n "$locked" ] && [ "$locked" = "$reviewed" ]; then ok "the sources were collected for $locked"
else not_ok "third-party.lock is at $locked, the sources were collected for '$reviewed'"; fi
for package in lxml curl_cffi; do
    for system in windows-x64 linux-x86_64 macos-arm64; do
        system_lock=$root/deploy/searxng/requirements-$system.lock
        version=$(sed -n "s/^$package==\([^ ]*\) .*/\1/p" "$system_lock")
        if [ -n "$version" ] && grep -qF "|$package-$version.tar.gz|" "$sources"; then
            ok "$package $version on $system has its source"
        else not_ok "$package '$version' on $system has no source in third-party-sources.sh"; fi
    done
done

[ "$failures" -eq 0 ] || { echo "$failures test(s) failed"; exit 1; }
echo 'all release file tests passed'
