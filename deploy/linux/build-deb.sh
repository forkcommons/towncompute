#!/usr/bin/env bash
# Build the TownCompute .deb from parts that are already built.
#
#   deploy/linux/build-deb.sh \
#     --service  build/towncompute-service \
#     --dashboard build/dashboard \
#     --lucidd   build/lucidd \
#     --llama-runtime build/runtime-cpu \
#     [--llama-runtime-vulkan build/runtime-vulkan] \
#     [--licenses DIR] [--out DIR] [--version X.Y.Z] [--arch amd64] \
#     [--searxng-cache DIR] [--lucid-source DIR]
#
# The service, dashboard, LUCID and llama.cpp runtime are paths the caller
# produced. It downloads the bundled SearXNG web search server and its own
# CPython, pinned in deploy/searxng/pins.env and cached in build/searxng-cache
# (override with --searxng-cache). For the licence texts
# (scripts/third-party-licenses.mjs) it also fetches the pinned LUCID source
# once into target/lucid-source (or takes a checkout with --lucid-source) and
# any Rust crate cargo does not have yet; that needs cargo, node, git and pnpm,
# with `pnpm install` done in dashboard/. --llama-runtime is
# the CPU llama.cpp build and is installed as runtime-cpu/; the optional
# --llama-runtime-vulkan build is installed as runtime-vulkan/. The version
# defaults to the one in service/Cargo.toml. Writes the .deb and SHA256SUMS to
# --out.

set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$here/../.." && pwd)

service=
dashboard=
lucidd=
llama_runtime=
llama_runtime_vulkan=
licenses=
out=$repo_root/build/linux
version=
arch=amd64
searxng_cache=$repo_root/build/searxng-cache
lucid_source=

usage() {
    sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

die() { echo "build-deb: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
    --service) service=${2:?--service needs a path}; shift 2 ;;
    --dashboard) dashboard=${2:?--dashboard needs a path}; shift 2 ;;
    --lucidd) lucidd=${2:?--lucidd needs a path}; shift 2 ;;
    --llama-runtime) llama_runtime=${2:?--llama-runtime needs a path}; shift 2 ;;
    --llama-runtime-vulkan) llama_runtime_vulkan=${2:?--llama-runtime-vulkan needs a path}; shift 2 ;;
    --licenses) licenses=${2:?--licenses needs a path}; shift 2 ;;
    --out) out=${2:?--out needs a path}; shift 2 ;;
    --version) version=${2:?--version needs a value}; shift 2 ;;
    --arch) arch=${2:?--arch needs a value}; shift 2 ;;
    --searxng-cache) searxng_cache=${2:?--searxng-cache needs a path}; shift 2 ;;
    --lucid-source) lucid_source=${2:?--lucid-source needs a path}; shift 2 ;;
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
if [ -n "$llama_runtime_vulkan" ]; then
    [ -x "$llama_runtime_vulkan/llama-server" ] \
        || die "llama-server not found or not executable in $llama_runtime_vulkan"
fi

if [ -z "$version" ]; then
    version=$(sed -n 's/^version *= *"\([^"]*\)"/\1/p' "$repo_root/service/Cargo.toml" | head -n 1)
fi
[ -n "$version" ] || die "could not read the version from service/Cargo.toml"

work=$(mktemp -d "${TMPDIR:-/tmp}/towncompute-deb.XXXXXX")
trap 'rm -rf "$work"' EXIT
# dpkg sorts "0.1.5-rc1" after "0.1.5" (the part after "-" is a Debian
# revision). "~" sorts before everything, so a pre-release is written
# 0.1.5~rc1 inside the package. The file name keeps the release version.
deb_version=$(printf '%s' "$version" | sed 's/-/~/')
pkgroot=$work/towncompute_${version}_${arch}
mkdir -p "$pkgroot/DEBIAN"

