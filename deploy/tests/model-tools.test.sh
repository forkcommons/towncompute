#!/bin/sh
# The model listing must show what is on this computer and keep network models
# apart. Fixture: two local files (one loaded, one found on disk) and two
# network models (one reachable, one not).
#
#   sh deploy/tests/model-tools.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../model-tools.sh"

fixture=$here/models-fixture.json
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

local_names=$(tc_on_device_models_from <"$fixture" | tr '\n' ' ' | sed 's/ $//')
check "local models are the two files on this computer" \
    "local-model ollama-model" "$local_names"

network_names=$(tc_network_models_from <"$fixture" | tr '\n' ' ' | sed 's/ $//')
check "network section lists only the reachable peer model" \
    "peer-model" "$network_names"

# A computer with no files must not claim a network model as its own.
empty=$(printf '%s' '{"models":[{"name":"peer-model","source":"network","on_device":false,"available_locally":true,"can_request":true}]}' |
    tc_on_device_models_from | tr '\n' ' ' | sed 's/ $//')
check "an empty computer lists nothing local" "" "$empty"

exit "$failures"
