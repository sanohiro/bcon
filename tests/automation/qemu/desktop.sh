#!/bin/bash
# Launched from the guest's logind seat. Weston starts the Wayland client.
set -eu
cd "$HOME"
term=$(cat comparison)
export GDK_BACKEND=wayland
if [[ ! -f virgl ]]; then export LIBGL_ALWAYS_SOFTWARE=1; fi
if [[ ${1:-} != client ]]; then
    mkdir -p .local/share/fonts
    cp mono.ttf .local/share/fonts/
    fc-cache .local/share/fonts
    fc-match 'DejaVuSansM Nerd Font Mono'
    python3 -m http.server 8765 --bind 127.0.0.1 --directory images >http.log 2>&1 &
    if [[ $term != bcon ]]; then
        shell=kiosk-shell.so
        # WezTerm 20240203 waits forever for its first frame in kiosk-shell.
        [[ $term != wezterm ]] || shell=desktop-shell.so
        exec weston -B drm --shell="$shell" --renderer=gl --idle-time=0 --current-mode --no-config -- /bin/bash "$HOME/desktop.sh" client
    fi
fi
export SHELL=/bin/bash
if [[ $term != bcon ]]; then
    export XDG_SESSION_TYPE=wayland
    touch need-pointer
    until test -e pointer-ready; do sleep .05; done
fi
fcitx5 -d >fcitx.log 2>&1
echo $$ >terminal.pid
font='DejaVuSansM Nerd Font Mono'
cmd="$HOME/compare_worker.py"
if [[ $term == bcon && -x ./startup-launch ]]; then
    export SHELL="$cmd" RUST_LOG=info
    mkfifo launch.fifo
    while true; do
        touch waiting
        read -r bin cache trace <launch.fifo
        rm waiting
        export MESA_SHADER_CACHE_DIR="$HOME/$cache"
        export BCON_STARTUP_TIMING="$trace"
        ./startup-launch "./$bin" --backend=seatd >terminal.pid 2>run.log || exit 1
    done
fi
if [[ $term == bcon && -f warm ]]; then
    SHELL="$cmd" RUST_LOG=info ./bcon --backend=seatd
    rm warm
fi
mkfifo launch.fifo
read -r _ <launch.fifo
python3 -c 'import time; print(time.monotonic_ns())' >launch.ns
case $term in
    bcon)
        export SHELL="$cmd" RUST_LOG=info
        if [[ -f key-timing ]]; then export BCON_LATENCY=1; fi
        if [[ -f frame-timing ]]; then export BCON_FRAME_TIMING=1; fi
        if [[ -f startup-timing ]]; then export BCON_STARTUP_TIMING=1; fi
        if [[ -f video-timing ]]; then export BCON_VIDEO_TIMING=1; fi
        exec ./bcon --backend=seatd ;;
    rio)
        mkdir -p .config/rio
        cat >.config/rio/config.toml <<TOML
margin = [8]
line-height = 1.05
[window]
colorspace = "display-p3"
[fonts]
family = "$font"
size = 16.5
[navigation]
mode = "Plain"
[colors]
background = "#000000"
foreground = "#ffffff"
[renderer]
backend = "Vulkan"
TOML
        for icd in /usr/share/vulkan/icd.d/lvp_icd*.json; do
            if [[ -f $icd ]]; then export VK_DRIVER_FILES="$icd"; break; fi
        done
        exec rio -e "$cmd" ;;
    tabby)
        mkdir -p .config/tabby
        cat >.config/tabby/config.yaml <<YAML
version: 8
enableWelcomeTab: false
enableAnalytics: false
recoverTabs: false
appearance:
  tabsLocation: bottom
terminal:
  profile: local:probe
  font: "$font"
  fontSize: 16.61
  linePadding: 0.5
  frontend: xterm
  minimumContrastRatio: 1
  background: colorScheme
  colorScheme:
    name: Probe
    background: '#000000'
    foreground: '#ffffff'
profiles:
  - id: local:probe
    type: local
    name: Probe
    options:
      command: "$cmd"
      cwd: "$HOME"
YAML
        exec ./opt/Tabby/tabby --ozone-platform=wayland ;;
    foot)
        if [[ -x "$HOME/foot-build/foot" ]]; then
            export TERMINFO="$HOME/foot-build"
            exec "$HOME/foot-build/foot" -o pad=8x8 -o line-height=20px -f "$font:size=12" \
                -o colors-dark.background=000000 -o colors-dark.foreground=ffffff "$cmd"
        fi
        exec foot -o pad=8x8 -o line-height=20px -f "$font:size=12" -o colors.background=000000 -o colors.foreground=ffffff "$cmd" ;;
    alacritty)
        exec alacritty -o window.padding.x=8 -o window.padding.y=8 -o font.offset.y=1 -o "font.normal.family='$font'" -o 'font.size=12.0' \
            -o "colors.primary.background='#000000'" -o "colors.primary.foreground='#ffffff'" -e "$cmd" ;;
    kitty)
        if [[ -x "$HOME/kitty-build/bin/kitty" ]]; then
            export PATH="$HOME/kitty-build/bin:$PATH"
        fi
        extra=()
        # The VT audit sends Ctrl+Shift+/ which opens scrollback search.
        if [[ -e audit-kitty ]]; then extra=(-o clear_all_shortcuts=yes); fi
        exec kitty --config NONE "${extra[@]}" -o linux_display_server=wayland -o "font_family=$font" -o font_size=12 -o hide_window_decorations=yes -o background=#000000 -o foreground=#ffffff "$cmd" ;;
    ghostty)
        export GTK_IM_MODULE=fcitx
        exec ghostty --gtk-single-instance=false --window-decoration=false --font-family="$font" --font-size=12 --background=000000 --foreground=ffffff --shell-integration=none -e "$cmd" ;;
    wezterm)
        cat >compare.lua <<'LUA'
local w = require 'wezterm'
return {font=w.font('DejaVuSansM Nerd Font Mono'), font_size=12, dpi=96,
 enable_wayland=true, enable_tab_bar=false, window_decorations='NONE',
 front_end='OpenGL', check_for_updates=false, colors={foreground='#ffffff',background='#000000'}}
LUA
        export LD_PRELOAD=/lib/x86_64-linux-gnu/libwayland-egl.so.1:/lib/x86_64-linux-gnu/libxkbcommon.so.0
        exec ./squashfs-root/usr/bin/wezterm-gui --config-file "$HOME/compare.lua" start --always-new-process -- "$cmd" ;;
esac
