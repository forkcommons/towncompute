#!/usr/bin/env bash
# Build the TownCompute macOS .pkg (Apple Silicon, unsigned) from source in one
# command. Run from anywhere on macOS with rustup, node and pnpm available:
#
#   deploy/macos/build-hosted.sh <version> <out_dir>
#
# Builds the service and the dashboard, downloads the pinned third-party
# release (LUCID plus the llama.cpp runtime, SHA-256 verified), records
# BUILD-PROVENANCE.txt in the payload, then calls build-pkg.sh, which also
# downloads and verifies the pinned SearXNG and CPython archives (cached in
# build/searxng-cache). Writes:
#
#   <out_dir>/TownCompute-<version>-arm64.pkg
#   <out_dir>/SHA256SUMS
#
# The package is not signed or notarized. The signing workflow calls this
# script and then signs and notarizes the result.

set -euo pipefail
umask 022

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$here/../.." && pwd)

usage() {
    sed -n '2,15p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

die() { echo "build-hosted: $*" >&2; exit 1; }

if [ $# -ne 2 ]; then
    usage >&2
    exit 2
fi

version=$1
out=$2
[ -n "$version" ] || die "version is required"
[ -n "$out" ] || die "out_dir is required"

for tool in cargo pnpm node curl tar shasum git; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool not found in PATH"
done

build=$repo_root/build
mkdir -p "$out"

source_commit=$(git -C "$repo_root" rev-parse HEAD) \
    || die "cannot read the source commit (not a git checkout?)"
source_ref=${SOURCE_REF:-${GITHUB_REF:-local}}

echo "build-hosted: version=$version commit=$source_commit ref=$source_ref"

echo "build-hosted: building the service"
cargo build --release --locked --manifest-path "$repo_root/service/Cargo.toml" \
    --target-dir "$repo_root/target/service"

echo "build-hosted: building the dashboard"
(
    cd "$repo_root/dashboard"
    pnpm install --frozen-lockfile
    pnpm build
)

echo "build-hosted: fetching the pinned third-party release"
rm -rf "$build/deps"
mkdir -p "$build/deps"
"$here/../third-party-fetch.sh" macos-arm64 "$build/deps"
lucidd=$build/deps/unpacked/lucidd
llama_runtime=$build/deps/unpacked/runtime
[ -x "$lucidd" ] || die "lucidd not found or not executable in the third-party release"
[ -x "$llama_runtime/llama-server" ] || die "llama-server not found in the third-party release"
cat "$build/deps/unpacked/SOURCE.txt"

provenance=$build/BUILD-PROVENANCE.txt
{
    printf 'package_version: %s\n' "$version"
    printf 'source_commit: %s\n' "$source_commit"
    printf 'source_ref: %s\n' "$source_ref"
    printf '\n--- third-party release ---\n'
    cat "$build/deps/unpacked/SOURCE.txt"
} >"$provenance"

echo "build-hosted: building the .pkg"
"$here/build-pkg.sh" \
    --service "$repo_root/target/service/release/towncompute-service" \
    --dashboard "$repo_root/dashboard/dist" \
    --lucidd "$lucidd" \
    --llama-runtime "$llama_runtime" \
    --licenses "$repo_root/deploy/windows/licenses" \
    --provenance "$provenance" \
    --version "$version" \
    --out "$out"

pkg=$out/TownCompute-${version}-arm64.pkg
[ -f "$pkg" ] || die "build-pkg.sh did not write $pkg"
echo "build-hosted: package: $pkg"
