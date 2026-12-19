#!/bin/bash
# Executed via SSH in a disposable guest.
set -eu

start_login() {
    sudo mkdir -p /run/systemd/system/getty@tty2.service.d
    sudo tee /run/systemd/system/getty@tty2.service.d/test.conf >/dev/null <<'UNIT'
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin tester --noclear %I linux
Restart=no
UNIT
    sudo systemctl daemon-reload
    sudo chvt 2
    sudo systemctl restart getty@tty2
}

if [[ ${1:-} == minimal ]]; then
    cat > .bcon-smoke <<'SHELL'
#!/bin/bash
printf '\033[48;2;0;160;0mbcon minimal console\033[0m\n'
touch "$HOME/minimal-ready"
read -r line
printf '%s\n' "$line" > "$HOME/minimal-result"
SHELL
    chmod +x .bcon-smoke
    cat >> .bash_profile <<'PROFILE'
if [[ $(tty) == /dev/tty2 && -x "$HOME/.bcon-smoke" ]]; then
    exec env SHELL="$HOME/.bcon-smoke" bcon 2>bcon.log
fi
PROFILE
    start_login
    exit
fi

if [[ ${1:-} == unit ]]; then
    cat > .bash_profile <<'PROFILE'
if [[ $(tty) == /dev/tty2 ]]; then
    exec env LIBSEAT_BACKEND=logind ./unit test_open_session --ignored >bcon.log 2>&1
fi
PROFILE
    start_login
    exit
fi

if [[ ${1:-} == installed ]]; then
    ln -s /usr/bin/bcon bcon
    mkdir -p .config/nvim/lua/plugins
else
    chmod +x bcon
fi
chmod +x worker.py
mkdir -p images repo .config/lazygit .config/zellij
if [[ ${1:-} != installed ]]; then
    sed -i 's|main = "DejaVu Sans Mono"|main = "/home/tester/mono.ttf"|' .config/bcon/config.toml
fi
if [[ ! -f comparison && ${1:-} != installed ]]; then
    cat >>.config/bcon/config.toml <<'KEYS'
[keybinds]
previous_prompt = "ctrl+shift+pageup"
next_prompt = "ctrl+shift+pagedown"
copy_last_output = "ctrl+shift+o"
copy_url = "ctrl+shift+g"
copy_path = "ctrl+shift+b"
paste_single_line = "ctrl+shift+e"
KEYS
fi
echo 'return {{ "saghen/blink.cmp", opts = { fuzzy = { implementation = "lua" } } }}' >.config/nvim/lua/plugins/fuzzy.lua
cp colors.png reverse.png images/
# Keep Yazi permission labels independent of the host umask.
chmod 0644 images/colors.png images/reverse.png
echo "preview text" >images/notes.txt
echo '<body style="background:#ed5b3f"><form action="done.html"><input name="query"></form></body>' > images/index.html
echo '<body style="background:#2396dc">submitted</body>' > images/done.html
echo 'gui:
  showBottomLine: false
  showRandomTip: false
  showListFooter: false
  showCommandLog: false
disableStartupPopups: true
update:
  method: never' > .config/lazygit/config.yml
echo 'show_startup_tips false
show_release_notes false' > .config/zellij/config.kdl
git -C repo init -q -b master
echo before >repo/sample
git -C repo add sample
git -C repo -c user.name=test -c user.email=test@example.invalid commit -qm fixture
echo after >repo/sample
git -C repo diff >change.diff

cat > .bash_profile <<'PROFILE'
if [[ $(tty) == /dev/tty2 ]]; then
    export LANG=C.UTF-8 SHELL="$HOME/worker.py" LIBSEAT_BACKEND=logind
    export PATH="$HOME/.local/bin:$PATH"
    if [[ -f comparison ]]; then
        exec bash desktop.sh >bcon.log 2>&1
    fi
    if [[ -x /usr/bin/fcitx5 ]]; then
        fcitx5 -d >fcitx.log 2>&1
    fi
    export RUST_LOG=info,bcon::terminal::parser=trace,bcon::drm::cursor=debug
    python3 -m http.server 8765 --bind 127.0.0.1 --directory "$HOME/images" >http.log 2>&1 &
    echo $$ > bcon.pid
    exec "$HOME/bcon" --backend=seatd 2> bcon.log
fi
PROFILE
start_login
