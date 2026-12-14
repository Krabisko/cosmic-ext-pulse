#!/bin/bash
# Installs Pulse for the current user only (no root): binaries to ~/.local/bin, desktop entries, icons, the D-Bus activation file
# and the systemd user service. Run from the repository after `cargo build --release`.
#   packaging/install-local.sh            install
#   packaging/install-local.sh --remove   remove everything this script installed
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
bin=${XDG_BIN_HOME:-$HOME/.local/bin}
data=${XDG_DATA_HOME:-$HOME/.local/share}
cfg=${XDG_CONFIG_HOME:-$HOME/.config}
files=(
  "$bin/pulse-desktop" "$bin/pulse-applet" "$bin/pulsed"
  "$data/applications/com.krabisko.PulseDesktop.desktop" "$data/applications/com.krabisko.PulseApplet.desktop"
  "$data/icons/hicolor/scalable/apps/com.krabisko.PulseDesktop.svg" "$data/icons/hicolor/symbolic/apps/com.krabisko.PulseDesktop-symbolic.svg"
  "$data/dbus-1/services/com.krabisko.PulseDesktop.service" "$cfg/systemd/user/pulsed.service"
)
if [ "${1:-}" = "--remove" ]; then
  systemctl --user disable --now pulsed.service 2>/dev/null || true
  for f in "${files[@]}"; do rm -f "$f"; done
  systemctl --user daemon-reload 2>/dev/null || true
  echo "Removed. Your machines and history in $data/homelab-pulse-desktop were kept."
  exit 0
fi
for b in pulse-desktop pulse-applet pulsed; do [ -x "$root/target/release/$b" ] || { echo "Build first: cargo build --release ($b is missing)"; exit 1; }; done
install -Dm755 "$root/target/release/pulse-desktop" "$bin/pulse-desktop"
install -Dm755 "$root/target/release/pulse-applet" "$bin/pulse-applet"
install -Dm755 "$root/target/release/pulsed" "$bin/pulsed"
# Absolute paths: the panel and the launcher may not have ~/.local/bin in their PATH.
sed "s|^Exec=pulse-desktop|Exec=$bin/pulse-desktop|" "$here/com.krabisko.PulseDesktop.desktop" | install -Dm644 /dev/stdin "$data/applications/com.krabisko.PulseDesktop.desktop"
sed "s|^Exec=pulse-applet|Exec=$bin/pulse-applet|" "$here/com.krabisko.PulseApplet.desktop" | install -Dm644 /dev/stdin "$data/applications/com.krabisko.PulseApplet.desktop"
install -Dm644 "$here/icons/com.krabisko.PulseDesktop.svg" "$data/icons/hicolor/scalable/apps/com.krabisko.PulseDesktop.svg"
install -Dm644 "$here/icons/com.krabisko.PulseDesktop-symbolic.svg" "$data/icons/hicolor/symbolic/apps/com.krabisko.PulseDesktop-symbolic.svg"
sed "s|/usr/bin/pulsed|$bin/pulsed|" "$here/com.krabisko.PulseDesktop.service" | install -Dm644 /dev/stdin "$data/dbus-1/services/com.krabisko.PulseDesktop.service"
sed "s|/usr/bin/pulsed|$bin/pulsed|" "$here/pulsed.service" | install -Dm644 /dev/stdin "$cfg/systemd/user/pulsed.service"
systemctl --user daemon-reload
gtk-update-icon-cache -q "$data/icons/hicolor" 2>/dev/null || true
echo "Installed. Start the service now and at every login with:  systemctl --user enable --now pulsed.service"
echo "Then add the Pulse applet from COSMIC Settings > Desktop > Panel > Configure panel applets."
