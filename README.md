# bcon

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![CI](https://github.com/sanohiro/bcon/actions/workflows/ci.yml/badge.svg)](https://github.com/sanohiro/bcon/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/sanohiro/bcon)](https://github.com/sanohiro/bcon/releases/latest)

GPU-accelerated terminal emulator for Linux console (TTY) — no X11/Wayland required.

**[Documentation](docs/)** · **[Installation](docs/installation.md)** · **[Configuration](docs/configuration.md)** · **[Japanese](README.ja.md)**

- **GPU-rendered text** — OpenGL ES via DRM/KMS for sharp, smooth rendering
- **Sixel & Kitty graphics** — display images directly in your terminal
- **Built-in panes & tabs** — no tmux needed, no graphics passthrough issues
- **Japanese input** — fcitx5 integration via D-Bus, works on bare console

![bcon — Claude Code, yazi with image preview, and vim running in split panes on Linux TTY](demo/screenshot-split-panes.png)

[Performance measurements](docs/performance.md) · [Development checklist (Japanese)](docs/roadmap.ja.md)

## Why bcon?

AI coding tools (Claude Code, Codex, Gemini CLI) have transformed development workflows. We spend less time in VSCode and more time in the terminal.

Look around — the only thing running on your X11/Wayland session might be a terminal emulator. So why not skip the desktop entirely?

**bcon** is the answer. It brings the modern terminal experience of Ghostty or Alacritty directly to the Linux console. GPU acceleration, True Color, Sixel/Kitty graphics, Japanese input — no X11 required.

### What bcon does

bcon includes **built-in split panes and tabs** — no need for tmux or screen for basic multiplexing. This is important because terminal multiplexers often break Kitty graphics protocol passthrough, defeating bcon's image rendering capabilities.

**Enjoy your CLI life.**

| | Real TTY | GPU accel | Kitty graphics | IME | Split panes |
|---|:---:|:---:|:---:|:---:|:---:|
| **bcon** | Yes | Yes | Yes | Yes | Built-in |
| kitty / alacritty / ghostty | No (needs X11/Wayland) | Yes | Varies | Desktop IME | Varies |
| tmux / screen | Yes | No | Passthrough issues | N/A | Yes |

## Demo

### Script & Basic Features

https://github.com/user-attachments/assets/8576c907-1f7b-4582-8eb8-de04a853b604

### Real-World Usage (yazi, btop, Claude Code, etc.)

https://github.com/user-attachments/assets/ebff498c-25b7-4662-8750-8d6e35661963

[Watch a 15-second excerpt as an animated GIF](https://raw.githubusercontent.com/sanohiro/bcon/main/demo/terminal-trove.gif)

## Features

### Rendering
- **GPU Rendering**: OpenGL ES via DRM/KMS + EGL + GBM
- **Sharp Text**: Pixel-aligned glyph rendering
- **True Color**: Full 24-bit color support
- **Ligatures**: Font ligature support (requires a ligature font — see [Recommended Fonts](docs/configuration.md#recommended-fonts))
- **Emoji**: Color emoji rendering (Noto Color Emoji, COLRv1)
- **Powerline**: Pixel-perfect Powerline/Nerd Font glyphs
- **HiDPI Scaling**: Configurable display scale (1.0x - 2.0x)
- **HDR Detection**: Automatic HDR capability detection from EDID

### Graphics
- **Sixel Graphics**: Display images and video in terminal
- **Kitty Graphics Protocol** supports fast local file transfer in the login console and direct image transfer over SSH. [Image transfer permissions](docs/configuration.md#clipboard-and-image-permissions)
- **[Video playback with mpv](#video-playback-with-mpv)** uses Kitty graphics and optionally shared memory for local videos.

### Terminal
- **Scrollback**: Configurable scrollback buffer (default: 10,000 lines)
- **Mouse support** includes text selection, side buttons, and vertical and horizontal scrolling in applications that enable mouse tracking. [Mouse controls](docs/keybinds.md#mouse-controls)
- **Touchpad Support**: Tap-to-click, natural scroll, disable-while-typing (via libinput)
- **Touchpad Gestures**: Pinch-to-zoom font size, 3-finger swipe for tab switching
- **OSC 52 Clipboard**: Apps can copy text. Clipboard queries require `security.allow_clipboard_read = true`.
- **Bracketed Paste**: Secure paste mode support
- **Colored Underlines**: SGR 58/59 colored underline with 5 styles (single, double, curly, dotted, dashed)
- **Synchronized Output**: Mode 2026 flicker-free rendering for fast-updating applications
- **Fast listings** with [scripts/bdir](scripts/bdir). Run `scripts/bdir -1` to batch GNU ls output and present the completed listing in one update. Scroll back to inspect earlier files.
- **OSC 4/10/11/12**: Dynamic palette, foreground, background, and cursor color changes
- **Notifications**: OSC 9 (iTerm2) and OSC 99 (Kitty) desktop notification protocols with toast overlay and progress bar

### Input
- **Keyboard**: Full keyboard support via evdev + xkbcommon
- **Kitty Keyboard Protocol**: Progressive enhancement for Neovim, Helix, and other modern TUI apps
- **Japanese Input**: fcitx5 integration via D-Bus
- **IME Auto-disable**: Automatically disable IME for vim/emacs/etc.
- **Key Repeat**: Configurable key repeat delay/rate

### Split Panes & Tabs
- **Split Panes**: Horizontal and vertical split with binary tree layout
- **Pane Navigation**: Move focus between panes (arrow keys or hjkl in vim preset)
- **Pane Resize**: Adjust split ratios with keyboard shortcuts
- **Pane Zoom**: Toggle zoom to expand active pane to full screen
- **Tabs**: Multiple tabs with tab bar display
- **Auto Close**: Dead panes are automatically cleaned up
- **Mouse Focus**: Click to switch pane focus

### UX
- **Copy Mode**: Vim-like keyboard navigation for text selection
- **Text Search**: Incremental search in scrollback (Ctrl+Shift+F)
- **Screenshot**: Save terminal as PNG (PrintScreen or Ctrl+Shift+S)
- **Font Scaling**: Runtime font size adjustment (Ctrl+Plus/Minus)
- **Notification Panel**: Browse notification history (Ctrl+Shift+N), mute toggle (Ctrl+Shift+M)
- **Monitor Hotplug**: Automatic detection and switching of monitors
- **External Monitor Priority**: Auto-switch to HDMI/DP when connected (laptops)
- **Visual Bell**: Screen flash on bell character
- **URL Detection**: Ctrl+Click to copy URLs

## Quick Start

Open the [installation guide](docs/installation.md) for Ubuntu/Debian, Arch Linux, Fedora or openSUSE. It covers automatic startup after login, color emoji, Nerd Font icons, CJK fonts and Japanese input.

<details>
<summary><strong>Ubuntu / Debian</strong></summary>

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon fonts-noto-color-emoji
bcon --init-config=user
bcon
```

</details>

## Browse the web in bcon

[casty](https://github.com/sanohiro/casty) runs a full Chrome rendering engine in a bcon pane without X11 or Wayland. Headless Chrome handles JavaScript and CSS, and bcon displays the page via Kitty graphics. You can follow links with the mouse and fill in forms alongside your editor.

With Node.js and unzip installed, run these commands as your regular user. The first launch downloads Chrome Headless Shell.

```sh
npm install -g @sanohiro/casty
casty https://example.com
```

## Video playback with mpv

**For best local playback performance**, we recommend Kitty graphics with shared memory. It kept video
pixels off the PTY and delivered the most frames in our [QEMU playback
tests](docs/performance.md#shared-memory-with-stock-mpv). With mpv 0.40.0,
[reuse of the same name](docs/performance.md#who-removes-the-shared-memory-name)
can cause missing frames even at 30 fps.

Run mpv on the same machine as bcon. Set `allow_kitty_remote = true`
under `[security]` in `/etc/bcon/config.toml` for the login console or
`~/.config/bcon/config.toml` for a regular user session. Terminal output
can then request reads and removal of the signed-in user's shared objects.
Regular user sessions also allow other local file requests.
Enable this only in [trusted sessions](docs/configuration.md#clipboard-and-image-permissions).

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

For frequent playback, add this alias to `~/.bashrc` or `~/.zshrc` and run
`mpv-bcon video.mp4` in a new shell. The usual `mpv` command stays unchanged.

```bash
alias mpv-bcon='mpv --vo=kitty --vo-kitty-use-shm=yes'
```

**To play without extra setup**, use direct Kitty transfer. This works
without shared memory or an alias, including with the system service above
and over SSH. Try it if frames go missing with shared memory.

```bash
mpv --vo=kitty video.mp4
```

## Documentation

| Document | Description |
|----------|-------------|
| **[Installation Guide](docs/installation.md)** | All install methods: apt, Japanese setup, login session, build from source, rootless |
| **[Configuration](docs/configuration.md)** | Config file reference, presets, fonts, Nerd Fonts |
| **[Keybinds](docs/keybinds.md)** | Full keybind tables (Default / Vim / Emacs) + Copy Mode keys |

## Requirements

- Linux with DRM/KMS support (Debian/Ubuntu recommended)
- GPU with OpenGL ES 3.0+
- glibc 2.34 or newer — Ubuntu 22.04+, Debian 12 (bookworm)+, Raspberry Pi OS (bookworm, 64-bit)+

See [Supported Systems](docs/installation.md#supported-systems) for which build
applies to your distribution. The installer picks it automatically.

## Limitations

- **Multi-seat (DRM lease)**: Not supported. bcon uses exclusive access to the GPU.
- **Multiple monitors**: Currently outputs to one monitor only.

## License

MIT

## Acknowledgments

[Geeko Magazine, Summer 2026](https://blog.geeko.jp/ftake/3644) featured bcon in an article about a terminal-based Linux desktop.

Inspired by:
- [Ghostty](https://github.com/ghostty-org/ghostty)
- [foot](https://codeberg.org/dnkl/foot)
- [yaft](https://github.com/uobikiemukot/yaft)
- [Alacritty](https://github.com/alacritty/alacritty)
