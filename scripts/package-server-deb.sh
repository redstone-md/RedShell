#!/usr/bin/env bash
# Builds the redshell-server .deb from an already built binary:
#   scripts/package-server-deb.sh <binary> <version> <debian arch> <output.deb>
# It installs /usr/bin/redshell-server, the per-user systemd unit
# redshell-server@.service and the docs. Nothing starts by itself: the
# server is enabled per user with `systemctl enable --now redshell-server@<user>`.
set -euo pipefail

if [ $# -ne 4 ]; then
  echo "usage: $0 <binary> <version> <debian arch> <output.deb>" >&2
  exit 2
fi
binary=$1 version=$2 arch=$3 out=$4
root=$(cd "$(dirname "$0")/.." && pwd)
stage=$(mktemp -d)
chmod 755 "$stage"
trap 'rm -rf "$stage"' EXIT

install -Dm755 "$binary" "$stage/usr/bin/redshell-server"
install -Dm644 "$root/packaging/server/redshell-server@.service" "$stage/lib/systemd/system/redshell-server@.service"
install -Dm644 "$root/docs/REMOTE.md" "$stage/usr/share/doc/redshell-server/REMOTE.md"
install -Dm644 "$root/LICENSE" "$stage/usr/share/doc/redshell-server/copyright"

mkdir -p "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: redshell-server
Version: $version
Architecture: $arch
Maintainer: RedShell developers <noreply@github.com>
Homepage: https://github.com/redstone-md/RedShell
Section: net
Priority: optional
Depends: libc6 (>= 2.35)
Installed-Size: $(du -sk "$stage/usr" "$stage/lib" | awk '{s += $1} END {print s}')
Description: Headless RedShell: terminal and agent sessions for the desktop and phones
 redshell-server keeps shells, coding agents and SSH sessions running on an
 always-on machine. The RedShell desktop attaches to them, and phones use the
 RedShell Remote web app it serves. Enable it per user with
 systemctl enable --now redshell-server@USER.
CONTROL
cat > "$stage/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ] && [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
  # Restart the instances that were running, so an upgrade takes effect.
  for unit in $(systemctl list-units --plain --no-legend 'redshell-server@*.service' 2>/dev/null | awk '{print $1}'); do
    systemctl try-restart "$unit" >/dev/null 2>&1 || true
  done
fi
POSTINST
cat > "$stage/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
fi
POSTRM
chmod 755 "$stage/DEBIAN/postinst" "$stage/DEBIAN/postrm"

dpkg-deb --root-owner-group --build "$stage" "$out" >/dev/null
echo "$out"
