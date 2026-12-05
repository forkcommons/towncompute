#!/bin/sh
# Hardware check for the installer (plan step 5).
#
# Looks at memory, free disk, the OS and the graphics devices llama.cpp can
# see, prints plain advice, and saves the same facts to
# <data dir>/hardware-check.json for the dashboard's "Your computers" page.
#
# It never blocks an install and never changes anything on the computer.

set -eu

DATA_DIR=
MODELS_LOCK=
LLAMA_SERVER=

while [ $# -gt 0 ]; do
    case "$1" in
    --data-dir) DATA_DIR=${2:?--data-dir needs a folder}; shift 2 ;;
    --models-lock) MODELS_LOCK=${2:?--models-lock needs a file}; shift 2 ;;
    --llama-server) LLAMA_SERVER=${2:?--llama-server needs a file}; shift 2 ;;
    -h | --help)
        sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    *) echo "hardware-check: unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -n "$DATA_DIR" ] || { echo "hardware-check: --data-dir is required" >&2; exit 2; }
mkdir -p "$DATA_DIR"

# A JSON string body: backslash and quote are escaped, a newline becomes the
# two characters \n, and every other control character (CR, tab, 0x00-0x1F)
# becomes a space. POSIX awk only, so stock Ubuntu and macOS (BSD awk) agree.
json_escape() {
    printf '%s' "$1" | awk '
        BEGIN { ORS = "" }
        {
            if (NR > 1) printf "%s", "\\n"
            line = $0
            for (i = 1; i <= length(line); i++) {
                c = substr(line, i, 1)
                if (c == "\\") printf "%s", "\\\\"
                else if (c == "\"") printf "%s", "\\\""
                else if (c ~ /[[:cntrl:]]/) printf "%s", " "
                else printf "%s", c
            }
        }'
}

# A plain JSON number even when detection failed and the value is empty.
json_number() {
    n=$(printf '%s' "${1:-0}" | tr -cd '0-9')
    printf '%s' "${n:-0}"
}

# --- Facts ------------------------------------------------------------------
TOTAL_MEMORY=0
if command -v sysctl >/dev/null 2>&1; then
    TOTAL_MEMORY=$(sysctl -n hw.memsize 2>/dev/null || echo 0)
fi
FREE_DISK=$(df -Pk "$DATA_DIR" 2>/dev/null | awk 'NR == 2 { print $4 * 1024 }')
# Keep both numbers plain integers: a failed detection must still be valid JSON.
TOTAL_MEMORY=$(json_number "$TOTAL_MEMORY")
FREE_DISK=$(json_number "$FREE_DISK")

OS_NAME="macOS"
if command -v sw_vers >/dev/null 2>&1; then
    OS_NAME=$(printf '%s %s' "$(sw_vers -productName)" "$(sw_vers -productVersion)")
fi

