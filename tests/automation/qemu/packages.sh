#!/bin/bash
set -euo pipefail
sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    fonts-noto-cjk fonts-noto-color-emoji fcitx5 fcitx5-modules fcitx5-mozc dbus-user-session \
    git curl unzip xz-utils fd-find ripgrep git-delta tmux zsh chafa timg mpv \
    fastfetch btop lazygit starship eza emacs-nox python3-venv nodejs chromium-headless-shell
