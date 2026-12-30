#!/bin/sh
# scripts/check-tests-wired.sh: a test counts as wired only when a workflow runs
# it. Each case is a small made-up repository.
#
#   sh deploy/tests/check-tests-wired.test.sh

set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/tc-wired.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0

# label, wired|unwired, test file, the lines of one run: block
case_is() {
    rm -rf "${work:?}/repo"
    mkdir -p "$work/repo/.github/workflows" "$work/repo/deploy/tests"
    : >"$work/repo/$3"
    {
        printf 'jobs:\n  t:\n    steps:\n      - name: t\n        run: |\n'
        printf '%s\n' "$4" | sed 's/^/          /'
    } >"$work/repo/.github/workflows/ci.yml"
    if sh "$root/scripts/check-tests-wired.sh" "$work/repo" >"$work/log" 2>&1; then got=wired; else got=unwired; fi
    if [ "$got" = "$2" ]; then echo "ok - $1"
    else echo "not ok - $1: $(cat "$work/log")"; failures=$((failures + 1)); fi
}

t=deploy/tests/new.sh
case_is 'run with sh' wired $t "sh $t linux"
case_is 'run through the collecting function' wired $t "run bash $t"
case_is 'run by its own path' wired $t "./$t"
case_is 'run after another command' wired $t "echo start && sh $t"
case_is 'in a for list over several lines' wired $t "for t in \\
  deploy/tests/other.ps1 \\
  $t
do
  sh \"\$t\"
done"
case_is 'run with PowerShell -File' wired deploy/tests/new.ps1 'powershell -NoProfile -File deploy/tests/new.ps1'
case_is 'only echoed' unwired $t "echo $t"
case_is 'only echoed, quoted, after a command' unwired $t "true && echo \"run sh $t by hand\""
case_is 'only read' unwired $t "cat $t"
case_is 'only in a comment' unwired $t "# sh $t"
case_is 'only a longer name' unwired $t "sh ${t}.old"
case_is 'a bash file that is run' wired deploy/tests/new.bash 'bash deploy/tests/new.bash'
case_is 'a bash file that is not run' unwired deploy/tests/new.bash 'true'

# A data file must be named by a test script, as a whole name.
data() { # label, wired|unwired, the script's line
    rm -rf "${work:?}/repo"
    mkdir -p "$work/repo/.github/workflows" "$work/repo/deploy/tests"
    : >"$work/repo/deploy/tests/data.json"
    echo "$3" >"$work/repo/deploy/tests/a.sh"
    printf 'jobs:\n  t:\n    steps:\n      - run: sh deploy/tests/a.sh\n' >"$work/repo/.github/workflows/ci.yml"
    if sh "$root/scripts/check-tests-wired.sh" "$work/repo" >"$work/log" 2>&1; then got=wired; else got=unwired; fi
    if [ "$got" = "$2" ]; then echo "ok - $1"
    else echo "not ok - $1: $(cat "$work/log")"; failures=$((failures + 1)); fi
}
data 'a data file that a script reads' wired 'cat "$here/data.json"'
data 'a data file whose name is only part of another' unwired 'cat "$here/metadata.json"'

[ "$failures" -eq 0 ] || { echo "$failures test(s) failed"; exit 1; }
echo 'all wiring check tests passed'
