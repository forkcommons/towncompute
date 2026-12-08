#!/bin/sh
# An install and an upgrade must not wipe LUCID's node.toml. A fresh install
# gets the three lines as before; an existing file keeps every other line
# (model folders with \\?\ paths, approved model lists, peer labels, the new
# [[model_profiles]] tables) and only the runtime keys change. Missing keys are
# added before the first table header; a key inside a table is left alone.
#
#   sh deploy/tests/node-toml-keep.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../node-toml-update.sh"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/node-toml-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

failures=0

check() {
    label=$1
    expected=$2
    actual=$3
    if [ "$actual" = "$expected" ]; then
        echo "ok - $label"
    else
        echo "not ok - $label"
        echo "  expected: $expected"
        echo "  actual:   $actual"
        failures=$((failures + 1))
    fi
}

# --- Fresh install ----------------------------------------------------------
fresh=$tmp/fresh/node.toml
mkdir -p "$tmp/fresh"
tc_node_toml_update "$fresh" /opt/towncompute/lucid/runtime-cpu/llama-server abc123
check "a fresh install writes the three lines as before" \
    'schema = 1
llama_server_binary = "/opt/towncompute/lucid/runtime-cpu/llama-server"
llama_server_sha256 = "abc123"' \
    "$(cat "$fresh")"

# --- Existing file: settings survive, only the runtime keys change ----------
existing=$tmp/existing/node.toml
mkdir -p "$tmp/existing"
cat >"$existing" <<'EOF'
# Saved by the admin.
schema = 1
model_dirs = ['\\?\C:\Models', '/srv/models']
approved_provide_models = ['qwen3-8b', 'llama-3.2-3b']
approved_model_sources = ['local']
approved_local_models = ['qwen3-8b']
onboarding_completed = true
llama_server_binary = '/old/runtime/llama-server'
llama_server_sha256 = 'oldsha'

[peer_labels]
abc = "Basement PC"

[cluster]
enabled = true

[[model_profiles]]
name = "big"
ctx = 8192

[[model_profiles]]
name = "small"
ctx = 2048
EOF
cp "$existing" "$tmp/existing/before.toml"
tc_node_toml_update "$existing" /opt/towncompute/lucid/runtime-cpu/llama-server newsha

# Every old line must still be there, in order; only the two runtime values
# change. Single-quoted values must be replaced too.
expected=$tmp/existing/expected.toml
sed -e "s|^llama_server_binary = .*|llama_server_binary = \"/opt/towncompute/lucid/runtime-cpu/llama-server\"|" \
    -e 's|^llama_server_sha256 = .*|llama_server_sha256 = "newsha"|' \
    "$tmp/existing/before.toml" >"$expected"
check "an upgrade keeps every other line and replaces only the runtime keys" \
    "$(cat "$expected")" "$(cat "$existing")"

# The keys must stay top-level: both before the first table header.
first_table=$(awk '/^[[:blank:]]*\[/ { print NR; exit }' "$existing")
bin_line=$(awk '/^llama_server_binary[[:blank:]]*=/ { print NR; exit }' "$existing")
sha_line=$(awk '/^llama_server_sha256[[:blank:]]*=/ { print NR; exit }' "$existing")
if [ -n "$first_table" ] && [ "$bin_line" -lt "$first_table" ] && [ "$sha_line" -lt "$first_table" ]; then
    echo "ok - runtime keys stay above the first table header"
else
    echo "not ok - runtime keys moved below a table header (bin=$bin_line sha=$sha_line table=$first_table)"
    failures=$((failures + 1))
fi

# --- Missing runtime keys are inserted before the first table --------------
nokeys=$tmp/nokeys/node.toml
mkdir -p "$tmp/nokeys"
cat >"$nokeys" <<'EOF'
schema = 1
model_dirs = ['/srv/models']

[peer_labels]
abc = "Basement PC"
EOF
tc_node_toml_update "$nokeys" /opt/towncompute/lucid/runtime-cpu/llama-server newsha
cat >"$tmp/nokeys/expected.toml" <<'EOF'
schema = 1
model_dirs = ['/srv/models']

llama_server_binary = "/opt/towncompute/lucid/runtime-cpu/llama-server"
llama_server_sha256 = "newsha"
[peer_labels]
abc = "Basement PC"
EOF
check "missing runtime keys are added before the first table header" \
    "$(cat "$tmp/nokeys/expected.toml")" "$(cat "$nokeys")"

# --- A key inside a table is not touched ------------------------------------
intable=$tmp/intable/node.toml
mkdir -p "$tmp/intable"
cat >"$intable" <<'EOF'
schema = 1
llama_server_binary = "/top/llama-server"
llama_server_sha256 = "topsha"

[[model_profiles]]
name = "big"
llama_server_binary = "/in-table/llama-server"
EOF
tc_node_toml_update "$intable" /new/llama-server newsha
check "a llama_server_binary inside a table is left alone" \
    'llama_server_binary = "/in-table/llama-server"' \
    "$(grep '^llama_server_binary = "/in-table/llama-server"$' "$intable")"
check "the top-level llama_server_binary is still replaced" \
    '"/new/llama-server"' \
    "$(awk '/^llama_server_binary/ { print $3; exit }' "$intable")"

# --- Missing schema is added at the top ------------------------------------
noschema=$tmp/noschema/node.toml
mkdir -p "$tmp/noschema"
cat >"$noschema" <<'EOF'
llama_server_binary = "/old/llama-server"
llama_server_sha256 = "oldsha"
EOF
tc_node_toml_update "$noschema" /new/llama-server newsha
check "a missing schema is added at the top" "schema = 1" "$(head -n 1 "$noschema")"

if [ "$failures" -ne 0 ]; then
    echo "$failures failure(s)"
    exit 1
fi
echo "all node-toml tests passed"
