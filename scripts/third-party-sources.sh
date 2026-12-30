#!/usr/bin/env bash
# Collect the source code we owe for the LGPL libraries and the MPL-2.0 crates
# inside the installers into one archive for the release page.
#
#   scripts/third-party-sources.sh VERSION OUT_DIR
#
# Writes TownCompute-VERSION-third-party-sources.tar.gz, its README.txt and
# TownCompute-VERSION-third-party-sources.SHA256SUMS for those two. Every file is pinned by SHA-256, and the GNU files are also
# checked against their signatures with the GNU keyring. Needs curl 7.71 or later, gpgv, tar
# and sha256sum or shasum. The versions are those in
# deploy/windows/licenses/INNER-LIBRARIES.md: change both together.

set -euo pipefail

version=${1:?usage: third-party-sources.sh VERSION OUT_DIR}
out=${2:?usage: third-party-sources.sh VERSION OUT_DIR}
name=TownCompute-$version-third-party-sources
# The deploy/third-party.lock tag the list below was last checked for. A new tag
# means new binaries: check the list, then change this.
third_party_tag=deps-d0f55b8-llama-b13526

die() { echo "third-party-sources: $*" >&2; exit 1; }
sum() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"
    else shasum -a 256 "$@"; fi
}

# folder | file name | SHA-256 | address
sources() {
    cat <<'EOF'
libiconv|libiconv-1.15.tar.gz|ccf536620a45458d26ba83887a983b96827001e92a13847b45e4925cc8913178|https://ftp.gnu.org/gnu/libiconv/libiconv-1.15.tar.gz
libiconv|libiconv-1.18.tar.gz|3b08f5f4f9b4eb82f151a7040bfd6fe6c6fb922efe4b1659c66ea933276965e8|https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz
libiconv|libiconv-1.19.tar.gz|88dd96a8c0464eca144fc791ae60cd31cd8ee78321e67397e25fc095c4a19aa6|https://ftp.gnu.org/gnu/libiconv/libiconv-1.19.tar.gz
gettext|gettext-0.19.8.tar.gz|3da4f6bd79685648ecf46dab51d66fcdddc156f41ed07e580a696a38ac61d48f|https://ftp.gnu.org/gnu/gettext/gettext-0.19.8.tar.gz
gettext|gettext-0.19.8.1.tar.gz|ff942af0e438ced4a8b0ea4b0b6e0d6d657157c5e2364de57baa279c1c125c43|https://ftp.gnu.org/gnu/gettext/gettext-0.19.8.1.tar.gz
gettext|gettext-0.25.tar.gz|aee02dab79d9138fdcc7226b67ec985121bce6007edebe30d0e39d42f69a340e|https://ftp.gnu.org/gnu/gettext/gettext-0.25.tar.gz
libidn2|libidn2-2.3.7.tar.gz|4c21a791b610b9519b9d0e12b8097bf2f359b12f8dd92647611a929e6bfd7d64|https://ftp.gnu.org/gnu/libidn/libidn2-2.3.7.tar.gz
lxml|lxml-6.2.1.tar.gz|6cb01e7459e7a99d0e446ef323ec4e2c50549407d606756d1ed5f3e0dc82b8c6|https://files.pythonhosted.org/packages/7c/b6/bf9f4746ced527642368ca56a9afe7f8c640fbf672c0f3d64d90f3d4a11f/lxml-6.2.1.tar.gz
lxml|lxml-6.2.1-repository.tar.gz|7c0d87906486a40014ebedb2600eac7fb079ad67e1236b41000f74a58e63598a|https://github.com/lxml/lxml/archive/refs/tags/lxml-6.2.1.tar.gz
lxml|libxml2-win-binaries-2026.11.23.tar.gz|9125c269f42cec41fd4df73e2086bbd1b40b954574d7862682391d463ba2afd6|https://github.com/lxml/libxml2-win-binaries/archive/refs/tags/2026.11.23.tar.gz
lxml|libxml2-2.14.6.tar.xz|7ce458a0affeb83f0b55f1f4f9e0e55735dbfc1a9de124ee86fb4a66b597203a|https://download.gnome.org/sources/libxml2/2.14/libxml2-2.14.6.tar.xz
lxml|libxml2-2.11.9.tar.xz|780157a1efdb57188ec474dca87acaee67a3a839c2525b2214d318228451809f|https://download.gnome.org/sources/libxml2/2.11/libxml2-2.11.9.tar.xz
lxml|libxslt-1.1.43.tar.xz|5a3d6b383ca5afc235b171118e90f5ff6aa27e9fea3303065231a6d403f0183a|https://download.gnome.org/sources/libxslt/1.1/libxslt-1.1.43.tar.xz
lxml|libxslt-1.1.45.tar.xz|9acfe68419c4d06a45c550321b3212762d92f41465062ca4ea19e632ee5d216e|https://download.gnome.org/sources/libxslt/1.1/libxslt-1.1.45.tar.xz
lxml|zlib-1.4.tar.gz|02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584|https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz
lxml|winlibs-libiconv-accac417318a.tar.gz|431cc47e65488b929bdeb3688b773209eeb9dfd39584b4eb21fb39172398b839|https://github.com/winlibs/libiconv/archive/accac417318a3eef7402685a268cab8037e62ba1.tar.gz
lxml|winlibs-libxml2-c8797dc3b796.tar.gz|e89cc6a0ce83cc94f247f5106f76fde8812dbef47142884b6b290f77b97274b6|https://github.com/winlibs/libxml2/archive/c8797dc3b7964fabdb94d0b3176afb461afbd40b.tar.gz
lxml|winlibs-libxslt-c0076eaa6e0d.tar.gz|d687aaf48527e042d942dccbc74fbcd150588522305e63d3e91785d9b6590677|https://github.com/winlibs/libxslt/archive/c0076eaa6e0d1f99e01107e8db225a308eb1e543.tar.gz
lxml|winlibs-zlib-cf7eb981cf4f.tar.gz|b8ea45d68986dcffe144024e27d19de2f00629ca17be46f059c6b741d3535d81|https://github.com/winlibs/zlib/archive/cf7eb981cf4fce56a88608c68fd3f255a2c452c9.tar.gz
curl_cffi|curl_cffi-0.17.0.tar.gz|31ee8500d06d6502ce1ec0b7ded1c5aa8e8f3401bbe37ccd78d6153d859d8f3c|https://files.pythonhosted.org/packages/96/4c/69074f9797d83a5401b3c6bc58c5de5aad6d1a085d0497b87a093a152e87/curl_cffi-0.17.0.tar.gz
curl_cffi|curl_cffi-0.17.0-repository.tar.gz|5d6afe1a77fd7377b2b69772b11358c87376150afb38d7d944d517f72fefafa1|https://github.com/lexiforest/curl_cffi/archive/refs/tags/v0.17.0.tar.gz
curl_cffi|curl-impersonate-2.3.1.tar.gz|7ba6eb87aefa6fb5c0974945e84783bf55faed0d08c70972e3f2807125264451|https://github.com/lexiforest/curl-impersonate/archive/refs/tags/v2.3.1.tar.gz
curl_cffi|brotli-1.2.1.tar.gz|98d35d11a78dc453aebb7d10c3748f3f73ff78c8267c0dc697b8631f67bf7e8f|https://github.com/google/brotli/archive/refs/tags/v1.2.1.tar.gz
curl_cffi|boringssl-156c7b75.zip|450e169b284697c6eafe523cb7679f4221fbe1a0993f773a566c33b188762844|https://github.com/google/boringssl/archive/156c7b75ae9b8c3b3f847acf264f17594c3859fb.zip
curl_cffi|nghttp2-1.63.0.tar.bz2|607b174554d22a828bc532d1d734fe0f729b5d5ed207f2f12e96a62e83f29c55|https://github.com/nghttp2/nghttp2/releases/download/v1.63.0/nghttp2-1.63.0.tar.bz2
curl_cffi|ngtcp2-1.20.0.tar.bz2|871ec97ad86803cf312901b0c393b0ee70163e25a87c9b2894d1234341ce4e97|https://github.com/ngtcp2/ngtcp2/releases/download/v1.20.0/ngtcp2-1.20.0.tar.bz2
curl_cffi|nghttp3-1.15.0.tar.bz2|c6c491a52804814098e446630e6efc459afc0d3da7952ffe6cbdc0b3f99b2b62|https://github.com/ngtcp2/nghttp3/releases/download/v1.15.0/nghttp3-1.15.0.tar.bz2
curl_cffi|zlib-1.3.1.tar.gz|9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23|https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz
curl_cffi|zstd-1.5.7.tar.gz|eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3|https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz
curl_cffi|c-ares-1.34.9.tar.gz|9364b70a12eb59a06830fb488d9357f90100dff0d98b23ea3593a183d43e6f2f|https://github.com/c-ares/c-ares/releases/download/v1.34.9/c-ares-1.34.9.tar.gz
curl_cffi|curl-8_23_0.tar.gz|d0605d5883124ef5ae64c6d2b307e1417c482b362583b57491fdf37d9a99a792|https://github.com/curl/curl/archive/curl-8_23_0.tar.gz
mpl|attohttpc-0.30.1.crate|16e2cdb6d5ed835199484bb92bb8b3edd526effe995c61732580439c1a67e2e9|https://static.crates.io/crates/attohttpc/attohttpc-0.30.1.crate
mpl|option-ext-0.2.0.crate|04744f49eae99ab78e0d5c0b603ab218f515ea8cfe5a456d7629ad883a3b6e7d|https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate
EOF
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
top=$work/$name
mkdir -p "$top"
# A transfer that stalls is dropped. A GNU file that ftp.gnu.org does not give
# is taken from a GNU mirror: the pinned hash and the signature still decide.
get() {
    curl -fsSL --connect-timeout 10 --speed-limit 1000 --speed-time 30 \
        --retry 1 --retry-all-errors -o "$1" "$2"
}
fetch() {
    get "$1" "$2" && return
    case "$2" in
    https://ftp.gnu.org/gnu/*)
        for mirror in https://mirrors.kernel.org/gnu https://ftpmirror.gnu.org/gnu; do
            get "$1" "$mirror/${2#https://ftp.gnu.org/gnu/}" && return
        done
        ;;
    esac
    die "cannot download $2"
}

fetch "$work/gnu-keyring.gpg" https://ftp.gnu.org/gnu/gnu-keyring.gpg

while IFS='|' read -r folder file hash url; do
    mkdir -p "$top/$folder"
    fetch "$top/$folder/$file" "$url"
    got=$(sum "$top/$folder/$file" | cut -d' ' -f1)
    [ "$got" = "$hash" ] || die "$file has SHA-256 $got, expected $hash"
    case "$url" in
    https://ftp.gnu.org/*)
        fetch "$top/$folder/$file.sig" "$url.sig"
        # Run inside the folder: gpg does not take Windows drive paths.
        # gpgv reads the keyring it is given, whatever gpg is set up to do.
        (cd "$work" && gpgv --keyring ./gnu-keyring.gpg \
            "$name/$folder/$file.sig" "$name/$folder/$file" 2>"$work/gpg.log") ||
            die "bad signature on $file: $(cat "$work/gpg.log")"
        echo "signature ok: $file"
        ;;
    esac
    echo "ok: $folder/$file"
done < <(sources)

cat >"$top/README.txt" <<EOF
TownCompute $version: source code of the LGPL libraries and MPL-2.0 crates in the installers

These are the unchanged upstream sources. TownCompute changes none of them.
The licence texts are installed with TownCompute, in its licenses folder.

libiconv/  GNU libiconv. 1.15: PostgreSQL on Windows. 1.18: PostgreSQL on
           macOS and the lxml Python package on Linux and macOS. 1.19: the
           lxml package on Windows.
gettext/   GNU gettext (libintl). 0.19.8: PostgreSQL on Windows (0.19.8.1 is
           its repair release). 0.25: PostgreSQL on macOS.
mpl/       The Rust crates attohttpc 0.30.1 and option-ext 0.2.0 (MPL-2.0),
           dependencies of LUCID: the files crates.io publishes, with the
           checksums of LUCID's Cargo.lock.
libidn2/   GNU libidn2 2.3.7 with the Unicode code it includes: the curl_cffi
           Python package on Linux.
lxml/      lxml 6.2.1, which carries libiconv inside: its source, its build
           scripts (lxml-6.2.1-repository.tar.gz, .github/workflows/wheels.yml;
           for Windows libxml2-win-binaries and the winlibs-* sources it builds,
           its submodules) and the libraries built into it.
curl_cffi/ curl_cffi 0.17.0, which carries libidn2 inside on Linux: its source,
           the build scripts of curl-impersonate 2.3.1 and the libraries that
           build fetches.

To rebuild a Python package with a changed library, put the changed source in
place of the archive here and follow the build scripts named above.

SHA256SUMS lists every file.
EOF

(cd "$top" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | sed 's|^\./||' |
    while read -r f; do sum "$f"; done >SHA256SUMS)

mkdir -p "$out"
tar -czf "$out/$name.tar.gz" -C "$work" "$name"
cp "$top/README.txt" "$out/README.txt"
# Its own name, so it cannot overwrite the checksum list of the installers.
(cd "$out" && sum "$name.tar.gz" README.txt >"$name.SHA256SUMS")
ls -l "$out"
