#!/bin/sh
# A helper conversion must stop only the PostgreSQL units this package enabled,
# and a hub must open its dashboard, HTTPS and peer ports when a distribution
# firewall is on. Runs with fake systemctl/ufw/firewall-cmd on PATH.
#
#   sh deploy/tests/linux-units.test.sh

set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../linux/towncompute-units.sh"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"
failures=0

check() {
    label=$1
    expected=$2
    actual=$3
    if [ "$actual" = "$expected" ]; then
        echo "ok - $label"
    else
        echo "not ok - $label"
        echo "  expected: $expected"
        echo "  actual:   $actual"
        failures=$((failures + 1))
    fi
}

cat >"$tmp/bin/systemctl" <<'EOF'
#!/bin/sh
echo "$*" >>"$SYSTEMCTL_LOG"
EOF
chmod +x "$tmp/bin/systemctl"

cat >"$tmp/bin/ufw" <<'EOF'
#!/bin/sh
if [ "$1" = status ]; then echo 'Status: active'; exit 0; fi
echo "ufw $*" >>"$FIREWALL_LOG"
EOF
chmod +x "$tmp/bin/ufw"

PATH="$tmp/bin:$PATH"
export PATH
SYSTEMCTL_LOG=$tmp/systemctl.log
FIREWALL_LOG=$tmp/firewall.log
export SYSTEMCTL_LOG FIREWALL_LOG

# --- OPS-4: only the recorded units are stopped -----------------------------
: >"$SYSTEMCTL_LOG"
record_postgres_units "$tmp/units" postgresql.service postgresql@16-main.service
stop_recorded_postgres_units "$tmp/units"
recorded=$(tr '\n' ' ' <"$tmp/units" | sed 's/ *$//')
check "the hub run records the units it enabled" \
    "postgresql.service postgresql@16-main.service" "$recorded"
check "helper conversion stops exactly the recorded units" \
    "disable postgresql.service
stop postgresql.service
disable postgresql@16-main.service
stop postgresql@16-main.service" "$(cat "$SYSTEMCTL_LOG")"
if grep -q 'postgresql@15-other' "$SYSTEMCTL_LOG"; then
    check "an unrelated cluster is untouched" "untouched" "touched"
else
    check "an unrelated cluster is untouched" "untouched" "untouched"
fi

# No record (an install from an older version): stop nothing.
: >"$SYSTEMCTL_LOG"
if stop_recorded_postgres_units "$tmp/missing-units"; then
    rc=0
else
    rc=1
fi
check "no record means nothing is stopped" "1|" "$rc|$(cat "$SYSTEMCTL_LOG")"

# --- OPS-5: the hub opens the dashboard, HTTPS and peer ports ---------------
: >"$FIREWALL_LOG"
open_tcp_ports 8090 4002 443
check "the hub opens its dashboard, HTTPS and peer ports" \
    "ufw allow 8090/tcp
ufw allow 4002/tcp
ufw allow 443/tcp" "$(cat "$FIREWALL_LOG")"

# A helper opens only the peer port.
: >"$FIREWALL_LOG"
open_tcp_ports 4002
check "a helper opens only the peer port" "ufw allow 4002/tcp" "$(cat "$FIREWALL_LOG")"

# purge removes the same rules.
: >"$FIREWALL_LOG"
close_tcp_ports 8090 4002 443
check "purge closes the dashboard, HTTPS and peer ports" \
    "ufw delete allow 8090/tcp
ufw delete allow 4002/tcp
ufw delete allow 443/tcp" "$(cat "$FIREWALL_LOG")"

# --- firewalld --------------------------------------------------------------
mkdir -p "$tmp/firewalld"
cat >"$tmp/firewalld/firewall-cmd" <<'EOF'
#!/bin/sh
case "$1" in
--state) exit 0 ;;
--reload) echo "reload" >>"$FIREWALL_LOG" ;;
*) echo "firewall-cmd $*" >>"$FIREWALL_LOG" ;;
esac
EOF
chmod +x "$tmp/firewalld/firewall-cmd"
rm -f "$tmp/bin/ufw"
PATH="$tmp/firewalld:$PATH"
export PATH
: >"$FIREWALL_LOG"
open_tcp_ports 8090 4002 443
check "firewalld receives the hub ports" \
    "firewall-cmd --permanent --add-port=8090/tcp
firewall-cmd --permanent --add-port=4002/tcp
firewall-cmd --permanent --add-port=443/tcp
reload" "$(cat "$FIREWALL_LOG")"

exit "$failures"
