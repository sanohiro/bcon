# bcon

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![CI](https://github.com/sanohiro/bcon/actions/workflows/ci.yml/badge.svg)](https://github.com/sanohiro/bcon/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/sanohiro/bcon)](https://github.com/sanohiro/bcon/releases/latest)

GPU-accelerated terminal emulator for Linux console (TTY) — no X11/Wayland required.

**[Quick Start](#quick-start)** · **[Installation](docs/installation.md#supported-systems)** · **[Configuration](docs/configuration.md)** · **[Documentation](#documentation)** · **[Kitty Graphics apps](#kitty-graphics-apps-tested-in-bcon)** · **[Japanese](README.ja.md)**

- **GPU-rendered text** — OpenGL ES via DRM/KMS for sharp, smooth rendering
- **Sixel & Kitty graphics** — display images directly in your terminal
- **Built-in panes & tabs** — no tmux needed, no graphics passthrough issues
- **Japanese input** — use Fcitx5 on the Linux console
  - Experimental input for [Simplified Chinese (Pinyin)](docs/chinese.md#pinyin), [Traditional Chinese (Zhuyin)](docs/chinese.md#zhuyin) and [Korean (Hangul)](docs/korean.md)

![bcon — Claude Code, yazi with image preview, and vim running in split panes on Linux TTY](demo/screenshot-split-panes.png)

[Performance measurements](docs/performance.md) · [Development checklist (Japanese)](docs/roadmap.ja.md)

<a name="installation"></a>

## Quick Start

After [installation](docs/installation.md#supported-systems), we recommend running bcon **as a regular user (rootless)** on a local Linux text console.

```bash
bcon
```

To exit bcon, run the following command.

```sh
exit
```

[Configure keybindings and Japanese input](docs/configuration.md#generating-a-config-file---init-config) · [Use bcon at the login prompt (systemd)](docs/installation.md#systemd)

## Why bcon?

AI coding tools (Claude Code, Codex, Antigravity CLI) have transformed development workflows. We spend less time in VSCode and more time in the terminal.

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
- **GPU rendering** keeps text sharp and scrolling smooth.
- **True Color**: Full 24-bit color support
- **Ligatures**: Font ligature support (requires a ligature font — see [Recommended Fonts](docs/configuration.md#recommended-fonts))
- **Emoji**: Color emoji rendering (Noto Color Emoji, COLRv1)
- **Powerline**: Pixel-perfect Powerline/Nerd Font glyphs
- **HiDPI Scaling**: Font size follows the display resolution, or set your own size
- **HDR Detection**: Automatic HDR capability detection from EDID

### Graphics
- **Sixel Graphics**: Display images and video in terminal
- **[Kitty Graphics Protocol](docs/kitty-apps.md)** supports shared memory and files locally, and direct transfers over SSH.
- **[Video playback with mpv](#video-playback-with-mpv)** uses Kitty graphics and optionally shared memory for local videos.

### Terminal
- **Scrollback**: Configurable scrollback buffer (default: 10,000 lines)
- **Mouse support** includes text selection, side buttons, and vertical and horizontal scrolling in applications that enable mouse tracking. [Mouse controls](docs/keybinds.md#mouse-controls)
- **Touchpad Support**: Tap-to-click, kinetic history scrolling, natural scroll, disable-while-typing (via libinput)
- **Touchpad Gestures**: Pinch-to-zoom font size, 3-finger swipe for tab switching
- **OSC 52 Clipboard** supports copying from apps and pasting with Ctrl+V in casty out of the box.
- **Bracketed Paste**: Secure paste mode support
- **Colored Underlines**: SGR 58/59 colored underline with 5 styles (single, double, curly, dotted, dashed)
- **Synchronized Output**: Mode 2026 flicker-free rendering for fast-updating applications
- **OSC 4/10/11/12**: Dynamic palette, foreground, background, and cursor color changes
- **Notifications**: OSC 9 (iTerm2), OSC 99 (Kitty) and OSC 777 (rxvt) desktop notification protocols with toast overlay and progress bar

### Input
- **Keyboard** settings let you change the layout and remap keys such as Caps Lock.
- **Kitty Keyboard Protocol**: Progressive enhancement for Neovim, Helix, and other modern TUI apps
- **[Japanese input](docs/configuration.md#japanese-input)** with Fcitx5.
  - Experimental Fcitx5 support covers both [Pinyin](docs/chinese.md#pinyin) and [Zhuyin (Chewing)](docs/chinese.md#zhuyin) for Chinese, plus [Hangul](docs/korean.md) for Korean.
- **Key Repeat**: Configurable key repeat delay/rate

### Split Panes & Tabs
- **Split panes** to the right with `Ctrl+Shift+Enter` or below with `Ctrl+Shift+D`.
- **Move between panes** with `Ctrl+Shift+Arrow` and swap positions with `Ctrl+Shift+P` then `Arrow`. See [shortcuts by preset](docs/keybinds.md).
- **Resize panes** with the keyboard or drag a divider. Double-click the divider to restore an even split.
- **Pane Zoom**: Toggle zoom to expand active pane to full screen
- **Tabs**: Click a tab or scroll horizontally or vertically over the tab bar to switch tabs. Scrolling stops at either end. Drag a tab onto another tab to reorder it. Press `Esc` to cancel.
- **Auto Close**: Dead panes are automatically cleaned up
- **Mouse Focus**: Click to switch pane focus

### UX
- **Copy Mode**: Vim-like keyboard navigation for text selection
- **Text Search**: Search scrollback with `Ctrl+Shift+F`, optional regular expressions, case controls and per-pane history
- **Screenshot**: Save terminal as PNG (PrintScreen or Ctrl+Shift+S)
- **Font Scaling**: Runtime font size adjustment (Ctrl+Plus/Minus)
- **Notification Panel**: Open with `Ctrl+Shift+N`. Press Enter or click to jump to the source pane. Toggle mute with `Ctrl+Shift+M`
- **[Monitor switching](docs/display-selection.md)** — Set resolution and rotation per monitor and switch automatically on connection
- **Visual Bell**: Flash the current tab on a bell, or mark the ringing background tab with an amber underline until selected
- **URL Detection**: Ctrl+Click to copy URLs

## Documentation

| Document | Description |
|----------|-------------|
| **[Installation Guide](docs/installation.md)** | Ubuntu / Debian, Arch Linux, Fedora, openSUSE, building from source |
| **[Configuration](docs/configuration.md)** | Config file reference, presets, fonts, Nerd Fonts |
| **[Display settings](docs/display-selection.md)** | Monitor IDs, resolution, rotation, switching and recovery |
| **[Keybinds](docs/keybinds.md)** | Full keybind tables (Default / Vim / Emacs) + Copy Mode keys |
| **[Escape sequences](docs/escape-sequences.md)** | Supported control characters, CSI, private modes, OSC and DCS |
| **[Kitty graphics compatibility](docs/kitty-compatibility.md)** | Tested versions, apps that work out of the box, required options and caveats |
| **[Kitty graphics by application](docs/kitty-apps.md)** | Image and video commands, editor settings, aliases and troubleshooting |

## Requirements

- Linux with DRM/KMS support (Debian/Ubuntu recommended)
- GPU with OpenGL ES 3.0+
- glibc 2.34 or newer — Ubuntu 22.04+, Debian 12 (bookworm)+, Raspberry Pi OS (bookworm, 64-bit)+

See [Supported Systems](docs/installation.md#supported-systems) for which build
applies to your distribution. The installer picks it automatically.

## Limitations

- **Multi-seat (DRM lease)**: Not supported. bcon uses exclusive access to the GPU.
- **Multiple monitors**: Currently outputs to one monitor only.

## Kitty Graphics apps tested in bcon

Kitty Graphics is a protocol that lets applications send images to a terminal for display. bcon supports it directly, so you can view photos and videos on the Linux console without running the kitty terminal.

Here are four apps we tested with Kitty Graphics in bcon. Click any screenshot to view it at full size.

[Compatibility and tested versions](docs/kitty-compatibility.md) · [App setup and troubleshooting](docs/kitty-apps.md)

### Browse the web in bcon

[casty](https://github.com/sanohiro/casty) is a terminal web browser that runs headless Chrome without X11 or Wayland.

With Node.js and unzip installed, run these commands as your regular user. The first launch downloads Chrome Headless Shell.

```sh
npm install -g @sanohiro/casty
casty https://example.com
```

<a href="demo/casty.png"><img src="demo/casty.png" width="400" alt="casty displaying a local bcon demo page"></a>

### Edit code with terminal-code (experimental)

[terminal-code](https://terminal-code.com/) brings the VS Code editor into the terminal using code-server.
With a development build of bcon and terminal-code 0.4.7, try the [experimental setup without an X server](docs/kitty-apps.md#terminal-code) or run this command with Xvfb and xauth installed.

```sh
xvfb-run -a tode example.py
```

<a href="demo/terminal-code.png"><img src="demo/terminal-code.png" width="400" alt="Editing a Python file in terminal-code on bcon"></a>

### Display an image with Chafa

Chafa is a command-line image viewer for displaying photos and illustrations in the terminal.

```sh
chafa -f kitty plot.png
```

<a href="demo/chafa.png"><img src="demo/chafa.png" width="400" alt="Chafa displaying a multicolored wireframe surface"></a>

### Video playback with mpv

mpv is a media player that can play music and render video directly in the terminal.

Direct transfer works locally and over SSH. No extra bcon configuration is needed, including on the systemd login console.

```bash
mpv --vo=kitty video.mp4
```

[Shared memory playback and caveats](docs/kitty-apps.md#mpv)

<a href="demo/mpv.png"><img src="demo/mpv.png" width="400" alt="mpv playing footage of the aurora from the ISS"></a>

Video footage courtesy of [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/)

## License

MIT

## Acknowledgments

[Geeko Magazine, Summer 2026](https://blog.geeko.jp/ftake/3644) featured bcon in an article about a terminal-based Linux desktop.

Inspired by:
- [Ghostty](https://github.com/ghostty-org/ghostty)
- [foot](https://codeberg.org/dnkl/foot)
- [yaft](https://github.com/uobikiemukot/yaft)
- [Alacritty](https://github.com/alacritty/alacritty)
