#!/bin/sh
# The model listing must show what is on this computer and keep network models
# apart. Fixture: three local files (one loaded, one found on disk, one too big
# to run here) and two network models (one reachable, one not).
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
check "local models are the files on this computer" \
    "local-model ollama-model big-model" "$local_names"

network_names=$(tc_network_models_from <"$fixture" | tr '\n' ' ' | sed 's/ $//')
check "network section lists only the reachable peer model" \
    "peer-model" "$network_names"

# A computer with no files must not claim a network model as its own.
empty=$(printf '%s' '{"models":[{"name":"peer-model","source":"network","on_device":false,"available_locally":true,"can_request":true}]}' |
    tc_on_device_models_from | tr '\n' ' ' | sed 's/ $//')
check "an empty computer lists nothing local" "" "$empty"

# --- What `offer` may offer -------------------------------------------------
# The on-device files that fit are offered; a network model is never offered
# even when LUCID marks it available, and a model too big for this computer is
# reported instead of offered.
offerable=$(tc_offerable_models_from <"$fixture" 2>/dev/null | tr '\n' ' ' | sed 's/ $//')
check "offer lists only models on this computer that fit" \
    "local-model ollama-model" "$offerable"

not_offered=$(tc_offerable_models_from <"$fixture" 2>&1 >/dev/null)
check "a model too big for this computer is reported, not offered" \
    "Not offered: big-model is larger than this computer can run." "$not_offered"

network_offered=$(printf '%s' '{"models":[{"name":"peer-model","source":"network","on_device":false,"available_locally":true,"fits_local":true,"can_request":true}]}' |
    tc_offerable_models_from | tr '\n' ' ' | sed 's/ $//')
check "a network model is never offered" "" "$network_offered"

# When the circle pools memory, a model that fits the pool can be offered.
pool_offered=$(printf '%s' '{"pool":{"cluster_enabled":true},"models":[{"name":"big-model","source":"local","on_device":true,"available_locally":true,"fits_local":false,"fits_pool":true}]}' |
    tc_offerable_models_from | tr '\n' ' ' | sed 's/ $//')
check "a model that fits the cluster pool is offered" "big-model" "$pool_offered"

pool_not_offered=$(printf '%s' '{"pool":{"cluster_enabled":true},"models":[{"name":"huge-model","source":"local","on_device":true,"available_locally":true,"fits_local":false,"fits_pool":false}]}' |
    tc_offerable_models_from 2>&1 >/dev/null)
check "a model that fits neither this computer nor the pool is reported" \
    "Not offered: huge-model is larger than this computer can run." "$pool_not_offered"

exit "$failures"
