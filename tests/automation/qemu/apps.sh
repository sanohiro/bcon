#!/bin/bash
# Provision the tester's home in a networked overlay. Runtime tests are offline.
set -euo pipefail
export PATH="$HOME/.local/bin:$PATH"
mkdir -p .local/bin .config/fcitx5 .config/bcon .casty
tar xzf nvim.tar.gz
ln -sf "$HOME/nvim-linux-x86_64/bin/nvim" .local/bin/nvim
unzip -oq yazi.zip
install -m755 yazi-x86_64-unknown-linux-musl/{yazi,ya} .local/bin/
tar xzf zellij.tar.gz -C .local/bin zellij
gzip -dc tree.gz >.local/bin/tree-sitter
chmod +x .local/bin/tree-sitter
ln -sf "$HOME/casty/node_modules/.bin/casty" .local/bin/casty
ln -sf /usr/bin/fdfind .local/bin/fd
echo '{"headlessShellPath":"/usr/bin/chromium-headless-shell","transport":"inline"}' >.casty/config.json
python3 -m venv .ucs
if [[ -d wheels ]]; then
    .ucs/bin/pip install --no-index --find-links=wheels ucs-detect
else
    .ucs/bin/pip install ucs-detect==2.3.13
fi
ln -sf "$HOME/.ucs/bin/ucs-detect" .local/bin/ucs-detect
cat >.config/bcon/config.toml <<'CONFIG'
[terminal]
ime = true
[font]
main = "DejaVu Sans Mono"
cjk = "Noto Sans CJK JP"
emoji = "Noto Color Emoji"
CONFIG
cat >.config/fcitx5/profile <<'PROFILE'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=mozc

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=mozc
Layout=

[GroupOrder]
0=Default
PROFILE
if [[ ! -d .config/nvim ]]; then
    git clone --depth 1 https://github.com/LazyVim/starter .config/nvim
fi
sed -i 's/enabled = true, -- check for plugin updates/enabled = false, -- check for plugin updates/' .config/nvim/lua/config/lazy.lua
cat >.config/nvim/lua/plugins/offline.lua <<'LUA'
return {
  { "nvim-treesitter/nvim-treesitter", opts = function(_, opts) opts.ensure_installed = {} end },
  { "mason-org/mason.nvim", opts = function(_, opts) opts.ensure_installed = {} end },
}
LUA
nvim --headless '+Lazy! install' +qa
if [[ ! -d .config/emacs ]]; then
    git clone --depth 1 https://github.com/doomemacs/doomemacs .config/emacs
fi
mkdir -p .config/doom
echo '(doom! :ui doom :editor (evil +everywhere) :config (default +bindings))' >.config/doom/init.el
.config/emacs/bin/doom --force install --no-env --no-config
for app in casty chromium-headless-shell yazi chafa timg mpv img2sixel fastfetch btop lazygit zellij starship eza ucs-detect ls rg delta tmux nvim zsh bash emacs fcitx5; do
    command -v "$app"
done
