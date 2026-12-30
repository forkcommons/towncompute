#!/bin/sh
# Every file in deploy/tests must be used by CI: a test script is run by a
# workflow, and any other file is named by one of those scripts. Fails on a
# test that was added and never wired in.
#
#   sh scripts/check-tests-wired.sh [repository root]

set -u
root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
unwired=0

for path in "$root"/deploy/tests/*; do
    name=${path##*/}
    case "$name" in
    *.sh | *.ps1)
        # A line of a workflow that names the script and is not a comment.
        cat "$root"/.github/workflows/*.yml | grep -v '^[[:space:]]*#' |
            grep -qF "deploy/tests/$name" && continue
        ;;
    *)
        grep -qF "$name" "$root"/deploy/tests/*.sh "$root"/deploy/tests/*.ps1 && continue
        ;;
    esac
    echo "not ok - deploy/tests/$name is used by no workflow"
    unwired=$((unwired + 1))
done

[ "$unwired" -eq 0 ] || exit 1
echo "ok - every file in deploy/tests is used by CI"
