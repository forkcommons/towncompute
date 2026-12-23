#!/bin/sh
# LUCID stays the engine unless hub.env says TOWNCOMPUTE_ENGINE=own, and every
# script that writes hub.env again keeps that line.
#
#   sh deploy/tests/engine-choice.test.sh
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
d=$here/..
failures=0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

check() { # label expected actual
    if [ "$2" = "$3" ]; then echo "ok - $1"; else
        echo "not ok - $1"
        echo "  expected: $2"
        echo "  actual:   $3"
        failures=$((failures + 1))
    fi
}
has() { # label count file pattern
    check "$1" "$2" "$(grep -c -- "$4" "$3" || true)"
}

# --- The starter, with pretend programs in a folder with a space -----------
app="$tmp/Town Compute"
mkdir -p "$app/bin" "$app/lucid" "$app/service"
cp "$d/towncompute-engine.sh" "$app/bin/towncompute-engine"
for program in lucid/lucidd service/towncompute-service; do
    printf '#!/bin/sh\nprintf "%%s" "%s"\nprintf " [%%s]" "$@"\n' "$program" >"$app/$program"
done
chmod +x "$app/bin/towncompute-engine" "$app/lucid/lucidd" "$app/service/towncompute-service"
run() { "$app/bin/towncompute-engine" --node-config "/a b/node.toml"; }
lucid="lucid/lucidd [--node-config] [/a b/node.toml]"
check "no setting starts LUCID" "$lucid" "$(unset TOWNCOMPUTE_ENGINE; run)"
check "an empty setting starts LUCID" "$lucid" "$(TOWNCOMPUTE_ENGINE='' run)"
check "an unknown setting starts LUCID" "$lucid" "$(TOWNCOMPUTE_ENGINE=other run)"
check "own starts our engine" \
    "service/towncompute-service [engine] [--node-config] [/a b/node.toml]" \
    "$(TOWNCOMPUTE_ENGINE=own run)"

# --- A join from before this script named LUCID itself ---------------------
conf=$tmp/bootstrap.conf
printf '[Service]\nExecStart=\nExecStart=/opt/towncompute/lucid/lucidd --mode worker --bootstrap-peer /ip4/10.0.0.1/tcp/4002\n' >"$conf"
fix=$(sed -n '/^use_engine_starter() {$/,/^}$/p' "$d/linux/towncompute-configure.sh" |
    sed "s|drop_in=.*|drop_in=$conf|")
if [ "$(uname)" = Linux ]; then
    (
        INSTALL_DIR=/opt/towncompute
        eval "$fix"
        ENGINE=
        use_engine_starter
    )
    check "with LUCID, an old join line stays as it is" \
        "ExecStart=/opt/towncompute/lucid/lucidd --mode worker --bootstrap-peer /ip4/10.0.0.1/tcp/4002" \
        "$(tail -n 1 "$conf")"
    (
        INSTALL_DIR=/opt/towncompute
        ENGINE=own
        eval "$fix"
        use_engine_starter
        use_engine_starter
    )
    check "an old join line uses the starter" \
        "ExecStart=/opt/towncompute/bin/towncompute-engine --mode worker --bootstrap-peer /ip4/10.0.0.1/tcp/4002" \
        "$(tail -n 1 "$conf")"
fi

# --- Wiring ----------------------------------------------------------------
has "linux: the unit runs the starter" 1 "$d/linux/systemd/towncompute-lucid.service" "^ExecStart=/opt/towncompute/bin/towncompute-engine "
has "linux: the package ships the starter" 1 "$d/linux/build-deb.sh" "deploy/towncompute-engine.sh"
has "macos: the job runs the starter" 1 "$d/macos/launchd/org.towncompute.lucid.plist" "exec /usr/local/towncompute/bin/towncompute-engine "
has "macos: the package ships the starter" 1 "$d/macos/build-pkg.sh" "deploy/towncompute-engine.sh"
for os in linux macos; do
    has "$os: hub and helper keep the setting" 2 "$d/$os/towncompute-configure.sh" 'echo "TOWNCOMPUTE_ENGINE=\$ENGINE"'
done
has "windows: hub and helper keep the setting" 2 "$d/windows/scripts/configure.ps1" "envLines += \$EngineLine"

if [ "$failures" -ne 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all engine choice checks passed"
