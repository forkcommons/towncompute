#!/usr/bin/env bash
# Build the TownCompute macOS .pkg (Apple Silicon) from parts that are already
# built. The output is unsigned; signing and notarization run separately in
# scottconverse-apps/towncompute-macos-signing. Must run on macOS: it uses
# pkgbuild and productbuild.
#
#   deploy/macos/build-pkg.sh \
#     --service  build/towncompute-service \
#     --dashboard build/dashboard \
#     --lucidd   build/lucidd \
#     --llama-runtime build/llama-runtime \
#     [--provenance FILE] [--licenses DIR] [--out DIR] [--version X.Y.Z] \
#     [--searxng-cache DIR] [--postgres-cache DIR] [--lucid-source DIR]
#
# The service, dashboard, LUCID and llama.cpp runtime are paths the caller
# produced. It downloads the bundled SearXNG web search server and its
# own CPython, pinned in deploy/searxng/pins.env and cached in
# build/searxng-cache (override with --searxng-cache). The hub's PostgreSQL 17.6
# (EnterpriseDB macOS binaries, about 360 MB, pinned by SHA-256) is cached in
# build/postgres-cache (override with --postgres-cache); see postgres-bundle.sh.
# The version defaults to
# the one in service/Cargo.toml. Writes TownCompute-<version>-arm64.pkg and
# SHA256SUMS to --out. --provenance copies FILE into the payload as
# BUILD-PROVENANCE.txt. The package is not signed or notarized. For the licence
# texts (scripts/third-party-licenses.mjs) it also fetches the pinned LUCID
# source once into target/lucid-source (or takes a checkout with
# --lucid-source) and any Rust crate cargo does not have yet; that needs cargo,
# node, git and pnpm, with `pnpm install` done in dashboard/.

set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$here/../.." && pwd)

service=
dashboard=
lucidd=
llama_runtime=
licenses=
provenance=
out=$repo_root/build/macos
version=
searxng_cache=$repo_root/build/searxng-cache
lucid_source=
postgres_cache=$repo_root/build/postgres-cache

usage() {
    sed -n '2,28p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

die() { echo "build-pkg: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
    --service) service=${2:?--service needs a path}; shift 2 ;;
    --dashboard) dashboard=${2:?--dashboard needs a path}; shift 2 ;;
    --lucidd) lucidd=${2:?--lucidd needs a path}; shift 2 ;;
    --llama-runtime) llama_runtime=${2:?--llama-runtime needs a path}; shift 2 ;;
    --licenses) licenses=${2:?--licenses needs a path}; shift 2 ;;
    --provenance) provenance=${2:?--provenance needs a path}; shift 2 ;;
    --out) out=${2:?--out needs a path}; shift 2 ;;
    --version) version=${2:?--version needs a value}; shift 2 ;;
    --searxng-cache) searxng_cache=${2:?--searxng-cache needs a path}; shift 2 ;;
    --lucid-source) lucid_source=${2:?--lucid-source needs a path}; shift 2 ;;
    --postgres-cache) postgres_cache=${2:?--postgres-cache needs a path}; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) die "unknown argument: $1" ;;
    esac
done

[ -n "$service" ] || die "--service is required"
[ -n "$dashboard" ] || die "--dashboard is required"
[ -n "$lucidd" ] || die "--lucidd is required"
[ -n "$llama_runtime" ] || die "--llama-runtime is required"

[ -f "$service" ] || die "service binary not found: $service"
[ -d "$dashboard" ] || die "dashboard directory not found: $dashboard"
[ -f "$dashboard/index.html" ] || die "dashboard has no index.html: $dashboard"
[ -f "$lucidd" ] || die "lucidd binary not found: $lucidd"
[ -x "$llama_runtime/llama-server" ] || die "llama-server not found or not executable in $llama_runtime"

command -v pkgbuild >/dev/null 2>&1 || die "pkgbuild not found (run on macOS)"
command -v productbuild >/dev/null 2>&1 || die "productbuild not found (run on macOS)"
for tool in unzip lipo otool install_name_tool codesign; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool not found (run on macOS)"
done

if [ -z "$version" ]; then
    version=$(sed -n 's/^version *= *"\([^"]*\)"/\1/p' "$repo_root/service/Cargo.toml" | head -n 1)
fi
[ -n "$version" ] || die "could not read the version from service/Cargo.toml"

work=$(mktemp -d "${TMPDIR:-/tmp}/towncompute-pkg.XXXXXX")
trap 'rm -rf "$work"' EXIT
pkgroot=$work/root
install_dir=$pkgroot/usr/local/towncompute

# The hub runs its own SearXNG on loopback with its own CPython: public search
# instances refuse automated queries. Both inputs are pinned and cached.
# shellcheck source=deploy/searxng/bundle.sh
. "$repo_root/deploy/searxng/bundle.sh"
searxng_stage=$work/searxng-stage
mkdir -p "$searxng_stage"
searxng_prepare macos-arm64 "$searxng_cache" "$searxng_stage"

