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
if [ "$1" = status ]; then echo 'Status: active'; cat "$FIREWALL_LOG.rules" 2>/dev/null; exit 0; fi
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

# A hub closed to this computer removes the dashboard rules TownCompute made,
# and not a 443 rule that was there before (a proxy's).
printf '443/tcp                    ALLOW       Anywhere\n' >"$FIREWALL_LOG.rules"
: >"$FIREWALL_LOG"
sync_dashboard_ports "$tmp/ports" 8090 8090 443 8443
check "an open hub opens its ports" \
    "ufw allow 8090/tcp
ufw allow 443/tcp
ufw allow 8443/tcp" "$(cat "$FIREWALL_LOG")"
check "it notes the rules it made" "8090 8443" "$(tr '\n' ' ' <"$tmp/ports" | sed 's/ *$//')"
printf '8090/tcp ALLOW Anywhere\n8443/tcp ALLOW Anywhere\n443/tcp ALLOW Anywhere\n' >"$FIREWALL_LOG.rules"
sync_dashboard_ports "$tmp/ports" 8090 8090 443 8443
check "a second run keeps the note" "8090 8443" "$(tr '\n' ' ' <"$tmp/ports" | sed 's/ *$//')"
: >"$FIREWALL_LOG"
sync_dashboard_ports "$tmp/ports" 8090
check "a closed hub removes its own rules only" \
    "ufw delete allow 8090/tcp
ufw delete allow 8443/tcp" "$(cat "$FIREWALL_LOG")"
check "the note is gone" no "$([ -e "$tmp/ports" ] && echo yes || echo no)"
rm -f "$FIREWALL_LOG.rules"

# A changed port: the one noted before is closed again.
printf '8090/tcp ALLOW Anywhere\n8443/tcp ALLOW Anywhere\n' >"$FIREWALL_LOG.rules"
printf '8090\n8443\n' >"$tmp/ports"
: >"$FIREWALL_LOG"
sync_dashboard_ports "$tmp/ports" 8090 8090 443 9443
check "a port not wanted any more is closed" 1 "$(grep -c 'delete allow 8443/tcp' "$FIREWALL_LOG")"
check "the note follows" "443 8090 9443" "$(tr '\n' ' ' <"$tmp/ports" | sed 's/ *$//')"
# The administrator's deny rule wins, and the run says so.
printf '443/tcp                    DENY        Anywhere\n' >"$FIREWALL_LOG.rules"
rm -f "$tmp/ports"
: >"$FIREWALL_LOG"
said=$(sync_dashboard_ports "$tmp/ports" 8090 8090 443)
check "a denied port is not opened" 0 "$(grep -c 'allow 443/tcp' "$FIREWALL_LOG")"
case "$said" in *"denies port 443"*) told=yes ;; *) told=no ;; esac
check "the run says the port is denied" yes "$told"
check "a denied port is not noted as ours" 0 "$(grep -c '^443$' "$tmp/ports")"
rm -f "$FIREWALL_LOG.rules" "$tmp/ports"
# A deny for one address, or for outgoing traffic, keeps no port closed.
printf '443/tcp                    DENY        10.0.0.7\n443/tcp                    DENY OUT    Anywhere\n' \
    >"$FIREWALL_LOG.rules"
: >"$FIREWALL_LOG"
sync_dashboard_ports "$tmp/ports" 8090 8090 443 >/dev/null
check "a narrower deny rule does not keep the port closed" 1 "$(grep -c 'allow 443/tcp' "$FIREWALL_LOG")"
rm -f "$FIREWALL_LOG.rules" "$tmp/ports"

# With no firewall on, nothing was made, so nothing is noted.
mv "$tmp/bin/ufw" "$tmp/ufw.off"
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/firewall-cmd"
printf '#!/bin/sh\necho "Status: inactive"\n' >"$tmp/bin/ufw"
chmod +x "$tmp/bin/firewall-cmd" "$tmp/bin/ufw"
sync_dashboard_ports "$tmp/ports" 8090 8090 443
check "no firewall, no note" no "$([ -e "$tmp/ports" ] && echo yes || echo no)"
# What was noted before stays noted: nothing can be removed now.
printf '8090\n8443\n' >"$tmp/ports"
sync_dashboard_ports "$tmp/ports" 8090 8090 443
check "no firewall keeps the old ports noted" "8090 8443" "$(tr '\n' ' ' <"$tmp/ports" | sed 's/ *$//')"
sync_dashboard_ports "$tmp/ports" 8090
check "also when the hub closes" "8090 8443" "$(tr '\n' ' ' <"$tmp/ports" | sed 's/ *$//')"
rm -f "$tmp/ports"
rm -f "$tmp/bin/firewall-cmd"
mv "$tmp/ufw.off" "$tmp/bin/ufw"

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
