#!/usr/bin/env bash
# Build the TownCompute macOS .pkg (Apple Silicon, unsigned) from source in one
# command. Run from anywhere on macOS with rustup, node and pnpm available:
#
#   deploy/macos/build-hosted.sh <version> <out_dir>
#
# Builds the service, the dashboard, lucidd (pinned commit) and fetches the
# pinned llama.cpp runtime (checksum verified), records BUILD-PROVENANCE.txt in
# the payload, then calls build-pkg.sh. Writes:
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

# llama.cpp release asset for macOS arm64: pinned tag, asset, and its sha256
# (from the GitHub release asset digest).
llama_tag=b12977
llama_asset=llama-b12977-bin-macos-arm64.tar.gz
llama_sha256=3eca6041c3a4e1a42c56136c34b88c55f5dc52028b8947f3e688548de1d7b1c9
# LUCID: our fork, pinned commit.
lucid_repo=https://github.com/scottconverse/phase.git
lucid_commit=b30b2d0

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
cargo build --release --manifest-path "$repo_root/service/Cargo.toml" \
    --target-dir "$repo_root/target/service"

echo "build-hosted: building the dashboard"
(
    cd "$repo_root/dashboard"
    pnpm install --frozen-lockfile
    pnpm build
)

echo "build-hosted: fetching LUCID at $lucid_commit"
rm -rf "$build/phase"
mkdir -p "$build"
git clone --filter=blob:none --no-checkout "$lucid_repo" "$build/phase"
git -C "$build/phase" checkout --detach "$lucid_commit"
want=$(git -C "$build/phase" rev-parse "$lucid_commit^{commit}")
have=$(git -C "$build/phase" rev-parse HEAD)
[ "$have" = "$want" ] || die "LUCID checkout is $have, expected $want"
git -C "$build/phase" log -1 --format='build-hosted: lucid %H %s'

echo "build-hosted: building lucidd"
cargo build --release -p lucidd --manifest-path "$build/phase/Cargo.toml" \
    --target-dir "$repo_root/target/lucidd"

echo "build-hosted: fetching llama.cpp $llama_tag (checksum verified)"
rm -rf "$build/llama-download" "$build/llama-extract" "$build/llama-runtime"
mkdir -p "$build/llama-download" "$build/llama-extract" "$build/llama-runtime"
url="https://github.com/ggml-org/llama.cpp/releases/download/$llama_tag/$llama_asset"
curl -fsSL --retry 3 -o "$build/llama-download/$llama_asset" "$url"
printf '%s  %s\n' "$llama_sha256" "$build/llama-download/$llama_asset" \
    | shasum -a 256 -c -
tar -xzf "$build/llama-download/$llama_asset" -C "$build/llama-extract"
server=$(find "$build/llama-extract" -maxdepth 3 -type f -name llama-server | head -n 1)
[ -n "$server" ] || die "llama-server not found in the llama.cpp archive"
cp -a "$(dirname "$server")/." "$build/llama-runtime/"
[ -x "$build/llama-runtime/llama-server" ] || die "llama-server is not executable"

provenance=$build/BUILD-PROVENANCE.txt
{
    printf 'package_version: %s\n' "$version"
    printf 'source_commit: %s\n' "$source_commit"
    printf 'source_ref: %s\n' "$source_ref"
} >"$provenance"

echo "build-hosted: building the .pkg"
"$here/build-pkg.sh" \
    --service "$repo_root/target/service/release/towncompute-service" \
    --dashboard "$repo_root/dashboard/dist" \
    --lucidd "$repo_root/target/lucidd/release/lucidd" \
    --llama-runtime "$build/llama-runtime" \
    --licenses "$repo_root/deploy/windows/licenses" \
    --provenance "$provenance" \
    --version "$version" \
    --out "$out"

pkg=$out/TownCompute-${version}-arm64.pkg
[ -f "$pkg" ] || die "build-pkg.sh did not write $pkg"
echo "build-hosted: package: $pkg"
