#!/bin/sh
# The root role script must trust nothing the hub service wrote. It runs the
# real script with fake towncompute-configure / towncompute-join tools in a
# scratch folder and checks that it accepts a good join code, and refuses (and
# removes the request for) a bad code, a symlink, an oversize file, junk, and
# a computer that is already a helper.
#
#   sh deploy/tests/apply-role.test.sh
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
script=$here/../towncompute-apply-role.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0

check() {
    if [ "$3" = "$2" ]; then echo "ok - $1"; else
        echo "not ok - $1"; echo "  expected: $2"; echo "  actual:   $3"; failures=$((failures + 1))
    fi
}

mkdir -p "$tmp/bin" "$tmp/setup"
cat >"$tmp/bin/towncompute-configure" <<'FAKE'
#!/bin/sh
echo "configure $*" >>"$TEST_CALLS"
[ -z "${FAKE_CONFIGURE_FAIL:-}" ]
FAKE
cat >"$tmp/bin/towncompute-join" <<'FAKE'
#!/bin/sh
echo "join $1" >>"$TEST_CALLS"
[ -z "${FAKE_JOIN_FAIL:-}" ]
FAKE
chmod 0755 "$tmp/bin/towncompute-configure" "$tmp/bin/towncompute-join"
: >"$tmp/hub.env"
printf 'TOWNCOMPUTE_MODE=hub\n' >"$tmp/hub.env"

export TOWNCOMPUTE_ROLE_DIR=$tmp/setup
export TOWNCOMPUTE_ROLE_STATUS_DIR=$tmp/status
export TOWNCOMPUTE_ROLE_BIN_DIR=$tmp/bin
export TOWNCOMPUTE_ROLE_ENV_FILE=$tmp/hub.env
export TOWNCOMPUTE_ROLE_LOG=$tmp/role.log
export TEST_CALLS=$tmp/calls

GOOD='tcjoin1.eyJpbnZpdGF0aW9uIjoieCJ9-_Az09'

run() { # reset, then run the script
    rm -f "$tmp/calls" "$tmp/status/role-result.json"
    sh "$script"
}
state() { sed -n 's/.*"state":"\([a-z]*\)".*/\1/p' "$tmp/status/role-result.json" 2>/dev/null; }
calls() { cat "$tmp/calls" 2>/dev/null | tr '\n' ';'; }
gone() { [ -e "$tmp/setup/role-request.json" ] || [ -L "$tmp/setup/role-request.json" ] && echo no || echo yes; }

# no request: quiet, nothing happens
run
check "no request: no result" "" "$(state)"
check "no request: nothing run" "" "$(calls)"

# good code
printf '{"join_code":"%s","requested_at":"x"}\n' "$GOOD" >"$tmp/setup/role-request.json"
run
check "good: request removed" yes "$(gone)"
check "good: result done" done "$(state)"
check "good: configure then join" "configure --mode helper;join $GOOD;" "$(calls)"

refused() { # label request-text
    printf '%s\n' "$2" >"$tmp/setup/role-request.json"
    run
    check "$1: request removed" yes "$(gone)"
    check "$1: result failed" failed "$(state)"
    check "$1: nothing run" "" "$(calls)"
}
refused "wrong prefix" '{"join_code":"tcjoin2.abc"}'
refused "shell characters" '{"join_code":"tcjoin1.abc;rm -rf /"}'
refused "space" '{"join_code":"tcjoin1.abc def"}'
refused "padding" '{"join_code":"tcjoin1.abc=="}'
refused "empty body" '{"join_code":"tcjoin1."}'
refused "no field" '{"other":"x"}'
long=$(head -c 4100 /dev/zero | tr '\0' 'A')
refused "too long" "{\"join_code\":\"tcjoin1.$long\"}"
big=$(head -c 20000 /dev/zero | tr '\0' 'A')
refused "oversize file" "{\"join_code\":\"$GOOD\",\"pad\":\"$big\"}"

# a symlink is refused and removed (the target is left alone)
printf 'x\n' >"$tmp/target"
ln -s "$tmp/target" "$tmp/setup/role-request.json"
run
check "symlink: link removed" yes "$(gone)"
check "symlink: target kept" yes "$([ -f "$tmp/target" ] && echo yes || echo no)"
check "symlink: nothing run" "" "$(calls)"

# already a helper
printf 'TOWNCOMPUTE_MODE=helper\n' >"$tmp/hub.env"
printf '{"join_code":"%s"}\n' "$GOOD" >"$tmp/setup/role-request.json"
run
check "already helper: result failed" failed "$(state)"
check "already helper: nothing run" "" "$(calls)"
printf 'TOWNCOMPUTE_MODE=hub\n' >"$tmp/hub.env"

# configure fails
printf '{"join_code":"%s"}\n' "$GOOD" >"$tmp/setup/role-request.json"
# (export + unset, not "VAR=1 run": bash in POSIX mode, the macOS sh, keeps a
# prefix assignment to a function call after the call)
export FAKE_CONFIGURE_FAIL=1
run
unset FAKE_CONFIGURE_FAIL
check "configure fails: result failed" failed "$(state)"
check "configure fails: join not run" "configure --mode helper;" "$(calls)"

# join fails: the hub is put back, and the message names no command
printf '{"join_code":"%s"}\n' "$GOOD" >"$tmp/setup/role-request.json"
export FAKE_JOIN_FAIL=1
run
unset FAKE_JOIN_FAIL
check "join fails: result failed" failed "$(state)"
check "join fails: message names the join" yes "$(grep -q 'could not join' "$tmp/status/role-result.json" && echo yes || echo no)"
check "join fails: hub restored" "configure --mode helper;join $GOOD;configure --mode hub;" "$(calls)"
check "join fails: no command in message" no "$(grep -qE 'sudo|towncompute-join' "$tmp/status/role-result.json" && echo yes || echo no)"
check "join fails: code never in result" no "$(grep -q 'tcjoin1' "$tmp/status/role-result.json" && echo yes || echo no)"

if [ "$failures" -ne 0 ]; then echo "$failures failed"; exit 1; fi
echo "all passed"
