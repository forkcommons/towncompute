#!/bin/sh
# The "make this computer a helper" trigger is shipped, enabled and removed on
# Linux and macOS.
#
#   sh deploy/tests/role-wiring.test.sh
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
d=$here/..
failures=0
has() { if grep -q -- "$3" "$2"; then echo "ok - $1"; else echo "not ok - $1"; failures=$((failures + 1)); fi; }

has "linux: path unit watches the request" "$d/linux/systemd/towncompute-role.path" "^PathExists=/var/lib/towncompute/data/setup/role-request.json"
has "linux: path unit starts the service" "$d/linux/systemd/towncompute-role.path" "^Unit=towncompute-role.service"
has "linux: service runs as root" "$d/linux/systemd/towncompute-role.service" "^User=root"
has "linux: service runs the script" "$d/linux/systemd/towncompute-role.service" "^ExecStart=/opt/towncompute/bin/towncompute-apply-role"
has "linux: package ships the path unit" "$d/linux/build-deb.sh" "towncompute-role.path"
has "linux: package ships the service" "$d/linux/build-deb.sh" "towncompute-role.service"
has "linux: package ships the script" "$d/linux/build-deb.sh" "towncompute-apply-role"
has "linux: postinst enables the path unit" "$d/linux/debian/postinst" "enable towncompute-role.path"
has "linux: postinst starts the path unit" "$d/linux/debian/postinst" "start towncompute-role.path"
has "linux: prerm stops it on removal" "$d/linux/debian/prerm" "stop towncompute-role.path"
has "linux: postrm masks it" "$d/linux/debian/postrm" "mask towncompute-role.path"
has "linux: postrm purges it" "$d/linux/debian/postrm" "purge towncompute-role.path"
has "macos: job watches the request" "$d/macos/launchd/org.towncompute.role.plist" "setup/role-request.json"
has "macos: job runs the script" "$d/macos/launchd/org.towncompute.role.plist" "towncompute-apply-role"
has "macos: package ships the job" "$d/macos/build-pkg.sh" "org.towncompute.role.plist"
has "macos: package ships the script" "$d/macos/build-pkg.sh" "towncompute-apply-role"
has "macos: postinstall loads the job" "$d/macos/scripts/postinstall" "setup_role_trigger"
has "macos: uninstall removes the job" "$d/macos/uninstall.sh" "org.towncompute.role"
test -f "$d/windows/scripts/role-switch.ps1" && echo "ok - windows: role-switch.ps1 is in the scripts folder the installer copies" || { echo "not ok - windows script"; failures=$((failures + 1)); }
has "windows: build copies the whole scripts folder" "$d/windows/build.ps1" "scripts\\\\\*"

if [ "$failures" -ne 0 ]; then echo "$failures failed"; exit 1; fi
echo "all passed"