# The hub runs its own SearXNG on loopback with its own CPython: public search
# instances refuse automated queries. Both inputs are pinned and cached.
# shellcheck source=deploy/searxng/bundle.sh
. "$repo_root/deploy/searxng/bundle.sh"
searxng_stage=$work/searxng-stage
mkdir -p "$searxng_stage"
searxng_prepare linux-x86_64 "$searxng_cache" "$searxng_stage"
install -d -m 0755 "$pkgroot/opt/towncompute/searxng"
cp -a "$searxng_stage/searxng/." "$pkgroot/opt/towncompute/searxng/"
# CPython's _dbm module carries Berkeley DB. SearXNG does not use it.
rm -f "$pkgroot"/opt/towncompute/searxng/python/lib/python*/lib-dynload/_dbm.*.so

install -D -m 0755 "$service" "$pkgroot/opt/towncompute/service/towncompute-service"
install -D -m 0755 "$lucidd" "$pkgroot/opt/towncompute/lucid/lucidd"
install -D -m 0755 "$here/towncompute-configure.sh" "$pkgroot/opt/towncompute/bin/towncompute-configure"
install -D -m 0644 "$here/towncompute-units.sh" "$pkgroot/opt/towncompute/bin/towncompute-units.sh"
install -D -m 0755 "$here/towncompute-join.sh" "$pkgroot/opt/towncompute/bin/towncompute-join"
install -D -m 0755 "$here/towncompute-status.sh" "$pkgroot/opt/towncompute/bin/towncompute-status"
install -D -m 0755 "$here/towncompute-models.sh" "$pkgroot/opt/towncompute/bin/towncompute-models"
install -D -m 0755 "$here/towncompute-get-model.sh" "$pkgroot/opt/towncompute/bin/towncompute-get-model"
install -D -m 0755 "$here/towncompute-offer.sh" "$pkgroot/opt/towncompute/bin/towncompute-offer"
install -D -m 0755 "$here/towncompute-apply-update.sh" "$pkgroot/opt/towncompute/bin/towncompute-apply-update"
install -D -m 0755 "$repo_root/deploy/towncompute-apply-role.sh" "$pkgroot/opt/towncompute/bin/towncompute-apply-role"
install -D -m 0755 "$here/hardware-check.sh" "$pkgroot/opt/towncompute/bin/hardware-check"
install -D -m 0644 "$repo_root/deploy/model-tools.sh" \
    "$pkgroot/opt/towncompute/bin/towncompute-model-lib"
install -D -m 0644 "$repo_root/deploy/node-toml-update.sh" \
    "$pkgroot/opt/towncompute/bin/towncompute-node-toml-lib"
install -D -m 0644 "$repo_root/deploy/models.lock" \
    "$pkgroot/opt/towncompute/bin/models.lock"

mkdir -p "$pkgroot/opt/towncompute/dashboard" "$pkgroot/opt/towncompute/lucid/runtime-cpu"
cp -a "$dashboard/." "$pkgroot/opt/towncompute/dashboard/"
cp -a "$llama_runtime/." "$pkgroot/opt/towncompute/lucid/runtime-cpu/"
if [ -n "$llama_runtime_vulkan" ]; then
    mkdir -p "$pkgroot/opt/towncompute/lucid/runtime-vulkan"
    cp -a "$llama_runtime_vulkan/." "$pkgroot/opt/towncompute/lucid/runtime-vulkan/"
fi

install -D -m 0644 "$here/systemd/towncompute.service" \
    "$pkgroot/lib/systemd/system/towncompute.service"
install -D -m 0644 "$here/systemd/towncompute-lucid.service" \
    "$pkgroot/lib/systemd/system/towncompute-lucid.service"
install -D -m 0644 "$here/systemd/towncompute-searxng.service" \
    "$pkgroot/lib/systemd/system/towncompute-searxng.service"
install -D -m 0644 "$here/systemd/towncompute-update.path" \
    "$pkgroot/lib/systemd/system/towncompute-update.path"
install -D -m 0644 "$here/systemd/towncompute-update.service" \
    "$pkgroot/lib/systemd/system/towncompute-update.service"
install -D -m 0644 "$here/systemd/towncompute-role.path" \
    "$pkgroot/lib/systemd/system/towncompute-role.path"
install -D -m 0644 "$here/systemd/towncompute-role.service" \
    "$pkgroot/lib/systemd/system/towncompute-role.service"
