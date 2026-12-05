#!/bin/sh
# The hardware check must save valid JSON even when llama-server prints
# several lines with quotes, backslashes, tabs and a carriage return, and it
# must find the graphics cards listed by current llama.cpp.
#
#   sh deploy/tests/hardware-check-json.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$here/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0

cat >"$tmp/llama-server" <<'EOF'
#!/bin/sh
printf '%s\n' 'ggml_vulkan: 0 = Fake GPU (Vulkan)'
printf '%s\t%s\r\n' 'Device 0: "Fake GPU" back\slash' 'tabbed'
printf '%s\n' 'second line with "quotes" and a \ backslash'
EOF
chmod +x "$tmp/llama-server"

cat >"$tmp/models.lock" <<'EOF'
[[models]]
name = "fake-model"
label = "Fake \"Model\" \ one"
size_bytes = 4294967296
EOF

check_script() {
    label=$1
    script=$2
    data=$tmp/data-$label
    mkdir -p "$data"
    if ! sh "$script" --data-dir "$data" --models-lock "$tmp/models.lock" \
        --llama-server "$tmp/llama-server" >"$tmp/$label.out" 2>&1; then
        echo "not ok - $label: hardware-check.sh exited nonzero"
        sed 's/^/  /' "$tmp/$label.out"
        failures=$((failures + 1))
        return
    fi
    if python3 - "$data/hardware-check.json" "$label" <<'PY'
import json
import sys

path, label = sys.argv[1], sys.argv[2]
try:
    with open(path, encoding="utf-8") as f:
        d = json.load(f)
except Exception as e:  # noqa: BLE001 - the message is the report
    print(f"  {label}: invalid JSON: {e}")
    sys.exit(1)

problems = []
if d.get("role") not in ("Good main hub", "Good helper"):
    problems.append(f"role={d.get('role')!r}")
if not isinstance(d.get("total_memory_bytes"), int):
    problems.append(f"total_memory_bytes={d.get('total_memory_bytes')!r}")
if not isinstance(d.get("free_disk_bytes"), int):
    problems.append(f"free_disk_bytes={d.get('free_disk_bytes')!r}")

text = d.get("graphics_text")
if not isinstance(text, str):
    problems.append(f"graphics_text is {type(text).__name__}")
else:
    if "\r" in text:
        problems.append("graphics_text still holds a carriage return")
    if "\n" not in text:
        problems.append("graphics_text lost its line breaks")
    if "back\\slash" not in text:
        problems.append("graphics_text lost the backslash")
    if '"quotes"' not in text:
        problems.append("graphics_text lost the quotes")
    if "tabbed" not in text:
        problems.append("the tabbed line was not kept")

if not isinstance(d.get("graphics_devices"), list):
    problems.append("graphics_devices is not a list")

models = d.get("models")
if not isinstance(models, list) or not models:
    problems.append(f"models={models!r}")
else:
    for m in models:
        if not isinstance(m.get("size_bytes"), int):
            problems.append(f"model size_bytes={m.get('size_bytes')!r}")

if problems:
    print(f"  {label}: " + "; ".join(problems))
    sys.exit(1)
PY
    then
        echo "ok - $label: valid JSON with multi-line graphics text"
    else
        echo "not ok - $label: JSON checks failed"
        failures=$((failures + 1))
    fi
}

# One device line per case. The JSON must name the devices, record the
# largest device's total memory and say the right thing in the advice.
check_case() {
    label=$1
    script=$2
    server=$3
    want_devices=$4
    want_memory=$5
    want_advice=$6
    shift 6
    data=$tmp/data-$label
    mkdir -p "$data"
    if ! sh "$script" --data-dir "$data" --models-lock "$tmp/models.lock" \
        --llama-server "$server" >"$tmp/$label.out" 2>&1; then
        echo "not ok - $label: hardware-check.sh exited nonzero"
        sed 's/^/  /' "$tmp/$label.out"
        failures=$((failures + 1))
        return
    fi
    if python3 - "$data/hardware-check.json" "$label" "$want_devices" \
        "$want_memory" "$want_advice" <<'PY'
import json
import sys

path, label, want_devices, want_memory, want_advice = sys.argv[1:6]
try:
    with open(path, encoding="utf-8") as f:
        d = json.load(f)
except Exception as e:  # noqa: BLE001 - the message is the report
    print(f"  {label}: invalid JSON: {e}")
    sys.exit(1)

problems = []
devices = d.get("graphics_devices")
expected = [name for name in want_devices.split("|") if name]
if devices != expected:
    problems.append(f"graphics_devices={devices!r}, want {expected!r}")

memory = d.get("graphics_memory_bytes")
if not isinstance(memory, int) or isinstance(memory, bool):
    problems.append(f"graphics_memory_bytes={memory!r} is not a JSON number")
elif memory != int(want_memory):
    problems.append(f"graphics_memory_bytes={memory}, want {want_memory}")

advice = d.get("advice") or []
if want_advice.startswith("No graphics card"):
    if want_advice not in advice:
        problems.append(f"advice={advice!r} has no {want_advice!r}")
elif want_advice not in advice:
    problems.append(f"advice={advice!r} has no {want_advice!r}")
if any(line.startswith("No graphics card found") for line in advice) and expected:
    problems.append("advice still says no graphics card was found")

memory_bytes = d.get("total_memory_bytes") or 0
want_role = (
    "Good main hub"
    if isinstance(memory_bytes, int) and memory_bytes >= 17179869184 and expected
    else "Good helper"
)
if d.get("role") != want_role:
    problems.append(f"role={d.get('role')!r}, want {want_role!r}")

if problems:
    print(f"  {label}: " + "; ".join(problems))
    sys.exit(1)
PY
    then
        echo "ok - $label: devices, memory, advice and role"
    else
        echo "not ok - $label: hardware check facts are wrong"
        failures=$((failures + 1))
    fi
}

