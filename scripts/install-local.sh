#!/usr/bin/env bash
# Builds the local package from the committed main branch, installs it (pacman asks for your sudo
# password) and moves the running daemon onto it. Run it again after new commits.
set -euo pipefail
cd "$(dirname "$0")/../packaging/local"

makepkg --syncdeps --install --force

# After a development install: its linked unit and cargo binary would shadow the package's.
if [ -L "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/poorigator.service" ]; then
    systemctl --user disable --now poorigator
fi
if [ -x "$HOME/.cargo/bin/poorigator" ]; then
    cargo uninstall poorigator
fi
systemctl --user daemon-reload
systemctl --user enable poorigator
systemctl --user restart poorigator
echo "Installed $(pacman -Q poorigator-git). The daemon runs the new version; reopen the window."
