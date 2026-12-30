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
        die() { echo "towncompute: $*" >&2; exit 1; }
        # As in the scripts: a failing command ends the run.
        set -eu
        eval "$(reading "$1")"
        eval "$(writing "$1" "$2")"
        ! command -v hub_tcp_ports >/dev/null || hub_tcp_ports >"$dir/ports"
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
        # As systemd reads an EnvironmentFile (tried with systemd-run): no CR
        # or outer blanks, quotes taken off, a comment after a value stays.
        line=$(tr -d '\r' <"$dir/hub.env" | sed -n "s/^[[:space:]]*$1=[[:space:]]*//p" | tail -n 1 | sed 's/[[:space:]]*$//')
        if ! grep -q "^[[:space:]]*$1=" "$dir/hub.env"; then printf 'unset'; return; fi
        case "$line" in
        \"*\") line=${line#\"} line=${line%\"} ;;
        \'*\') line=${line#\'} line=${line%\'} ;;
        esac
        printf '%s' "$line"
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

    # The service turns these on only for exactly "1". What it got from the old
    # file through this system's loader, it gets from the new one.
    cr=$(printf '\r')
    # systemd drops blanks after "=".
    if [ "$os" = linux ]; then
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' 'TOWNCOMPUTE_COOKIE_SECURE= 1' 'BIND_ADDR= 127.0.0.1:8090' >"$dir/hub.env"
        configure "$script" hub
        check "linux blank after =: secure cookies" 1 "$(value_of TOWNCOMPUTE_COOKIE_SECURE)"
        check "linux blank after =: listen" 127.0.0.1:8090 "$(value_of BIND_ADDR)"
    fi
    for form in '1' '1 ' "1$cr" '1 # pin' '"1"' "'1'" '' '""'; do
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "TOWNCOMPUTE_LOCAL_ONLY=$form" "TOWNCOMPUTE_COOKIE_SECURE=$form" >"$dir/hub.env"
        want=0
        case "$os:$form" in
        "linux:1 # pin") ;;
        *:1* | *:'"1"' | *:"'1'") want=1 ;;
        esac
        configure "$script" hub
        check "$os value [$form]: secure cookies" "$want" "$(value_of TOWNCOMPUTE_COOKIE_SECURE)"
        got=0
        [ "$(value_of TOWNCOMPUTE_LOCAL_ONLY)" != 1 ] || got=1
        check "$os value [$form]: local only" "$want" "$got"
    done
    for form in ' ' "$cr" '"" # off' ' # off'; do
        case "$os:$form" in
        linux:*'#'*) continue ;;
        esac
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "TOWNCOMPUTE_SEARCH_URL=$form" >"$dir/hub.env"
        configure "$script" hub
        check "$os search off [$form]" '' "$(value_of TOWNCOMPUTE_SEARCH_URL)"
    done

    # The address the hub listens on: <saved> <written> <opens the dashboard>
    listen() {
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "$1" >"$dir/hub.env"
        for run in first second; do
            configure "$script" hub
            check "$os listen $run [$1]" "$2" "$(value_of BIND_ADDR)"
            check "$os listen $run [$1]: ports opened" "$3" "$(cat "$dir/ports")"
        done
    }
    listen '# none' '0.0.0.0:8090' '8090 443'
    listen 'BIND_ADDR=0.0.0.0:8090' '0.0.0.0:8090' '8090 443'
    listen 'BIND_ADDR=127.0.0.1:8090' '127.0.0.1:8090' ''
    listen 'BIND_ADDR=127.0.0.2:8090' '127.0.0.2:8090' ''
    listen 'BIND_ADDR=[::1]:8090' '[::1]:8090' ''
    listen 'BIND_ADDR=192.168.1.20:8090' '192.168.1.20:8090' '8090 443'
    listen 'BIND_ADDR=[fd00::5]:8090' '[fd00::5]:8090' '8090 443'
    listen "BIND_ADDR=127.0.0.1:8090 $cr" '127.0.0.1:8090' ''
    # Not an address the service accepts: stay closed, never open it wider.
    listen 'BIND_ADDR=localhost:8090' '127.0.0.1:8090' ''
    listen 'BIND_ADDR=127.0.0.1' '127.0.0.1:8090' ''
    # The last line counts, as for every loader.
    listen "BIND_ADDR=0.0.0.0:8090
