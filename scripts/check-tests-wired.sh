#!/bin/sh
# Every file under deploy/tests must be used by CI: a test script is run by a
# `run:` step of a workflow, and any other file is named by one of those
# scripts. A comment or a `paths:` entry does not count. Fails on a test that
# was added and never wired in.
#
#   sh scripts/check-tests-wired.sh [repository root]

set -u
root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
unwired=0

# The commands of the workflows: what follows `run:`, on its line or in the
# more deeply indented block under it, without comment lines.
commands=$(awk '
    FNR == 1 { block = -1 }
    { match($0, /^ */); indent = RLENGTH; text = substr($0, indent + 1) }
    block >= 0 && text != "" && indent <= block { block = -1 }
    block >= 0 { if (text !~ /^#/) print text; next }
    text ~ /^(- )?run:/ {
        if (text ~ /^- /) indent += 2
        sub(/^(- )?run:[ ]*/, "", text)
        if (text ~ /^[|>][-+]?$/ || text == "") block = indent
        else if (text !~ /^#/) print text
    }
' "$root"/.github/workflows/*.yml)

# The lines of the test scripts that are not comments.
scripts=$(find "$root/deploy/tests" -type f \( -name '*.sh' -o -name '*.ps1' \) -exec cat {} + |
    grep -v '^[[:space:]]*#')

# The whole path, so that a longer name does not count for a shorter one.
run_by_ci() {
    printf '%s\n' "$commands" | awk -v f="$1" '
        {
            line = $0 " "
            while ((at = index(line, f)) > 0) {
                line = substr(line, at + length(f))
                if (substr(line, 1, 1) !~ /[A-Za-z0-9_.-]/) found = 1
            }
        }
        END { exit !found }'
}

while IFS= read -r path; do
    file=${path#"$root"/}
    case "$file" in
    *.sh | *.ps1) run_by_ci "$file" && continue ;;
    *) printf '%s\n' "$scripts" | grep -F "${file##*/}" >/dev/null && continue ;;
    esac
    echo "not ok - $file is used by no workflow"
    unwired=$((unwired + 1))
done <<LIST
$(find "$root/deploy/tests" -type f | LC_ALL=C sort)
LIST

[ "$unwired" -eq 0 ] || exit 1
echo "ok - every file in deploy/tests is used by CI"
