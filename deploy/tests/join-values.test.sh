#!/bin/sh
# The Linux and macOS join scripts take only the values in join-values.tsv that
# are marked "accept". A refused code changes no file; an accepted one is saved
# as it was given. Runs on fake systemctl, launchctl and curl, and on files in a
# temp folder: nothing of an installed TownCompute is written.
#
#   sh deploy/tests/join-values.test.sh

set -u
here=$(cd -- "$(dirname -- "$0")" && pwd)
table=$here/join-values.tsv
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"
failures=0
checks=0

cat >"$tmp/bin/curl" <<'EOS'
#!/bin/sh
url= out= last= all="$*"
for arg in "$@"; do
    [ "$last" != -o ] || out=$arg
    last=$arg url=$arg
done
case "$url" in
*/api/lucid/invitations)
    # LUCID answers 409 until it has loaded a model.
    echo x >>"$FAKE_SENT.asked"
    if [ "$(wc -l <"$FAKE_SENT.asked")" -le "${FAKE_NO_MODEL:-0}" ]; then
        printf '{"error":"This node is not serving models."}' >"$out"; printf '409'
    else
        printf '{"invitation":"mine"}' >"$out"; printf '201'
    fi ;;
*/api/lucid/invite/inspect)
    printf '{"valid":true,"mutual":%s}' "${FAKE_MUTUAL:-false}" >"$out"; printf '200' ;;
*/helper/enroll-back) echo "$all" >>"$FAKE_SENT"
    # 90: curl's "the server's key is not the pinned one".
    [ "${FAKE_OTHER_CERT:-}" != 1 ] || { printf '000'; exit 90; }
    printf '%s' "${FAKE_BACK:-200}" ;;
*/api/lucid/status)
    # One word of FAKE_STATES for each question, the last one from then on. The
    # hub is connected all the time, as the one computer the helper dials.
    echo x >>"$FAKE_SENT.status"
    n=$(wc -l <"$FAKE_SENT.status")
    state=authorized
    for word in ${FAKE_STATES:-authorized}; do
        state=$word
        n=$((n - 1))
        [ "$n" -gt 0 ] || break
    done
    printf '{"state":"connected","enrollment":{"state":"%s"}}' "$state" ;;
*/api/lucid/models) printf '%s' '{"models":[]}' ;;
*/api/lucid/enroll) echo "$all" >>"$FAKE_SENT.enroll"
    printf '%s' "${FAKE_ENROLL_BODY-}" >"$out"
    printf '%s' "${FAKE_ENROLL:-200}" ;;
