#!/bin/bash
# Runs as tester in a disposable networked Arch cloud guest.
set -euo pipefail
sudo pacman -Syu --noconfirm --needed base-devel
cd aur
makepkg --syncdeps --install --noconfirm
pacman -Q bcon mesa fontconfig
command -v fc-cache
sudo pacman -S --needed --noconfirm git python eza chafa dbus fcitx5 fcitx5-mozc \
    ttf-dejavu noto-fonts-cjk noto-fonts-emoji ttf-dejavu-nerd
sudo touch /etc/cloud/cloud-init.disabled