# The hub's own PostgreSQL, so a hub installs with no hand step.
# shellcheck source=deploy/macos/postgres-bundle.sh
. "$here/postgres-bundle.sh"
postgres_stage=$work/postgres-stage
postgres_prepare "$postgres_cache" "$postgres_stage" || die "could not prepare the bundled PostgreSQL"

install -d -m 0755 "$install_dir/service" "$install_dir/lucid/runtime" \
    "$install_dir/dashboard" "$install_dir/bin" "$install_dir/licenses"
install -m 0755 "$service" "$install_dir/service/towncompute-service"
install -m 0755 "$lucidd" "$install_dir/lucid/lucidd"
install -m 0755 "$here/towncompute-configure.sh" "$install_dir/bin/towncompute-configure"
install -m 0755 "$here/towncompute-join.sh" "$install_dir/bin/towncompute-join"
install -m 0755 "$here/towncompute-status.sh" "$install_dir/bin/towncompute-status"
install -m 0755 "$here/towncompute-models.sh" "$install_dir/bin/towncompute-models"
install -m 0755 "$here/towncompute-get-model.sh" "$install_dir/bin/towncompute-get-model"
install -m 0755 "$here/towncompute-offer.sh" "$install_dir/bin/towncompute-offer"
install -m 0755 "$here/towncompute-apply-update.sh" "$install_dir/bin/towncompute-apply-update"
install -m 0755 "$repo_root/deploy/towncompute-apply-role.sh" "$install_dir/bin/towncompute-apply-role"
install -m 0755 "$here/hardware-check.sh" "$install_dir/bin/hardware-check"
install -m 0644 "$repo_root/deploy/model-tools.sh" "$install_dir/bin/towncompute-model-lib"
install -m 0644 "$repo_root/deploy/node-toml-update.sh" "$install_dir/bin/towncompute-node-toml-lib"
install -m 0644 "$repo_root/deploy/models.lock" "$install_dir/bin/models.lock"
install -m 0755 "$here/uninstall.sh" "$install_dir/uninstall.sh"
cp -a "$searxng_stage/searxng" "$install_dir/searxng"
cp -a "$postgres_stage/postgres" "$install_dir/postgres"
if [ -n "$provenance" ]; then
    [ -f "$provenance" ] || die "provenance file not found: $provenance"
    install -m 0644 "$provenance" "$install_dir/BUILD-PROVENANCE.txt"
fi
cp -a "$dashboard/." "$install_dir/dashboard/"
cp -a "$llama_runtime/." "$install_dir/lucid/runtime/"

install -d -m 0755 "$pkgroot/Library/LaunchDaemons"
install -m 0644 "$here/launchd/org.towncompute.service.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.service.plist"
install -m 0644 "$here/launchd/org.towncompute.postgres.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.postgres.plist"
install -m 0644 "$here/launchd/org.towncompute.lucid.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.lucid.plist"
install -m 0644 "$here/launchd/org.towncompute.searxng.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.searxng.plist"
install -m 0644 "$here/launchd/org.towncompute.update.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.update.plist"
install -m 0644 "$here/launchd/org.towncompute.role.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.role.plist"
install -m 0644 "$here/launchd/org.towncompute.helper-agent.plist" \
    "$pkgroot/Library/LaunchDaemons/org.towncompute.helper-agent.plist"

license_dir=$install_dir/licenses
install -m 0644 "$repo_root/LICENSE" "$license_dir/LICENSE"
install -m 0644 "$repo_root/NOTICE" "$license_dir/NOTICE"
third_party=${licenses:-$repo_root/deploy/windows/licenses}
[ -d "$third_party" ] || die "no third-party license directory at $third_party"
cp -a "$third_party/." "$license_dir/"
install -m 0644 "$searxng_stage/searxng/src/LICENSE" "$license_dir/SEARXNG.txt"
install -m 0644 "$searxng_stage/searxng/python/lib/python3.12/LICENSE.txt" "$license_dir/PYTHON.txt"
# The texts of the code compiled into the service, LUCID and the dashboard.
node "$repo_root/scripts/third-party-licenses.mjs" --system macos-arm64 \
    --out "$license_dir/THIRD_PARTY_LICENSES.txt" ${lucid_source:+--lucid-source "$lucid_source"}

mkdir -p "$out"
chmod 0755 "$here/scripts/postinstall"
component=$work/towncompute-component.pkg
pkgbuild \
    --root "$pkgroot" \
    --install-location / \
    --identifier org.towncompute.hub \
    --version "$version" \
    --ownership recommended \
    --scripts "$here/scripts" \
    "$component"

pkg=$out/TownCompute-${version}-arm64.pkg
rm -f "$pkg"
productbuild --package "$component" "$pkg"

(
    cd "$out"
    rm -f SHA256SUMS
    shasum -a 256 "$(basename "$pkg")" >SHA256SUMS
)

echo "package: $pkg"
echo "sha256:  $(cut -d' ' -f1 "$out/SHA256SUMS")"