*) printf '200' ;;
esac
EOS
cat >"$tmp/bin/systemctl" <<'EOS'
#!/bin/sh
[ "$1" = cat ] && echo 'ExecStart=/opt/towncompute/lucid/lucidd'
# What LUCID was last started with.
[ "$1" != restart ] || cat "$TOWNCOMPUTE_DROP_IN_DIR"/* >"$FAKE_SENT.running" 2>/dev/null
exit 0
EOS
cat >"$tmp/bin/launchctl" <<'EOS'
#!/bin/sh
[ "$1" != bootstrap ] || cat "$TOWNCOMPUTE_PLIST" >"$FAKE_SENT.running"
exit 0
EOS
printf '#!/bin/sh\nexit 0\n' >"$tmp/bin/sleep"
chmod +x "$tmp/bin/"*
PATH="$tmp/bin:$PATH"
FAKE_SENT=$tmp/sent
TOWNCOMPUTE_INVITE_TRIES=2
export PATH FAKE_SENT TOWNCOMPUTE_INVITE_TRIES

good_hub='http://10.0.0.5:8090'
good_bootstrap='/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB'
good_invitation='lucid://join/abc'
good_token='tok'

make_code() {
    printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '=\n' | sed 's/^/tcjoin1./'
}

# join <script> <json>: run one join on fresh files in $dir.
join() {
    rm -rf "$dir"
    mkdir -p "$dir/dropin"
    printf 'TOWNCOMPUTE_MODE=helper\nLUCIDD_PORT=11435\nTOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=%s\n' \
        "$dir/token" >"$dir/hub.env"
    cp "$dir/hub.env" "$dir/hub.env.before"
    printf 'token' >"$dir/token"
    printf '<dict>\n<string>lucidd --no-default-bootstrap</string>\n</dict>\n' >"$dir/lucid.plist"
    TOWNCOMPUTE_ENV_FILE="$dir/hub.env" TOWNCOMPUTE_PLIST="$dir/lucid.plist" \
        TOWNCOMPUTE_DROP_IN_DIR="$dir/dropin" \
        sh "$1" "$(make_code "$2")" >"$dir/out" 2>&1
}

fail() {
    echo "not ok - $*"
    failures=$((failures + 1))
}

for os in linux macos; do
    script=$here/../$os/towncompute-join.sh
    # A script without the file override would write the installed product's
    # settings, so it is never run without it.
    if ! grep -q 'TOWNCOMPUTE_ENV_FILE' "$script" || ! grep -q "$([ $os = linux ] && echo TOWNCOMPUTE_DROP_IN_DIR || echo TOWNCOMPUTE_PLIST)" "$script"; then
        fail "$os: the script has no file override"
        continue
    fi
    dir=$tmp/$os
    n=0
    grep -v '^#' "$table" >"$tmp/rows"
    while IFS=$(printf '\t') read -r verdict field value <&3; do
        n=$((n + 1))
        hub=$good_hub
        bootstrap=$good_bootstrap
        invitation=$good_invitation
        token=$good_token
        case "$field" in
        hub_url) hub=$value ;;
        bootstrap) bootstrap=$value ;;
        invitation) invitation=$value ;;
        back_token) token=$value ;;
        esac
        json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"%s","back_token":"%s"}' \
            "$invitation" "$bootstrap" "$hub" "$token")
        checks=$((checks + 1))
        if join "$script" "$json"; then got=accept; else got=refuse; fi
        if [ "$got" != "$verdict" ]; then
            fail "$os row $n: $field '$value' should $verdict"
        elif [ "$verdict" = refuse ] && ! cmp -s "$dir/hub.env" "$dir/hub.env.before"; then
            fail "$os row $n: a refused code changed hub.env"
        elif [ "$verdict" = accept ] && ! grep -qxF "LUCIDD_BOOTSTRAP_PEERS=$bootstrap" "$dir/hub.env"; then
            fail "$os row $n: the address was not saved as given"
        fi
    done 3<"$tmp/rows"

    # Several addresses, as a hub with more than one network sends them.
    checks=$((checks + 1))
    two='/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWHUB,/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB'
    json='{"invitation":"lucid://join/abc","bootstrap":["/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWHUB","/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB"],"hub_url":"http://192.168.0.12:8090","back_token":"tok"}'
    if ! join "$script" "$json" || ! grep -qxF "LUCIDD_BOOTSTRAP_PEERS=$two" "$dir/hub.env"; then
        fail "$os: a code with two addresses is saved"
    fi
    # LUCID is started with both addresses.
    checks=$((checks + 1))
    for address in 192.168.0.12 10.0.0.5; do
        cat "$dir/lucid.plist" "$dir/dropin/"* 2>/dev/null |
            grep -q -- "--bootstrap-peer \"*/ip4/$address/tcp/4002/p2p/12D3KooWHUB" ||
            fail "$os: LUCID is started with the address $address"
    done

    # LUCID refuses the invitation: the settings are put back.
    checks=$((checks + 1))
    json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"%s","back_token":"%s"}' \
        "$good_invitation" "$good_bootstrap" "$good_hub" "$good_token")
    export FAKE_ENROLL=400
    if join "$script" "$json" || ! cmp -s "$dir/hub.env" "$dir/hub.env.before" ||
        grep -q bootstrap-peer "$dir/lucid.plist" || ls "$dir/dropin" | grep -q .; then
        fail "$os: a failed enroll leaves the settings as they were"
    fi
    # The reason LUCID gives is shown, and an answer without one gets our own.
    checks=$((checks + 2))
    export FAKE_ENROLL_BODY='{"error":"Invitation is invalid, expired, or enrollment is unavailable."}'
    join "$script" "$json" || true
    grep -qxF 'Could not join: Invitation is invalid, expired, or enrollment is unavailable.' "$dir/out" ||
        fail "$os: a refused code shows the reason: $(cat "$dir/out")"
    export FAKE_ENROLL_BODY=''
    join "$script" "$json" || true
    grep -qxF 'Could not join: LUCID did not accept this code. Ask the hub for a new one.' "$dir/out" ||
        fail "$os: a refusal without a reason still says what to do: $(cat "$dir/out")"
    unset FAKE_ENROLL FAKE_ENROLL_BODY

    # A raw line break inside the decoded text, and two address lists on two
    # lines: nothing of either may reach hub.env.
    nl='
