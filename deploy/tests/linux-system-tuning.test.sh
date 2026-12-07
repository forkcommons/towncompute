#!/bin/sh
# A TownCompute install must keep the computer awake and its clock in sync.
# Runs towncompute-configure in its dry-run mode with fake systemctl/timedatectl
# on PATH: nothing on the test machine is changed.
#
#   sh deploy/tests/linux-system-tuning.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
configure=$here/../linux/towncompute-configure.sh

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/systemd"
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

contains() {
    case "$2" in
    *"$1"*) echo present ;;
    *) echo missing ;;
    esac
}

cat >"$tmp/bin/systemctl" <<'EOF'
#!/bin/sh
last=
for arg in "$@"; do last=$arg; done
if [ "$1" = list-unit-files ]; then
    for unit in $FAKE_UNITS; do
        [ "$unit" = "$last" ] && { echo "$last"; exit 0; }
    done
fi
exit 0
EOF
chmod +x "$tmp/bin/systemctl"

cat >"$tmp/bin/timedatectl" <<'EOF'
#!/bin/sh
[ "$1" = show ] && echo no
exit 0
EOF
chmod +x "$tmp/bin/timedatectl"

PATH="$tmp/bin:$PATH"
export PATH
TOWNCOMPUTE_SYSTEMD_DIR=$tmp/systemd
export TOWNCOMPUTE_SYSTEMD_DIR

# --- systemd present, sleep targets exist, no chrony: timesyncd ---------------
FAKE_UNITS="sleep.target suspend.target hibernate.target hybrid-sleep.target"
export FAKE_UNITS
out=$(sh "$configure" --dry-run)
check "dry-run masks the sleep targets" "present" \
    "$(contains 'would run: systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target' "$out")"
check "dry-run turns on systemd-timesyncd clock sync" "present" \
    "$(contains 'would run: timedatectl set-ntp true' "$out")"
check "dry-run adds no chrony command" "missing" \
    "$(contains 'chronyd.service' "$out")"

# --- chrony installed: chrony is used instead of timedatectl -----------------
FAKE_UNITS="sleep.target chronyd.service"
export FAKE_UNITS
out=$(sh "$configure" --dry-run)
check "dry-run masks only the sleep targets that exist" "present" \
    "$(contains 'would run: systemctl mask sleep.target' "$out")"
check "dry-run leaves out a target that does not exist" "missing" \
    "$(contains 'suspend.target' "$out")"
check "dry-run turns on chrony clock sync" "present" \
    "$(contains 'would run: systemctl enable --now chronyd.service' "$out")"

# --- no systemd (container or CI): skip cleanly, change nothing --------------
TOWNCOMPUTE_SYSTEMD_DIR=$tmp/no-systemd
export TOWNCOMPUTE_SYSTEMD_DIR
out=$(sh "$configure" --dry-run)
check "no systemd means a clean skip with a message" "present" \
    "$(contains 'systemd is not running here; skipping' "$out")"
check "a clean skip plans no command" "missing" \
    "$(contains 'would run:' "$out")"

exit "$failures"
