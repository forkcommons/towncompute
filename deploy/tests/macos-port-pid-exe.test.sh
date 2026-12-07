#!/bin/sh
# A saved LUCID or dashboard port must stay chosen when the program holding it
# is this install's own process. On macOS the program is a launchd job started
# through /bin/sh; `lsof -p PID` lists its cwd ("/") first, so the old code took
# "/" for the executable and treated the port as taken by another program.
#
# This extracts the port-selection functions from towncompute-configure and
# runs them with an lsof stub that answers like macOS: the plain `-p PID -Fn`
# form lists the cwd first, `-a -p PID -d txt -Fn` names the executable.
#
#   sh deploy/tests/macos-port-pid-exe.test.sh

set -eu

here=$(cd -- "$(dirname -- "$0")" && pwd)
configure=$here/../macos/towncompute-configure.sh
INSTALL_DIR=/usr/local/towncompute

tmp=$(mktemp -d)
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

logic=$(sed -n '/^# --- port selection (deploy\/tests\/macos-port-pid-exe.test.sh runs this) ---$/,/^# --- end port selection ---$/p' "$configure")
if [ -z "$logic" ]; then
    echo "not ok - port selection block found in towncompute-configure.sh"
    exit 1
fi

# --- lsof stub -------------------------------------------------------------
stub=$tmp/bin
mkdir -p "$stub"
cat >"$stub/lsof" <<'STUB'
#!/bin/sh
# listeners: "port pid" per line. state: exe_<pid>=path, cwd_<pid>=path.
dir=$STUB_DIR
port=
pid=
txt=0
want_t=0
prev=
for a in "$@"; do
    [ "$prev" = -p ] && pid=$a
    case "$a" in
    -iTCP:*) port=${a#-iTCP:} ;;
    -t) want_t=1 ;;
    esac
    prev=$a
done
case " $* " in
*" -d txt "*) txt=1 ;;
esac

state() { sed -n "s/^$1=//p" "$dir/state" 2>/dev/null | head -n 1; }

if [ "$txt" = 1 ] && [ -n "$pid" ]; then
    echo "p$pid"
    echo "n$(state "exe_$pid")"
    exit 0
fi
if [ "$want_t" = 1 ] && [ -n "$port" ]; then
    awk -v p="$port" '$1 == p { print $2; exit }' "$dir/listeners" 2>/dev/null
    exit 0
fi
if [ -n "$pid" ]; then
    # macOS order: the cwd comes first, then the text file.
    echo "p$pid"
    echo "fcwd"
    echo "n$(state "cwd_$pid")"
    echo "f1"
    echo "n$(state "exe_$pid")"
    exit 0
fi
exit 1
STUB
chmod +x "$stub/lsof"

run_available() {
    (
        STUB_DIR=$tmp
        export STUB_DIR
        PATH=$stub:$PATH
        INSTALL_DIR=$INSTALL_DIR
        eval "$logic"
        port_available "$1" && echo yes || echo no
    )
}

run_select() {
    (
        STUB_DIR=$tmp
        export STUB_DIR
        PATH=$stub:$PATH
        INSTALL_DIR=$INSTALL_DIR
        eval "$logic"
        select_port "LUCID API" "$1" "$1" 11436 11455
    )
}

# --- Case 1: our own lucidd holds the saved port ---------------------------
printf '11435 100\n' >"$tmp/listeners"
printf 'exe_100=%s/lucid/lucidd\ncwd_100=/\n' "$INSTALL_DIR" >"$tmp/state"
check "our own lucidd on the saved port counts as available" yes "$(run_available 11435)"
check "the saved port is kept when our own program holds it" 11435 "$(run_select 11435)"

# --- Case 2: a foreign program holds the saved port ------------------------
printf '11435 200\n' >"$tmp/listeners"
printf 'exe_200=/usr/bin/python3\ncwd_200=/tmp\n' >"$tmp/state"
check "a foreign program on the saved port counts as taken" no "$(run_available 11435)"
check "a foreign program moves us to the next port" 11436 "$(run_select 11435)"

# --- Case 3: nothing holds the saved port ----------------------------------
: >"$tmp/listeners"
check "a free saved port counts as available" yes "$(run_available 11435)"
check "a free saved port is kept" 11435 "$(run_select 11435)"

if [ "$failures" -ne 0 ]; then
    echo "$failures port selection check(s) failed"
    exit 1
fi
echo "all port selection checks passed"
