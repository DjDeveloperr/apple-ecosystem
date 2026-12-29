#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
for app in apple-accountd apple-hub icloud-drive; do
  test -x "target/release/$app" || { echo "Build the release workspace first." >&2; exit 1; }
done
install -d "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/scalable/apps" "$HOME/.config/systemd/user"
install -m755 target/release/{apple-accountd,apple-hub,icloud-drive} "$HOME/.local/bin/"
install -m644 packaging/*.desktop "$HOME/.local/share/applications/"
install -m644 packaging/apple-hub.svg "$HOME/.local/share/icons/hicolor/scalable/apps/"
install -m644 packaging/apple-accountd.service "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
echo "Installed Apple Hub, iCloud Drive and apple-accountd."
