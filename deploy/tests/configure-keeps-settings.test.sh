#!/bin/sh
# A re-configure (every update runs one) keeps the settings an administrator put
# in hub.env, and nothing else. This runs the parts of towncompute-configure
# (Linux and macOS) that read the old hub.env and write the new one, on files in
# a temp folder: nothing of an installed TownCompute is read or written.
#
#   sh deploy/tests/configure-keeps-settings.test.sh

set -u
here=$(cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0
checks=0

check() {
    checks=$((checks + 1))
    if [ "$2" != "$3" ]; then
        echo "not ok - $1: expected '$2', got '$3'"
        failures=$((failures + 1))
    fi
}

# reading <script>: the functions and saved values it takes from the old file.
reading() {
    awk '/^existing\(\) \{/ { on = 1 }
         /^# The mode stays|^if \[ -z "\$MODE" \]; then/ { on = 0 }
         on' "$1"
}

# writing <script> <mode>: the lines that write the new file.
writing() {
    awk -v want="TOWNCOMPUTE_MODE=$2" '
        /tmp=\$\(mktemp "\$CONFIG_DIR\/\.hub\.env\./ { on = 1; block = ""; mine = 0 }
        on { block = block $0 "\n" }
        on && $0 == want { mine = 1 }
        on && /mv -f "\$tmp" "\$ENV_FILE"/ { on = 0; if (mine) printf "%s", block }
    ' "$1"
}

# configure <script> <mode>: one re-configure of $dir/hub.env.
configure() {
    (
        CONFIG_DIR=$dir ENV_FILE=$dir/hub.env
        INSTALL_DIR=/opt/tc ROOT=$dir/root GROUP_NAME=tc
        DB_PASSWORD=db PG_HOST=127.0.0.1 PG_PORT=5432 ENC_KEY=key PG_BIN=/pg PG_MODE=system
        SERVICE_PORT=8090 LUCID_PORT=11435 LUCID_P2P_PORT=4002 SEARXNG_PORT=${port:-18888}
        LLAMA_RUNTIME_FLAVOR=cpu LLAMA_SERVER_BINARY=/l PG_SUPER_PASSWORD=su
        chown() { :; }
        # As in the scripts: a failing command ends the run.
        set -eu
        eval "$(reading "$1")"
        eval "$(writing "$1" "$2")"
    ) >"$dir/out" 2>&1
    # Not `( ) || ...`: that would switch set -e off inside.
    status=$?
    check "$os $2: the run ends well $(cat "$dir/out")" 0 "$status"
}

# What the service gets: systemd reads the line, launchd runs it as shell text.
value_of() {
    if [ "$os" = macos ]; then
        (cd "$dir" && set -a && . ./hub.env && eval "printf '%s' \"\${$1-unset}\"")
    else
        line=$(grep "^$1=" "$dir/hub.env" | tail -n 1)
        if [ -n "$line" ]; then printf '%s' "${line#*=}"; else printf 'unset'; fi
    fi
}
written() { grep -c "^$1=" "$dir/hub.env"; }

kept='TOWNCOMPUTE_TRUSTED_PROXIES TOWNCOMPUTE_TLS_DIRS TLS_CERT_PATH TLS_KEY_PATH TOWNCOMPUTE_DEFAULT_MODEL TOWNCOMPUTE_LOCAL_ONLY TOWNCOMPUTE_SEARCH_PLAN_MODEL TOWNCOMPUTE_RELEASES_URL'
# The text an administrator wrote, with characters a shell would act on.
dirs="/etc/ssl/private;/srv/town certs/it's \$(touch ran)"

for os in linux macos; do
    script=$here/../$os/towncompute-configure.sh
    dir=$tmp/$os
    mkdir -p "$dir"
    {
        echo 'TOWNCOMPUTE_MODE=hub'
        echo 'TOWNCOMPUTE_TRUSTED_PROXIES=10.0.0.9'
        echo 'TOWNCOMPUTE_TRUSTED_PROXIES=127.0.0.1,10.0.0.2'
        if [ "$os" = macos ]; then
            # As a shell file has to hold it.
            printf '%s\n' "TOWNCOMPUTE_TLS_DIRS='$(printf '%s' "$dirs" | sed "s/'/'\\\\''/g")'"
        else
            printf 'TOWNCOMPUTE_TLS_DIRS=%s\n' "$dirs"
        fi
        echo 'TLS_CERT_PATH=/etc/ssl/town.pem'
        echo 'TLS_KEY_PATH="/etc/ssl/town.key"'
        echo 'TOWNCOMPUTE_DEFAULT_MODEL=granite4.2-3b'
        echo 'TOWNCOMPUTE_LOCAL_ONLY=1'
        echo 'TOWNCOMPUTE_SEARCH_PLAN_MODEL=phi4-mini:latest'
        echo 'TOWNCOMPUTE_RELEASES_URL=https://example.org/latest'
        echo 'TOWNCOMPUTE_COOKIE_SECURE=1'
        echo 'TOWNCOMPUTE_OLD_THING=left over'
        echo 'a broken line'
    } >"$dir/hub.env"
    cp "$dir/hub.env" "$dir/first"

    # Twice: what one run writes, the next one must read the same.
    for run in first second; do
        configure "$script" hub
        check "$os hub $run: trusted proxies" '127.0.0.1,10.0.0.2' "$(value_of TOWNCOMPUTE_TRUSTED_PROXIES)"
        check "$os hub $run: certificate folders" "$dirs" "$(value_of TOWNCOMPUTE_TLS_DIRS)"
        check "$os hub $run: nothing in a value ran" no "$([ -e "$dir/ran" ] && echo yes || echo no)"
        for key in $kept; do
            check "$os hub $run: $key is there once" 1 "$(written "$key")"
        done
        check "$os hub $run: secure cookies stay on" 1 "$(value_of TOWNCOMPUTE_COOKIE_SECURE)"
        check "$os hub $run: an unknown line goes" 0 "$(written TOWNCOMPUTE_OLD_THING)"
        check "$os hub $run: a broken line goes" 0 "$(grep -c 'broken line' "$dir/hub.env")"
    done

    configure "$script" helper
    for key in $kept TOWNCOMPUTE_COOKIE_SECURE; do
        check "$os helper: $key is hub only" 0 "$(written "$key")"
    done

    printf 'TOWNCOMPUTE_MODE=hub\n' >"$dir/hub.env"
    configure "$script" hub
    check "$os new hub: cookies as before" 0 "$(value_of TOWNCOMPUTE_COOKIE_SECURE)"
    for key in $kept; do
        check "$os new hub: no $key" 0 "$(written "$key")"
    done
    check "$os new hub: bundled web search" 'http://127.0.0.1:18888' "$(value_of TOWNCOMPUTE_SEARCH_URL)"

    # search <saved line> <expected> <label> [<port of this run>]
    search() {
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' 'TOWNCOMPUTE_SEARXNG_PORT=18890' "$1" >"$dir/hub.env"
        for run in first second; do
            port=${4:-18890}
            configure "$script" hub
            check "$os search $run: $3" "$2" "$(value_of TOWNCOMPUTE_SEARCH_URL)"
            check "$os search $run: $3, one line" 1 "$(written TOWNCOMPUTE_SEARCH_URL)"
        done
        port=
    }
    search 'TOWNCOMPUTE_SEARCH_URL=' '' 'turned off stays off'
    search 'TOWNCOMPUTE_SEARCH_URL=""' '' 'off in double quotes'
    search "TOWNCOMPUTE_SEARCH_URL=''" '' 'off in single quotes'
    search 'TOWNCOMPUTE_SEARCH_URL=http://10.0.0.5:8888' 'http://10.0.0.5:8888' 'another server stays'
    search 'TOWNCOMPUTE_SEARCH_URL=http://127.0.0.1:9999' 'http://127.0.0.1:9999' 'another local server stays'
    search 'TOWNCOMPUTE_SEARCH_URL=http://127.0.0.1:18890' 'http://127.0.0.1:19000' 'bundled follows the port' 19000
    search 'TOWNCOMPUTE_SEARCH_URL="http://127.0.0.1:18890"' 'http://127.0.0.1:19000' 'bundled in quotes' 19000
    search '# no line' 'http://127.0.0.1:18890' 'a missing line gets the default'
done

echo "$checks checks, $failures failed"
[ "$failures" = 0 ]
