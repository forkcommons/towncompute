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
scripts=$(find "$root/deploy/tests" -type f \( -name '*.sh' -o -name '*.bash' -o -name '*.ps1' \) -exec cat {} + |
    grep -v '^[[:space:]]*#')

# A script is run when a command is the script itself, or a shell or a `for`
# list that has it as a whole word. Naming it after `echo`, `cat` and the like
# does not count.
run_by_ci() {
    printf '%s\n' "$commands" | awk -v f="$1" '
        function look(segment,    n, w, i, j) {
            gsub(/["\047)]/, "", segment)
            n = split(segment, w, /[ \t]+/)
            for (i = 1; i <= n; i++)
                if (w[i] != "" && w[i] !~ /^(run|if|then|else|elif|do|while|until|exec|time|nice|sudo|env|!|&|[{(]|[A-Za-z_][A-Za-z0-9_]*=.*)$/) break
            if (i > n) return
            sub(/^\.\//, "", w[i])
            if (w[i] == f) found = 1
            if (w[i] !~ /^(sh|bash|dash|zsh|pwsh|pwsh\.exe|powershell|powershell\.exe|for)$/) return
            for (j = i + 1; j <= n; j++) {
                sub(/^\.\//, "", w[j])
                if (w[j] == f) found = 1
            }
        }
        {
            line = line $0
            if (sub(/\\$/, " ", line)) next
            count = split(line, segments, /;|&&|[|]|\$\(/)
            for (k = 1; k <= count; k++) look(segments[k])
            line = ""
        }
        END { exit !found }'
}

# The name as a whole: data.json is not read by a line about metadata.json.
named_by_a_test() {
    printf '%s\n' "$scripts" | awk -v f="$1" '
        {
            line = " " $0 " "
            while ((at = index(line, f)) > 0) {
                before = substr(line, at - 1, 1)
                line = substr(line, at + length(f))
                if (before !~ /[A-Za-z0-9_.-]/ && substr(line, 1, 1) !~ /[A-Za-z0-9_.-]/) found = 1
                line = " " line
            }
        }
        END { exit !found }'
}

while IFS= read -r path; do
    file=${path#"$root"/}
    case "$file" in
    *.sh | *.bash | *.ps1) run_by_ci "$file" && continue ;;
    *) named_by_a_test "${file##*/}" && continue ;;
    esac
    echo "not ok - $file is used by no workflow"
    unwired=$((unwired + 1))
done <<LIST
$(find "$root/deploy/tests" -type f | LC_ALL=C sort)
LIST

[ "$unwired" -eq 0 ] || exit 1
echo "ok - every file in deploy/tests is used by CI"
