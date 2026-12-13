#!/usr/bin/env bash
# Cache OS dependencies in a networked guest. No bcon installation is retained.
set -euo pipefail
. /etc/os-release
common=(git-core kbd python3 tar eza libsixel-utils fcitx5)
case "$ID" in
    fedora)
        dnf -y --setopt=install_weak_deps=False install "${common[@]}" fcitx5-mozc \
            google-noto-sans-cjk-jp-fonts google-noto-color-emoji-fonts ;;
    opensuse-leap|opensuse-tumbleweed)
        engine=fcitx5-mozc
        if [[ $ID == opensuse-leap ]]; then engine=fcitx5-anthy; fi
        zypper -n install --no-recommends "${common[@]}" "$engine" polkit chafa \
            google-noto-sans-cjk-fonts google-noto-coloremoji-fonts ;;
    *) exit 1 ;;
esac
touch /etc/cloud/cloud-init.disabled