cat >"$tmp/rtx5070ti" <<'EOF'
#!/bin/sh
printf 'Available devices:\r\n  Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)\r\n'
EOF
cat >"$tmp/two-devices" <<'EOF'
#!/bin/sh
printf '%s\n' 'Available devices:'
printf '  Vulkan0: AMD Radeon 8060S Graphics (24576 MiB, 20000 MiB free)\n'
printf '  Vulkan1: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)\n'
EOF
cat >"$tmp/mtl0" <<'EOF'
#!/bin/sh
printf '%s\n' 'Available devices:'
printf '  MTL0: Apple M4 (10922 MiB, 10922 MiB free)\n'
EOF
cat >"$tmp/no-device" <<'EOF'
#!/bin/sh
printf 'Available devices:\r\n'
EOF
# The real Mac mini M4 output: a Metal GPU and the Accelerate CPU math library.
cat >"$tmp/m4-blas" <<'EOF'
#!/bin/sh
printf '%s\n' 'Available devices:'
printf '  MTL0: Apple M4 (12124 MiB, 12123 MiB free)\n'
printf '  BLAS: Accelerate (0 MiB, 0 MiB free)\n'
EOF
# A computer with no graphics card at all: only the CPU math library.
cat >"$tmp/blas-only" <<'EOF'
#!/bin/sh
printf '%s\n' 'Available devices:'
printf '  BLAS: Accelerate (0 MiB, 0 MiB free)\n'
EOF
# The device name itself has parentheses (AMD RADV).
cat >"$tmp/radeon780m" <<'EOF'
#!/bin/sh
printf '%s\n' 'Available devices:'
printf '  Vulkan0: AMD Radeon 780M Graphics (RADV PHOENIX) (17999 MiB, 17662 MiB free)\n'
EOF
chmod +x "$tmp/rtx5070ti" "$tmp/two-devices" "$tmp/mtl0" "$tmp/no-device" \
    "$tmp/m4-blas" "$tmp/blas-only" "$tmp/radeon780m"

rtx_memory=$((15995 * 1048576))
two_memory=$((24576 * 1048576))
mtl_memory=$((10922 * 1048576))
m4_memory=$((12124 * 1048576))
radeon780m_memory=$((17999 * 1048576))

check_script linux "$root/deploy/linux/hardware-check.sh"
check_script macos "$root/deploy/macos/hardware-check.sh"

for script_name in linux macos; do
    script=$root/deploy/$script_name/hardware-check.sh
    check_case "$script_name-rtx5070ti" "$script" "$tmp/rtx5070ti" \
        'NVIDIA GeForce RTX 5070 Ti' "$rtx_memory" \
        'Graphics card found: NVIDIA GeForce RTX 5070 Ti (15.6 GB).'
    check_case "$script_name-two-devices" "$script" "$tmp/two-devices" \
        'AMD Radeon 8060S Graphics|NVIDIA GeForce RTX 5070 Ti' "$two_memory" \
        'Graphics card found: AMD Radeon 8060S Graphics (24.0 GB).'
    check_case "$script_name-mtl0" "$script" "$tmp/mtl0" \
        'Apple M4' "$mtl_memory" \
        'Graphics card found: Apple M4 (10.7 GB).'
    check_case "$script_name-no-device" "$script" "$tmp/no-device" \
        '' 0 'No graphics card found: answers will be slow.'
    # BLAS is a CPU math library, not a graphics card.
    check_case "$script_name-m4-blas" "$script" "$tmp/m4-blas" \
        'Apple M4' "$m4_memory" \
        'Graphics card found: Apple M4 (11.8 GB).'
    check_case "$script_name-blas-only" "$script" "$tmp/blas-only" \
        '' 0 'No graphics card found: answers will be slow.'
    check_case "$script_name-radeon780m" "$script" "$tmp/radeon780m" \
        'AMD Radeon 780M Graphics (RADV PHOENIX)' "$radeon780m_memory" \
        'Graphics card found: AMD Radeon 780M Graphics (RADV PHOENIX) (17.6 GB).'
done

exit "$failures"
