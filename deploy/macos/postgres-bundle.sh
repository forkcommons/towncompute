#!/usr/bin/env bash
# Stage the PostgreSQL server the macOS hub ships with: EnterpriseDB's
# PostgreSQL 17.6 binaries (the same release Windows bundles), pinned by
# SHA-256 and cached. Sourced by build-pkg.sh; runs on macOS only (lipo,
# otool, install_name_tool, codesign).
#
#   postgres_prepare CACHE_DIR STAGE_DIR   # writes STAGE_DIR/postgres/{bin,lib,share}
#
# What is kept: the server and the client tools the hub uses, every shared
# library they load, the server's share data and its loadable modules. What is
# dropped: pgAdmin, Stack Builder, docs, headers, static libraries, and the
# PL/Perl, PL/Python and PL/Tcl modules (their libraries are not in the zip).
# The zip is a universal (x86_64 + arm64) build; the package is arm64 only, so
# every Mach-O is thinned to arm64. The binaries load their libraries through
# @loader_path/../lib; the library ids, which name /Library/PostgreSQL/17, are
# rewritten to @loader_path so nothing in the payload names an absolute path.
# Everything is ad-hoc signed here so the unsigned package still runs in CI;
# the signing workflow replaces those signatures with the Developer ID one.

PG_VERSION_PINNED=17.6-1
PG_ZIP_NAME=postgresql-17.6-1-osx-binaries.zip
PG_ZIP_URL=https://get.enterprisedb.com/postgresql/$PG_ZIP_NAME
PG_ZIP_SHA256=5afb85f5d764176bb00a527cfc5dd9127b9f8efaa33f5a9afbedbf6ceb985fcc
# Size of the pinned zip: 358923135 bytes (the SHA-256 is the check).
PG_BIN_KEEP="postgres initdb pg_ctl pg_isready psql pg_dump pg_dumpall pg_restore createdb dropdb dropuser pg_controldata"

_pg_die() { echo "postgres-bundle: $*" >&2; return 1; }

_pg_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

_pg_is_macho() {
    case $(od -An -tx1 -N4 -v "$1" 2>/dev/null | tr -d '[:space:]') in
    feedface | cefaedfe | feedfacf | cffaedfe | cafebabe | bebafeca | cafebabf | bfbafeca) return 0 ;;
    *) return 1 ;;
    esac
}

postgres_prepare() {
    local cache=$1 stage=$2 zip have tmp f dep name
    zip=$cache/$PG_ZIP_NAME
    mkdir -p "$cache" "$stage" || return 1
    if [ -f "$zip" ]; then
        have=$(_pg_sha256 "$zip") || return 1
        [ "$have" = "$PG_ZIP_SHA256" ] ||
            { _pg_die "cached $zip has sha256 $have, expected $PG_ZIP_SHA256; remove it to download the pinned file"; return 1; }
    else
        echo "downloading $PG_ZIP_URL" >&2
        curl -fsSL --retry 3 --retry-delay 2 -o "$zip.part" "$PG_ZIP_URL" || return 1
        have=$(_pg_sha256 "$zip.part") || return 1
        if [ "$have" != "$PG_ZIP_SHA256" ]; then
            rm -f "$zip.part"
            _pg_die "SHA-256 mismatch for $PG_ZIP_NAME: got $have, expected $PG_ZIP_SHA256"
            return 1
        fi
        mv -f "$zip.part" "$zip" || return 1
    fi

    tmp=$(mktemp -d "${TMPDIR:-/tmp}/towncompute-pg.XXXXXX") || return 1
    # Only the server directories; pgAdmin and Stack Builder are never extracted.
    unzip -q "$zip" 'pgsql/bin/*' 'pgsql/lib/*' 'pgsql/share/*' -d "$tmp" ||
        { rm -rf "$tmp"; _pg_die "unzip failed"; return 1; }
    rm -rf "$stage/postgres"
    mkdir -p "$stage/postgres/bin" || return 1
    for name in $PG_BIN_KEEP; do
        [ -f "$tmp/pgsql/bin/$name" ] || { rm -rf "$tmp"; _pg_die "the zip has no bin/$name"; return 1; }
        cp -a "$tmp/pgsql/bin/$name" "$stage/postgres/bin/$name"
    done
    cp -a "$tmp/pgsql/lib" "$stage/postgres/lib"
    cp -a "$tmp/pgsql/share" "$stage/postgres/share"
    rm -rf "$tmp"

    # Not needed to run the server.
    find "$stage/postgres/lib" \( -name '*.a' -o -name pkgconfig \) -prune -exec rm -rf {} + 2>/dev/null || true
    rm -rf "$stage/postgres/share/man" "$stage/postgres/share/doc" "$stage/postgres/lib/postgresql/pgxs"
    find "$stage/postgres" \( -iname '*plperl*' -o -iname '*plpython*' -o -iname '*pltcl*' \
        -o -iname 'llvmjit*' \) -exec rm -rf {} + 2>/dev/null || true
    # PL/Perl and PL/Python transform modules are named after their language.
    find "$stage/postgres" \( -iname '*_plperl*' -o -iname '*_plpython*' \) -exec rm -rf {} + 2>/dev/null || true

    # Thin to arm64, fix library ids, then check nothing names an absolute path.
    while IFS= read -r f; do
        _pg_is_macho "$f" || continue
        if lipo -archs "$f" 2>/dev/null | grep -q ' '; then
            lipo -thin arm64 "$f" -output "$f.thin" || { _pg_die "no arm64 slice in $f"; return 1; }
            cat "$f.thin" >"$f" && rm -f "$f.thin"
        fi
        [ "$(lipo -archs "$f")" = arm64 ] || { _pg_die "$f is not arm64"; return 1; }
        case $f in
        */lib/postgresql/*) ;; # loadable modules: nothing loads them by id
        */lib/*.dylib)
            install_name_tool -id "@loader_path/$(basename "$f")" "$f" || return 1
            ;;
        esac
    done < <(find "$stage/postgres" -type f)

    while IFS= read -r f; do
        _pg_is_macho "$f" || continue
        own_id=$(otool -D "$f" 2>/dev/null | sed -n 2p)
        while IFS= read -r dep; do
            case $dep in
            "$own_id") ;; # a library's own id is not a dependency
            /usr/lib/* | /System/Library/*) ;;
            @loader_path/*)
                [ -e "$(dirname "$f")/${dep#@loader_path/}" ] ||
                    { _pg_die "$f loads $dep, which is not in the bundle"; return 1; }
                ;;
            *) _pg_die "$f depends on $dep (not relocatable)"; return 1 ;;
            esac
        done < <(otool -L "$f" | sed 1d | awk '{ print $1 }')
        codesign --force --sign - "$f" >/dev/null 2>&1 || { _pg_die "ad-hoc codesign failed: $f"; return 1; }
    done < <(find "$stage/postgres" -type f)

    for name in $PG_BIN_KEEP; do
        [ -x "$stage/postgres/bin/$name" ] || chmod 0755 "$stage/postgres/bin/$name"
    done
    [ -d "$stage/postgres/share/postgresql/extension" ] || [ -d "$stage/postgres/share/extension" ] ||
        { _pg_die "the staged share directory has no extension folder"; return 1; }
    echo "postgres-bundle: PostgreSQL $PG_VERSION_PINNED staged (arm64) in $stage/postgres" >&2
}