BIND_ADDR=127.0.0.1:8090" '127.0.0.1:8090' ''
    [ "$os" != macos ] || listen 'BIND_ADDR="127.0.0.1:8090" # behind the proxy' '127.0.0.1:8090' ''

    if [ "$os" = macos ]; then
        # Read as the shell reads it, running nothing.
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' 'TOWNCOMPUTE_DEFAULT_MODEL=granite  # small' \
            'export TOWNCOMPUTE_LOCAL_ONLY=1' 'TLS_CERT_PATH="/a b/c.pem" ' 'TLS_KEY_PATH=/a\ b/k.pem' >"$dir/hub.env"
        configure "$script" hub
        check "$os read: comment" granite "$(value_of TOWNCOMPUTE_DEFAULT_MODEL)"
        check "$os read: export" 1 "$(value_of TOWNCOMPUTE_LOCAL_ONLY)"
        check "$os read: quoted and a blank" '/a b/c.pem' "$(value_of TLS_CERT_PATH)"
        check "$os read: escaped blank" '/a b/k.pem' "$(value_of TLS_KEY_PATH)"
        # What cannot be read safely stops the run before anything changes.
        for form in '$(touch ran)' '`touch ran`' '"open' "'open" 'a b' 'a;touch ran' '$HOME/x' '"$HOME"' ' 1'; do
            for key in TOWNCOMPUTE_LOCAL_ONLY BIND_ADDR TOWNCOMPUTE_COOKIE_SECURE; do
                printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "$key=$form" >"$dir/hub.env"
                cp "$dir/hub.env" "$dir/first"
                (
                    ENV_FILE=$dir/hub.env
                    die() { echo "towncompute: $*" >&2; exit 1; }
                    set -eu
                    cd "$dir"
                    eval "$(reading "$script")"
                ) >"$dir/out" 2>&1
                status=$?
                check "$os stop [$key=$form]" 1 "$status"
                check "$os stop [$key=$form]: names it" 1 "$(grep -c "$key" "$dir/out")"
                check "$os stop [$key=$form]: not the value" 0 "$(grep -cF -- "$form" "$dir/out")"
                check "$os stop [$key=$form]: file as before, nothing ran" yes "$(cmp -s "$dir/first" "$dir/hub.env" && [ ! -e "$dir/ran" ] && echo yes || echo no)"
            done
        done
    fi
done

# Reading the old file, as the scripts do it first.
read_old() {
    (
        CONFIG_DIR=$dir ENV_FILE=$dir/hub.env ROOT=$dir/root
        die() { echo "towncompute: $*" >&2; exit 1; }
        set -eu
        eval "$(reading "$script")"
        eval "$1"
    )
}
cr=$(printf '\r')
for os in linux macos; do
    script=$here/../$os/towncompute-configure.sh
    dir=$tmp/$os
    printf '%s\n' 'PG_APP_PASSWORD=old' "PG_APP_PASSWORD=new$cr" >"$dir/hub.env"
    check "$os other saved values: last line, no CR" new "$(read_old 'existing PG_APP_PASSWORD')"
    # A first install has no old file.
    rm -f "$dir/hub.env"
    check "$os first install: nothing saved, nothing said" '' "$(read_old 'existing PG_APP_PASSWORD' 2>&1)"
    read_old : >/dev/null 2>&1
    check "$os first install: goes on" 0 "$?"
    # Linux opens the HTTPS port the wizard saved; macOS allows by program.
    printf '%s\n' 'BIND_ADDR=0.0.0.0:8090' >"$dir/hub.env"
    if [ "$os" = linux ]; then
        check "$os saved HTTPS port" '8090 443 8443' \
            "$(read_old 'SERVICE_PORT=8090 HTTPS_PORT=8443; hub_tcp_ports')"
        check "$os HTTPS on 443 once" '8090 443' "$(read_old 'SERVICE_PORT=8090 HTTPS_PORT=443; hub_tcp_ports')"
        check "$os no HTTPS yet" '8090 443' "$(read_old 'SERVICE_PORT=8090 HTTPS_PORT=; hub_tcp_ports')"
    fi
done

# Linux: a line systemd would read on into the next one stops the run.
os=linux
script=$here/../linux/towncompute-configure.sh
dir=$tmp/linux
for form in 'a\' '"open' "'open" '"open\"'; do
    for key in TOWNCOMPUTE_LOCAL_ONLY BIND_ADDR; do
        printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "$key=$form" >"$dir/hub.env"
        cp "$dir/hub.env" "$dir/first"
        read_old : >"$dir/out" 2>&1
        check "linux stop [$key=$form]" 1 "$?"
        check "linux stop [$key=$form]: names it" 1 "$(grep -c "$key" "$dir/out")"
        check "linux stop [$key=$form]: not the value" 0 "$(grep -cF -- "=$form" "$dir/out")"
        check "linux stop [$key=$form]: file as before" yes "$(cmp -s "$dir/first" "$dir/hub.env" && echo yes || echo no)"
    done
