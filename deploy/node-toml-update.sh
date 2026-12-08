#!/bin/sh
# Update the llama.cpp runtime keys in LUCID's node.toml without discarding the
# settings LUCID and the admin saved there: model_dirs, approved model lists,
# peer_labels, cluster_* settings, onboarding_completed and [[model_profiles]].
#
# Sourced by the Linux and macOS configure scripts. Usage:
#
#   tc_node_toml_update <path> <binary> <sha256> [owner[:group]]
#
# A missing file is created with schema, binary and sha (a fresh install). An
# existing file keeps every other line byte-for-byte; only the top-level
# llama_server_binary and llama_server_sha256 values change. A missing key is
# added before the first table header (in TOML a key after a table header
# belongs to that table); a missing schema is added at the top. A key with the
# same name inside a table is left alone.
#
# POSIX sh only: this runs under macOS /bin/sh with BSD sed/awk. No sed -i.

tc_node_toml_update() {
    _nt_path=$1
    _nt_binary=$2
    _nt_sha=$3
    _nt_owner=${4:-}

    _nt_binline="llama_server_binary = \"$_nt_binary\""
    _nt_shaline="llama_server_sha256 = \"$_nt_sha\""

    _nt_dir=${_nt_path%/*}
    if [ "$_nt_dir" = "$_nt_path" ]; then
        _nt_dir=.
    fi

    # Write in the same folder, then replace, so a reader never sees a partial
    # file and the existing inode is swapped atomically.
    _nt_tmp=$(mktemp "$_nt_dir/.node.toml.XXXXXX")

    if [ ! -f "$_nt_path" ]; then
        printf 'schema = 1\n%s\n%s\n' "$_nt_binline" "$_nt_shaline" >"$_nt_tmp"
    else
        # Which top-level keys already exist? Stop at the first table header: a
        # key with the same name inside a table belongs to that table.
        _nt_flags=$(awk '
            /^[[:blank:]]*\[/ { exit }
            /^[[:blank:]]*schema[[:blank:]]*=/ { s = 1 }
            /^[[:blank:]]*llama_server_binary[[:blank:]]*=/ { b = 1 }
            /^[[:blank:]]*llama_server_sha256[[:blank:]]*=/ { h = 1 }
            END { printf "%d %d %d", s + 0, b + 0, h + 0 }
        ' "$_nt_path")
        _nt_schema=0
        _nt_hasbin=0
        _nt_hassha=0
        read -r _nt_schema _nt_hasbin _nt_hassha <<EOF
$_nt_flags
EOF

        awk -v bin="$_nt_binline" -v sha="$_nt_shaline" \
            -v addschema=$((1 - _nt_schema)) \
            -v addbin=$((1 - _nt_hasbin)) \
            -v addsha=$((1 - _nt_hassha)) '
            BEGIN { if (addschema) print "schema = 1" }
            {
                if (!table && $0 ~ /^[[:blank:]]*\[/) {
                    if (addbin) print bin
                    if (addsha) print sha
                    table = 1
                    print
                    next
                }
                if (!table && $0 ~ /^[[:blank:]]*llama_server_binary[[:blank:]]*=/) {
                    print bin
                    next
                }
                if (!table && $0 ~ /^[[:blank:]]*llama_server_sha256[[:blank:]]*=/) {
                    print sha
                    next
                }
                print
            }
            END {
                if (!table) {
                    if (addbin) print bin
                    if (addsha) print sha
                }
            }
        ' "$_nt_path" >"$_nt_tmp"
    fi

    if [ -n "$_nt_owner" ]; then
        chown "$_nt_owner" "$_nt_tmp"
    fi
    chmod 0640 "$_nt_tmp"
    mv -f "$_nt_tmp" "$_nt_path"
}