install -D -m 0644 "$here/systemd/towncompute-helper-agent.service" \
    "$pkgroot/lib/systemd/system/towncompute-helper-agent.service"
install -D -m 0644 "$here/systemd/towncompute-helper-agent.timer" \
    "$pkgroot/lib/systemd/system/towncompute-helper-agent.timer"

# Release public key(s) for the update signature check. The folder is empty by
# default; while it is empty the updater does not check a release signature.
install -d -m 0755 "$pkgroot/usr/share/towncompute/release-keys"
for key in "$here"/release-keys/*.pem; do
    [ -f "$key" ] || continue
    install -D -m 0644 "$key" "$pkgroot/usr/share/towncompute/release-keys/$(basename "$key")"
done

install -D -m 0755 "$here/debian/postinst" "$pkgroot/DEBIAN/postinst"
install -D -m 0755 "$here/debian/prerm" "$pkgroot/DEBIAN/prerm"
install -D -m 0755 "$here/debian/postrm" "$pkgroot/DEBIAN/postrm"
install -D -m 0644 "$here/debian/triggers" "$pkgroot/DEBIAN/triggers"

license_dir=$pkgroot/opt/towncompute/licenses
mkdir -p "$license_dir"
install -m 0644 "$repo_root/LICENSE" "$license_dir/LICENSE"
install -m 0644 "$repo_root/NOTICE" "$license_dir/NOTICE"
third_party=${licenses:-$repo_root/deploy/windows/licenses}
[ -d "$third_party" ] || die "no third-party license directory at $third_party"
cp -a "$third_party/." "$license_dir/"
install -m 0644 "$searxng_stage/searxng/src/LICENSE" "$license_dir/SEARXNG.txt"
install -m 0644 "$searxng_stage/searxng/python/lib/python3.12/LICENSE.txt" "$license_dir/PYTHON.txt"
# The texts of the code compiled into the service, LUCID and the dashboard.
node "$repo_root/scripts/third-party-licenses.mjs" --system linux-x64 \
    --out "$license_dir/THIRD_PARTY_LICENSES.txt" ${lucid_source:+--lucid-source "$lucid_source"}

# The package ships no Berkeley DB: its source duty is one we do not take on.
found=$(find "$pkgroot" -name '_dbm.*') || die 'the search for _dbm files failed'
[ -z "$found" ] || die "a Berkeley DB module is inside: ${found//$pkgroot/}"
# grep says 1 for "no match"; a match or an unreadable file both stop the build.
rc=0
found=$(grep -rlaE --exclude-dir=licenses 'Berkeley DB [0-9]+\.[0-9]+\.[0-9]+' "$pkgroot") || rc=$?
[ "$rc" -eq 1 ] || die "Berkeley DB is inside, or the search failed: ${found//$pkgroot/}"

installed_size=$(du -sk "$pkgroot" | awk '{print $1}')

cat >"$pkgroot/DEBIAN/control" <<EOF
Package: towncompute
Version: $deb_version
Architecture: $arch
Maintainer: Scott Converse <sconverse@gmail.com>
Installed-Size: $installed_size
Depends: curl, openssl, libgomp1, libstdc++6, libgcc-s1, ca-certificates, libvulkan1
Recommends: postgresql, postgresql-client, mesa-vulkan-drivers
Section: web
Priority: optional
Homepage: https://github.com/forkcommons/towncompute
Description: TownCompute community AI hub
 TownCompute serves a staff dashboard and a member chat page and routes
 chats to the local LUCID engine first. This package installs the
 TownCompute service, the built dashboard, LUCID with its llama.cpp
 runtime, and systemd units that use the distribution's PostgreSQL.
EOF

mkdir -p "$out"
deb=$out/towncompute_${version}_${arch}.deb
rm -f "$deb"
dpkg-deb --root-owner-group --build "$pkgroot" "$deb"

(
    cd "$out"
    rm -f SHA256SUMS
    sha256sum "$(basename "$deb")" >SHA256SUMS
)

echo "package: $deb"
echo "sha256:  $(cut -d' ' -f1 "$out/SHA256SUMS")"