'
    two_lists="{\"invitation\":\"$good_invitation\",\"back_token\":\"$good_token\",\"hub_url\":\"$good_hub\",$nl\"bootstrap\":[\"$good_bootstrap\"],$nl\"bootstrap\":[\"$good_bootstrap\"]}"
    no_list="{\"invitation\":\"$good_invitation\",\"back_token\":\"$good_token\",\"hub_url\":\"$good_hub\",\"bootstrap\":[]}"
    for case in invitation back_token hub_url bootstrap two_lists no_list; do
        hub=$good_hub
        bootstrap=$good_bootstrap
        invitation=$good_invitation
        token=$good_token
        case "$case" in
        hub_url) hub="$good_hub${nl}TOWNCOMPUTE_X=1" ;;
        bootstrap) bootstrap="$good_bootstrap${nl}TOWNCOMPUTE_X=1" ;;
        invitation) invitation="$good_invitation${nl}x" ;;
        back_token) token="$good_token${nl}x" ;;
        esac
        case "$case" in
        two_lists) json=$two_lists ;;
        no_list) json=$no_list ;;
        *) json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"%s","back_token":"%s"}' \
            "$invitation" "$bootstrap" "$hub" "$token") ;;
        esac
        checks=$((checks + 1))
        if join "$script" "$json"; then
            fail "$os $case: a raw line break or a missing address is refused"
        elif ! cmp -s "$dir/hub.env" "$dir/hub.env.before"; then
            fail "$os $case: a refused code changed hub.env"
        fi
    done

    # A second join waits its turn: nothing is changed while one runs.
    rm -rf "$dir"
    mkdir -p "$dir/dropin" "$dir/hub.env.joining"
    printf 'TOWNCOMPUTE_MODE=helper\n' >"$dir/hub.env"
    cp "$dir/hub.env" "$dir/hub.env.before"
    printf '<dict>\n<string>lucidd --no-default-bootstrap</string>\n</dict>\n' >"$dir/lucid.plist"
    echo $$ >"$dir/hub.env.joining/pid"
    json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"%s","back_token":"%s"}' \
        "$good_invitation" "$good_bootstrap" "$good_hub" "$good_token")
    checks=$((checks + 1))
    if TOWNCOMPUTE_ENV_FILE="$dir/hub.env" TOWNCOMPUTE_PLIST="$dir/lucid.plist" \
        TOWNCOMPUTE_DROP_IN_DIR="$dir/dropin" sh "$script" "$(make_code "$json")" >"$dir/out" 2>&1; then
        fail "$os: a second join at the same time is refused"
    elif ! cmp -s "$dir/hub.env" "$dir/hub.env.before" || [ ! -d "$dir/hub.env.joining" ]; then
        fail "$os: a refused second join changes nothing"
    elif ! grep -qF "another join is running" "$dir/out" || ! grep -qF "$dir/hub.env.joining" "$dir/out"; then
        fail "$os: a refused second join says why and names the folder"
    fi

    # The hub offers trust in both directions: accepted in the join itself, also
    # by a computer without a model.
    json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"%s","back_token":"%s"}' \
        "$good_invitation" "$good_bootstrap" "$good_hub" "$good_token")
    checks=$((checks + 3))
    rm -f "$FAKE_SENT" "$FAKE_SENT".*
    export FAKE_MUTUAL=true FAKE_NO_MODEL=99
    if ! join "$script" "$json" || ! grep -qF '"accept_mutual":true' "$FAKE_SENT.enroll"; then
        fail "$os: the join accepts trust in both directions"
    elif [ -s "$FAKE_SENT.asked" ] || grep -q 'cannot use' "$dir/out"; then
        fail "$os: a join in both directions needs no invitation of its own"
    elif ! grep -qF '"back_token":"tok","joined":true' "$FAKE_SENT"; then
        fail "$os: a join in both directions closes its code at the hub"
    fi
    checks=$((checks + 1))
    export FAKE_BACK=000
    if ! join "$script" "$json" || ! grep -qF 'could not be told to close this code' "$dir/out"; then
        fail "$os: a code that could not be closed is not silent"
    fi
    unset FAKE_BACK
    # Joined only when the hub approves, not when it is merely connected. A
    # join that a restart dropped is sent once more.
    checks=$((checks + 3))
    for states in 'x pending' 'x pending failed'; do
        rm -f "$FAKE_SENT" "$FAKE_SENT".*
        export FAKE_STATES="$states"
        if join "$script" "$json" || ! grep -qF 'the hub did not accept this computer' "$dir/out"; then
            fail "$os: a hub that does not approve ($states) is no join"
        elif ! cmp -s "$dir/hub.env" "$dir/hub.env.before"; then
            fail "$os: a join without approval ($states) puts the settings back"
        elif [ ! -e "$FAKE_SENT.running" ] || grep -q 'bootstrap-peer' "$FAKE_SENT.running"; then
            fail "$os: after a join without approval ($states) LUCID runs without the other hub's address"
        fi
    done
    rm -f "$FAKE_SENT" "$FAKE_SENT".*
    export FAKE_STATES='x pending idle pending authorized'
    if ! join "$script" "$json" || [ "$(grep -c accept_mutual "$FAKE_SENT.enroll")" != 2 ]; then
        fail "$os: a dropped join is sent once more, in both directions"
    fi
    unset FAKE_STATES
    # An older hub: the second step waits for LUCID to load a model.
    rm -f "$FAKE_SENT" "$FAKE_SENT".*
    export FAKE_MUTUAL=false FAKE_NO_MODEL=1
    if ! join "$script" "$json" || ! grep -qF 'enroll-back' "$FAKE_SENT"; then
        fail "$os: the hub is asked back once LUCID has loaded a model"
    fi
    # An older hub and no model: not silent.
    rm -f "$FAKE_SENT" "$FAKE_SENT".*
    export FAKE_NO_MODEL=99
    if ! join "$script" "$json" || ! grep -qF "the hub cannot use this computer's models yet" "$dir/out"; then
        fail "$os: a join the hub cannot use is not silent"
    fi
    unset FAKE_MUTUAL FAKE_NO_MODEL
    rm -f "$FAKE_SENT.asked"

    # A code that names the hub's certificate: that one and no other.
    pin='sha256//8a9SagiRJ0MokUynwCYcydZUN7qnb0fUbqrajHmlpjg='
    json=$(printf '{"invitation":"%s","bootstrap":["%s"],"hub_url":"https://10.0.0.5:8090","back_token":"%s","hub_pin":"%s"}' \
        "$good_invitation" "$good_bootstrap" "$good_token" "$pin")
    : >"$FAKE_SENT"
    checks=$((checks + 1))
    if ! join "$script" "$json" || ! grep -qF -- "-k --pinnedpubkey $pin" "$FAKE_SENT"; then
        fail "$os: the code's certificate is the one asked for"
    fi
    checks=$((checks + 1))
    export FAKE_OTHER_CERT=1
    if ! join "$script" "$json" || ! grep -qF "Make a new code on the hub" "$dir/out"; then
        fail "$os: another certificate is answered with what to do"
    fi
    unset FAKE_OTHER_CERT
done

echo "$checks checks, $failures failed"
[ "$failures" = 0 ]
