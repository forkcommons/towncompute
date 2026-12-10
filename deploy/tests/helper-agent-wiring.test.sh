#!/bin/sh
# The helper update agent is wired in on all three systems, and nothing in a
# package script can stop an agent that is installing an upgrade.
#
#   sh deploy/tests/helper-agent-wiring.test.sh
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
d=$here/..
failures=0

has() { # label file pattern
    if grep -q -- "$3" "$2"; then echo "ok - $1"; else echo "not ok - $1"; failures=$((failures + 1)); fi
}
lacks() { # label file pattern
    if grep -q -- "$3" "$2"; then echo "not ok - $1"; failures=$((failures + 1)); else echo "ok - $1"; fi
}

# Linux
has "linux: the service runs the agent as root" "$d/linux/systemd/towncompute-helper-agent.service" "^ExecStart=/opt/towncompute/service/towncompute-service helper-agent"
has "linux: the service is a one-shot" "$d/linux/systemd/towncompute-helper-agent.service" "^Type=oneshot"
has "linux: the timer starts 5 minutes after boot" "$d/linux/systemd/towncompute-helper-agent.timer" "^OnBootSec=5min"
has "linux: the timer repeats every 15 minutes" "$d/linux/systemd/towncompute-helper-agent.timer" "^OnUnitActiveSec=15min"
has "linux: the package ships the service" "$d/linux/build-deb.sh" "towncompute-helper-agent.service"
has "linux: the package ships the timer" "$d/linux/build-deb.sh" "towncompute-helper-agent.timer"
has "linux: a helper enables the timer" "$d/linux/towncompute-configure.sh" "enable --now towncompute-helper-agent.timer"
has "linux: a hub disables the timer" "$d/linux/towncompute-configure.sh" "disable --now towncompute-helper-agent.timer"
has "linux: configure keeps the hub address" "$d/linux/towncompute-configure.sh" "TOWNCOMPUTE_HUB_URL=\$HUB_URL"
for f in towncompute-configure.sh debian/postinst debian/prerm debian/postrm; do
    lacks "linux: $f never restarts or stops the agent service" "$d/linux/$f" "\(restart\|stop\)[^|]* towncompute-helper-agent.service"
done

# macOS
has "macos: the job runs every 900 seconds" "$d/macos/launchd/org.towncompute.helper-agent.plist" "<integer>900</integer>"
has "macos: the job runs at load" "$d/macos/launchd/org.towncompute.helper-agent.plist" "RunAtLoad"
has "macos: the job runs the agent" "$d/macos/launchd/org.towncompute.helper-agent.plist" "<string>helper-agent</string>"
has "macos: the package ships the job" "$d/macos/build-pkg.sh" "org.towncompute.helper-agent.plist"
has "macos: a helper loads the job" "$d/macos/towncompute-configure.sh" "helper_agent_on"
has "macos: a hub unloads the job" "$d/macos/towncompute-configure.sh" "helper_agent_off"
has "macos: configure keeps the hub address" "$d/macos/towncompute-configure.sh" "TOWNCOMPUTE_HUB_URL=\$HUB_URL"
has "macos: uninstall removes the job" "$d/macos/uninstall.sh" "org.towncompute.helper-agent"

# Windows
has "windows: a helper registers the task" "$d/windows/scripts/configure.ps1" "Register-ScheduledTask -TaskName \$AgentTaskName"
has "windows: a hub removes the task" "$d/windows/scripts/configure.ps1" "Unregister-ScheduledTask -TaskName \$AgentTaskName"
has "windows: the task runs every 15 minutes as SYSTEM" "$d/windows/scripts/configure.ps1" "RepetitionInterval (New-TimeSpan -Minutes 15)"
has "windows: configure keeps the hub address" "$d/windows/scripts/configure.ps1" "TOWNCOMPUTE_HUB_URL"
has "windows: uninstall removes the task" "$d/windows/scripts/uninstall.ps1" "TownComputeHelperAgent"
has "windows: join saves the hub address" "$d/windows/scripts/hubctl.ps1" "TOWNCOMPUTE_HUB_URL"

# Join scripts
for os in linux macos; do
    has "$os: join saves the hub address" "$d/$os/towncompute-join.sh" "TOWNCOMPUTE_HUB_URL"
done

if [ "$failures" -ne 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all helper agent wiring checks passed"
