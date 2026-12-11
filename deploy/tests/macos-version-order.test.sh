#!/bin/sh
# The macOS apply script must put pre-releases in order (rc1 < rc2 < release),
# or a helper on rc1 refuses rc2 and never updates (found in the live test, Dec 10 2026).
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
eval "$(sed -n '/^version_gt()/,/^}/p' "$here/deploy/macos/towncompute-apply-update.sh")"
fail=0
check() {
    if version_gt "$1" "$2"; then got=Y; else got=N; fi
    if [ "$got" = "$3" ]; then echo "ok: $1 > $2 is $got"; else echo "FAIL: $1 > $2 is $got, want $3"; fail=1; fi
}
check 0.1.5-rc2 0.1.5-rc1 Y
check 0.1.5-rc1 0.1.5-rc2 N
check 0.1.5 0.1.5-rc2 Y
check 0.1.5-rc2 0.1.5 N
check 0.1.5-rc10 0.1.5-rc9 Y
check 0.1.5-rc1 0.1.4 Y
check 0.1.4 0.1.5-rc1 N
check 0.1.5-rc1 0.1.5-rc1 N
check 0.1.5 0.1.5 N
check 0.1.5-rc.2 0.1.5-rc.1 Y
check 0.1.6 0.1.5 Y
check 0.1.10 0.1.9 Y
exit $fail