done
for form in 'a\\' '"closed"' "'closed'" 'it'\''s' 'a"b'; do
    printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "TOWNCOMPUTE_DEFAULT_MODEL=$form" >"$dir/hub.env"
    read_old : >"$dir/out" 2>&1
    check "linux goes on [$form]" 0 "$?"
done

# macOS: a hub closed to this computer takes back the service's firewall rule.
os=macos
script=$here/../macos/towncompute-configure.sh
dir=$tmp/macos
printf '%s\n' 'TOWNCOMPUTE_MODE=hub' >"$dir/hub.env"
for case in '127.0.0.1 1' '0.0.0.0 0'; do
    got=$(read_old "socketfilterfw() { :; }; pmset() { :; }; systemsetup() { :; }
        $(awk '/^configure_system_tuning\(\) \{/,/^}/' "$script")
        DRY_RUN=1 MODE=hub INSTALL_DIR=/opt/tc TUNING_STATE=$dir/tuning SERVICE_PORT=8090 BIND_HOST=${case% *}
        configure_system_tuning" 2>&1 | grep -c -- '--remove /opt/tc/service/towncompute-service')
    check "macos firewall rule removed for [${case% *}]" "${case#* }" "$got"
done

# Linux: quotes open again right after a closing quote, as systemd reads them.
os=linux
script=$here/../linux/towncompute-configure.sh
dir=$tmp/linux
for case in '"a"" 1' '"a" "b 1' '"a"bad" 0' '"a" "b" 0'; do
    printf '%s\n' 'TOWNCOMPUTE_MODE=hub' "TOWNCOMPUTE_DEFAULT_MODEL=${case% *}" >"$dir/hub.env"
    read_old : >/dev/null 2>&1
    check "linux quote state [${case% *}]" "${case##* }" "$?"
done

for os in linux macos; do
    script=$here/../$os/towncompute-configure.sh
    dir=$tmp/$os
    # A bracket address the service cannot listen on closes the hub.
    mkdir -p "$dir/app/service"
    printf '#!/bin/sh\n[ "$2" != "[::::]:1" ]\n' >"$dir/app/service/towncompute-service"
    chmod +x "$dir/app/service/towncompute-service"
    for case in '[::::] 127.0.0.1' '[::] [::]'; do
        printf '%s\n' "BIND_ADDR=${case% *}:8090" >"$dir/hub.env"
        check "$os bind [${case% *}]" "${case#* }" \
            "$(INSTALL_DIR=$dir/app; export INSTALL_DIR; read_old 'echo "$BIND_HOST"')"
    done
    # Other names for the bundled search follow the new port.
    for url in http://localhost:18888 http://127.0.0.1:18888/; do
        printf '%s\n' "TOWNCOMPUTE_SEARCH_URL=$url" >"$dir/hub.env"
        check "$os bundled search as $url" '' "$(read_old 'echo "${SAVED_SEARCH_URL:-}"')"
    done
    # A saved port no computer has is not kept.
    check "$os port above 65535" 8090 "$(
        eval "$(awk '/^select_port\(\) \{/,/^}/' "$script")"
        port_available() { return 0; }
        select_port Dashboard 99999 8090 8091 8110
    )"
    check "$os quoted mode" 1 "$(grep -c '^ *MODE=$(unquoted TOWNCOMPUTE_MODE)$' "$script")"
done
printf '%s\n' 'export BIND_ADDR=127.0.0.1:8091' >"$tmp/macos/hub.env"
got=$(
    ENV_FILE=$tmp/macos/hub.env
    eval "$(awk '/^# --- dashboard address ---/ { on = 1 } /^# --- end dashboard address ---/ { on = 0 } on' "$here/../macos/towncompute-status.sh")"
    dashboard_url
)
check "macos status reads an exported line" http://localhost:8091/ "$got"

# The status command shows the address the hub listens on.
for os in linux macos; do
    script=$here/../$os/towncompute-status.sh
    dir=$tmp/$os
    for case in '0.0.0.0:8090 http://box:8090/' '[::]:8090 http://box:8090/' '127.0.0.1:8090 http://localhost:8090/' \
        '[::1]:8090 http://localhost:8090/' '127.0.0.2:8090 http://127.0.0.2:8090/' '192.168.1.20:8091 http://192.168.1.20:8091/'; do
        printf '%s\n' 'BIND_ADDR=0.0.0.0:1' "BIND_ADDR=${case% *}$cr" >"$dir/hub.env"
        got=$(
            ENV_FILE=$dir/hub.env
            hostname() { echo box; }
            eval "$(awk '/^# --- dashboard address ---/ { on = 1 } /^# --- end dashboard address ---/ { on = 0 } on' "$script")"
            dashboard_url
        )
        check "$os status [${case% *}]" "${case#* }" "$got"
    done
done

echo "$checks checks, $failures failed"
[ "$failures" = 0 ]