GRAPHICS_TEXT="llama-server was not found, so the graphics card could not be checked."
DEVICES=
GRAPHICS_MEMORY=0
GRAPHICS_NAME=
if [ -n "$LLAMA_SERVER" ] && [ -x "$LLAMA_SERVER" ]; then
    if command -v timeout >/dev/null 2>&1; then
        GRAPHICS_TEXT=$(timeout 20 "$LLAMA_SERVER" --list-devices 2>&1 || true)
    else
        GRAPHICS_TEXT=$("$LLAMA_SERVER" --list-devices 2>&1 || true)
    fi
    # llama.cpp b12651 and later list one line per device, for every backend:
    # "  Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)".
    # A CPU math library is not a graphics card: skip BLAS/CPU backends and
    # devices that report 0 MiB (e.g. "  BLAS: Accelerate (0 MiB, 0 MiB free)").
    # Output: kind <TAB> total MiB <TAB> description (N = the new form, O = old).
    DEVICE_LINES=$(printf '%s\n' "$GRAPHICS_TEXT" | tr -d '\r' | awk '
        {
            line = $0
            if (line ~ /^[ \t]*[A-Za-z][A-Za-z0-9]*:[ \t]*.+\([0-9]+ MiB, [0-9]+ MiB free\)[ \t]*$/) {
                backend = line
                sub(/^[ \t]*/, "", backend)
                sub(/:.*$/, "", backend)
                sub(/[0-9]+$/, "", backend)
                backend = toupper(backend)
                mem = line
                sub(/.*\(/, "", mem)
                sub(/ MiB,.*/, "", mem)
                if (backend == "BLAS" || backend == "CPU" || mem + 0 == 0) next
                desc = line
                sub(/^[ \t]*[A-Za-z][A-Za-z0-9]*:[ \t]*/, "", desc)
                sub(/[ \t]*\([0-9]+ MiB, [0-9]+ MiB free\)[ \t]*$/, "", desc)
                print "N\t" mem "\t" desc
                next
            }
            clean = line
            sub(/^[ \t]+/, "", clean)
            sub(/[ \t]+$/, "", clean)
            if (clean ~ /^[Dd]evice[ \t]+[0-9]+[ \t]*:/ || clean ~ /^ggml_[a-z0-9_]+:[ \t]*[0-9]+[ \t]*=/) {
                print "O\t0\t" clean
            }
        }')
    while IFS='	' read -r kind mib desc; do
        [ -n "${desc:-}" ] || continue
        if [ -n "$DEVICES" ]; then
            DEVICES="$DEVICES
$desc"
        else
            DEVICES=$desc
        fi
        if [ "$kind" = N ]; then
            bytes=$((mib * 1048576))
            if [ "$bytes" -gt "$GRAPHICS_MEMORY" ]; then
                GRAPHICS_MEMORY=$bytes
                GRAPHICS_NAME=$desc
            fi
        elif [ -z "$GRAPHICS_NAME" ]; then
            GRAPHICS_NAME=$desc
        fi
    done <<EOF
$DEVICE_LINES
EOF
fi
DEVICE_COUNT=$(printf '%s\n' "$DEVICES" | grep -c . || true)
# A driver may print a graphics name without a line the parser recognises.
GPU_HINT=0
if [ "$DEVICE_COUNT" -eq 0 ] \
    && printf '%s' "$GRAPHICS_TEXT" | grep -qiE 'vulkan|metal|cuda|opencl' \
    && ! printf '%s' "$GRAPHICS_TEXT" | grep -qiE 'no devices|no compatible'; then
    GPU_HINT=1
fi
GPU_PRESENT=$((DEVICE_COUNT + GPU_HINT))

# --- Models from models.lock -------------------------------------------------
MODELS_FILE=$(mktemp)
trap 'rm -f "$MODELS_FILE"' EXIT
if [ -n "$MODELS_LOCK" ] && [ -r "$MODELS_LOCK" ]; then
    awk '
        /^[[:space:]]*name[[:space:]]*=/ { n = $0; sub(/^[^"]*"/, "", n); sub(/".*$/, "", n); name = n }
        /^[[:space:]]*label[[:space:]]*=/ { l = $0; sub(/^[^"]*"/, "", l); sub(/".*$/, "", l); label = l }
        /^[[:space:]]*size_bytes[[:space:]]*=/ { s = $0; sub(/^[^=]*=[[:space:]]*/, "", s); gsub(/[^0-9]/, "", s); if (s != "") print name "\t" label "\t" s }
    ' "$MODELS_LOCK" >"$MODELS_FILE"
fi

# --- Advice ------------------------------------------------------------------
ADVICE_FILE=$(mktemp)
trap 'rm -f "$MODELS_FILE" "$ADVICE_FILE"' EXIT

if [ "$TOTAL_MEMORY" -gt 0 ] && [ "$TOTAL_MEMORY" -le 8589934592 ]; then
    echo '8 GB of memory or less: only small AI models will run well.' >>"$ADVICE_FILE"
fi
if [ "$DEVICE_COUNT" -eq 0 ]; then
    echo 'No graphics card found: answers will be slow.' >>"$ADVICE_FILE"
elif [ "$GRAPHICS_MEMORY" -gt 0 ]; then
    gpu_gb=$(awk -v b="$GRAPHICS_MEMORY" 'BEGIN { printf "%.1f", b / 1073741824 }')
    echo "Graphics card found: $GRAPHICS_NAME ($gpu_gb GB)." >>"$ADVICE_FILE"
else
    echo "Graphics card found: $GRAPHICS_NAME." >>"$ADVICE_FILE"
fi
if [ "$FREE_DISK" -gt 0 ] && [ "$FREE_DISK" -lt 21474836480 ]; then
    echo 'Less than 20 GB free disk: there is no room for most models.' >>"$ADVICE_FILE"
fi

FITS_TEXT=
FITS_JSON=
while IFS='	' read -r name label size; do
    [ -n "${size:-}" ] || continue
    if awk -v s="$size" -v ram="$TOTAL_MEMORY" -v free="$FREE_DISK" \
        'BEGIN { exit !(ram > 0 && free > 0 && s * 1.3 <= ram && s * 1.2 <= free) }'; then
        gb=$(awk -v s="$size" 'BEGIN { printf "%.1f", s / 1073741824 }')
        [ -n "$FITS_TEXT" ] && FITS_TEXT="$FITS_TEXT, "
        FITS_TEXT="$FITS_TEXT$label ($gb GB)"
        [ -n "$FITS_JSON" ] && FITS_JSON="$FITS_JSON, "
        FITS_JSON="$FITS_JSON{\"name\":\"$(json_escape "$name")\",\"label\":\"$(json_escape "$label")\",\"size_bytes\":$(json_number "$size")}"
    fi
done <"$MODELS_FILE"
if [ -n "$FITS_TEXT" ]; then
    echo "This computer fits: $FITS_TEXT." >>"$ADVICE_FILE"
elif [ -s "$MODELS_FILE" ]; then
    echo 'This computer fits none of the starter models; it is best as a helper.' >>"$ADVICE_FILE"
fi

if [ "$TOTAL_MEMORY" -ge 17179869184 ] && [ "$GPU_PRESENT" -gt 0 ]; then
    ROLE='Good main hub'
else
    ROLE='Good helper'
fi

# --- JSON --------------------------------------------------------------------
ADVICE_JSON=
while IFS= read -r line; do
    [ -n "$line" ] || continue
    [ -n "$ADVICE_JSON" ] && ADVICE_JSON="$ADVICE_JSON, "
    ADVICE_JSON="$ADVICE_JSON\"$(json_escape "$line")\""
done <"$ADVICE_FILE"

DEVICES_JSON=
while IFS= read -r line; do
    [ -n "$line" ] || continue
    [ -n "$DEVICES_JSON" ] && DEVICES_JSON="$DEVICES_JSON, "
    DEVICES_JSON="$DEVICES_JSON\"$(json_escape "$line")\""
done <<EOF
$DEVICES
EOF

MODELS_JSON=
while IFS='	' read -r name label size; do
    [ -n "${size:-}" ] || continue
    [ -n "$MODELS_JSON" ] && MODELS_JSON="$MODELS_JSON, "
    MODELS_JSON="$MODELS_JSON{\"name\":\"$(json_escape "$name")\",\"label\":\"$(json_escape "$label")\",\"size_bytes\":$(json_number "$size")}"
done <"$MODELS_FILE"

GENERATED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
JSON_PATH="$DATA_DIR/hardware-check.json"
cat >"$JSON_PATH" <<EOF
{
  "generated_at": "$GENERATED_AT",
  "os": "$(json_escape "$OS_NAME")",
  "data_dir": "$(json_escape "$DATA_DIR")",
  "total_memory_bytes": $(json_number "$TOTAL_MEMORY"),
  "free_disk_bytes": $(json_number "$FREE_DISK"),
  "graphics_devices": [$DEVICES_JSON],
  "graphics_memory_bytes": $(json_number "$GRAPHICS_MEMORY"),
  "graphics_text": "$(json_escape "$GRAPHICS_TEXT")",
  "advice": [$ADVICE_JSON],
  "role": "$(json_escape "$ROLE")",
  "fits_models": [$FITS_JSON],
  "models": [$MODELS_JSON]
}
EOF

printf 'Hardware check: memory %.1f GB, free disk %.1f GB, %s\n' \
    "$(awk -v b="${TOTAL_MEMORY:-0}" 'BEGIN { print b / 1073741824 }')" \
    "$(awk -v b="${FREE_DISK:-0}" 'BEGIN { print b / 1073741824 }')" \
    "$OS_NAME"
while IFS= read -r line; do
    [ -n "$line" ] && printf 'Hardware check: %s\n' "$line"
done <"$ADVICE_FILE"
printf 'Hardware check: suggested role: %s\n' "$ROLE"
printf 'Hardware check: saved to %s\n' "$JSON_PATH"
