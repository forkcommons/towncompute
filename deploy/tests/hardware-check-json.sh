#!/bin/sh
# The hardware check must save valid JSON even when llama-server prints
# several lines with quotes, backslashes, tabs and a carriage return.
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

check_script linux "$root/deploy/linux/hardware-check.sh"
check_script macos "$root/deploy/macos/hardware-check.sh"

exit "$failures"
