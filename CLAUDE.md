# CLAUDE.md - Project Context for Claude Code

## ⛔ NEVER RELEASE WITHOUT EXPLICIT INSTRUCTION

**NEVER run these commands unless the user explicitly tells you to:**
- `git push`
- `git tag`

Commits are fine. Push/tag requires explicit instruction like "push it" or "release it".

---

## Project Overview

**bcon** - A GPU-accelerated terminal emulator running directly on Linux console (TTY) without X11/Wayland.

Think "Ghostty for the console" - bringing modern terminal features (True Color, Sixel, GPU rendering) to bare metal Linux.

## Why This Exists

- AI coding tools (Claude Code, aider, Codex) are all CLI-based
- Developers spend most time in terminal, rarely need GUI except browser
- X11/Wayland adds unnecessary overhead for terminal-only workflows
- No existing solution combines: GPU acceleration + Sixel + True Color + Japanese input on raw console

## Design Philosophy

**bcon = GPU レンダリング基盤 + 内蔵ペイン分割・タブ**

- 画面分割・タブは内蔵（tmux/zellij は Kitty graphics パススルーを壊すため）
- セッション永続化が必要な場合は tmux / screen を併用可能
- bcon が提供するのは：美しく、ヌルヌル動く、モダンなターミナル体験

```
┌─────────────────────────────────┐
│  bcon                          │  ← GPU レンダリング + ペイン/タブ
├─────────────────────────────────┤
│  DRM/KMS + OpenGL ES           │  ← ハードウェア
└─────────────────────────────────┘
```

## Technical Architecture

```
┌─────────────────────────────────────────────────────────┐
│                        bcon                             │
├─────────────────────────────────────────────────────────┤
│  VT Parser      │ ANSI/DEC escape sequences, Sixel     │
│  Text Shaping   │ rustybuzz (HarfBuzz compatible)      │
│  Font Rendering │ fontdue (Pure Rust FreeType)         │
│  GPU Backend    │ OpenGL ES 3.0 via EGL + GBM           │
│  Display        │ DRM/KMS direct                        │
│  Input          │ evdev + xkbcommon                     │
│  IME            │ fcitx5 via D-Bus (zbus)              │
└─────────────────────────────────────────────────────────┘
```

## Implemented Features

### Rendering
- GPU rendering via OpenGL ES (DRM/KMS + EGL + GBM)
- Pixel-aligned glyph rendering for sharp text
- Full 24-bit True Color support
- Font ligature support (FiraCode, JetBrains Mono, etc.)
- Color emoji rendering (Noto Color Emoji)

### Terminal Emulation
- Sixel graphics display
- Kitty graphics protocol support
- Configurable scrollback buffer (default: 10,000 lines)
- Mouse support: selection, wheel scroll, button events (X10/SGR/URXVT)
- Touchpad support: tap-to-click, natural scroll, disable-while-typing (via libinput)
- Touchpad gestures: pinch-to-zoom font size, 3-finger swipe for tab switching
- OSC 52 clipboard integration
- Bracketed paste mode

### Input
- Full keyboard support via evdev + xkbcommon
- Japanese input via fcitx5 D-Bus integration
- Automatic IME disable for vim/emacs/etc.
- Configurable key repeat delay/rate

### Split Panes & Tabs
- Binary tree pane layout (horizontal/vertical split)
- Pane navigation, resize, zoom
- Multiple tabs with tab bar
- Mouse click to switch pane focus
- Dead pane auto-close

### UX
- Vim-like copy mode for text selection
- Incremental search in scrollback (Ctrl+Shift+F)
- Screenshot to PNG (PrintScreen or Ctrl+Shift+S)
- Runtime font size adjustment (Ctrl+Plus/Minus)
- Visual bell on bell character
- URL detection with Ctrl+Click

### Configuration
- TOML-based configuration with layered XDG merge: built-in defaults → `/etc/bcon/config.toml` → `~/.config/bcon/config.toml` (tables merge recursively, scalars/arrays replace)
- `BCON_CONFIG` env var bypasses the merge for single-file debugging
- Configurable keybinds (multiple keys per action)
- Preset support: `default`, `vim`, `emacs`, `japanese`/`jp`
- `--init-config=[user|system|<path>,]preset[,preset...]` chooses the target explicitly; legacy `--init-config=vim,jp` still writes to `~/.config/bcon/config.toml`

## File Structure

```
src/
├── main.rs               # Entry point, event loop
├── config/
│   └── mod.rs            # Configuration, keybinds, presets
├── drm/
│   ├── mod.rs
│   ├── device.rs         # DRM device handling
│   └── display.rs        # Mode setting, page flip
├── gpu/
│   ├── mod.rs
│   ├── context.rs        # EGL/OpenGL setup
│   ├── shader.rs         # Shader compilation
│   ├── renderer.rs       # Text rendering
│   ├── emoji_renderer.rs # Color emoji rendering
│   ├── image_renderer.rs # Sixel/Kitty image rendering
│   └── ui_renderer.rs    # UI overlay rendering
├── pane/
│   ├── mod.rs            # Pane, PaneId, PaneRect types
│   ├── split_tree.rs     # Arena-based binary split tree
│   ├── tab.rs            # Tab, TabManager
│   └── layout.rs         # Tree → pixel rect calculation
├── font/
│   ├── mod.rs
│   ├── atlas.rs          # Glyph texture atlas
│   ├── shaper.rs         # Text shaping (rustybuzz)
│   └── emoji.rs          # Color emoji handling
├── terminal/
│   ├── mod.rs
│   ├── pty.rs            # PTY handling, foreground process detection
│   ├── parser.rs         # VT escape sequence parser
│   ├── grid.rs           # Character grid/cells
│   ├── sixel.rs          # Sixel decoder
│   └── kitty.rs          # Kitty graphics protocol
└── input/
    ├── mod.rs
    ├── evdev.rs          # evdev raw input
    ├── keyboard.rs       # Keyboard event processing
    └── ime.rs            # fcitx5 D-Bus integration
```

## Rendering Philosophy

**美しく、見やすく、速く。** これが bcon のレンダリングの最優先原則。

### 鮮明さ（ぼやけ防止）
- グリフの頂点座標は必ず **整数ピクセルに丸める** (`.round()`)
- 小数ピクセル座標はテクスチャの LINEAR 補間でにじみの原因になる
- `push_char`, `push_glyph`, `push_text` すべてで適用すること

### テクスチャアトラス
- R8 シングルチャネル。フラグメントシェーダーで `alpha = texture.r` として使用
- アトラス左上 (0,0)-(1,1) に **2x2 の白ピクセル (R=255)** を予約配置
- `push_rect` は `atlas.solid_uv()` でこの白ピクセルを参照し、不透明な矩形を描画する
- グリフの中心ピクセルを矩形描画に使ってはならない（ストロークの隙間で alpha≈0 になる）

### フォント選択
- 主フォントは **等幅フォント** を使うこと（DejaVu Sans Mono, FiraCode 等）
- CJK フォント (Noto Sans CJK) はフォールバック専用。主フォントに指定すると文字間隔が崩れる
- セル幅は主フォントの 'M' advance width で決定される

### 視認性
- テキストの読みやすさを最優先にする
- 背景色・前景色のコントラスト比を十分に確保する
- プリエディット等のオーバーレイは確定テキストと明確に区別できるスタイルにする

## Key Technical Notes

### DRM/KMS without root
Either run as root, or use logind session. For development, root is simpler.

### GBM + EGL Setup
```rust
// Platform display with GBM
let display = egl.get_platform_display(
    khronos_egl::PLATFORM_GBM_KHR,
    gbm_device.as_raw() as *mut _,
    &[khronos_egl::NONE]
)?;
```

### OpenGL ES Shaders
Use GLSL ES 3.00. Vertex shader for positioning, fragment shader for glyph texture sampling with color.

### VT Parser
Uses `vte` crate for parsing. Implements Performer trait for handling escape sequences.
Reference: https://vt100.net/emu/dec_ansi_parser

### Sixel Format
- Starts with `DCS q` (or `ESC P q`)
- Ends with `ST` (or `ESC \`)
- 6 vertical pixels per character row
- Reference: https://github.com/saitoha/libsixel

### Foreground Process Detection
- Uses `tcgetpgrp()` to get foreground process group
- Supports tmux/screen/zellij: detects inner foreground process
- tmux: `tmux display-message -p '#{pane_current_command}'`
- screen: `screen -Q title` + process tree walking
- zellij: Process tree walking via `/proc/[pid]/task/[tid]/children`

### Configurable Keybinds
- Keybinds accept both single string and array format in TOML
- Custom serde deserializer handles flexible input
- `ParsedKeybinds` struct manages multiple bindings per action
- Supports: Ctrl, Shift, Alt modifiers + alphabets, numbers, function keys, special keys

## Code Style

- Rust 2021 edition
- Use `anyhow` for application errors, `thiserror` for library errors
- Prefer returning `Result` over panicking
- Use `log` macros for debugging (trace/debug/info/warn/error)
- Keep unsafe blocks minimal and well-documented
- Module structure: one file per major component

## Agent Handoff

Claude Code and Codex share [HANDOFF.md](./HANDOFF.md) as the current task handoff.

- At the start of a task, read the handoff and check `git status`; verify its notes against the working tree before relying on them.
- When the user asks to hand work to another agent, update the handoff with the goal, completed work, next steps, test results, blockers, and uncommitted files. Keep it brief and specific.
- Treat the handoff as task state, not as a replacement for this file or the user's instructions. Do not overwrite another agent's uncommitted work.
- When a task is complete, mark the handoff as having no active task so stale steps are not followed later.

## Language Guidelines

Use **English** for wider adoption:
- README.md, CLAUDE.md, AGENTS.md, HANDOFF.md
- Release notes / CHANGELOG
- Commit messages
- GitHub Issues/PR titles
- Code comments

Japanese is fine for:
- Discussions with Japanese users
- Internal notes during development

## Release Checklist

See the rule at the top of this file. Never push/tag without explicit instruction.

## Testing

For behavior changes run `cargo test --locked` and, when the guest is
prepared (`work/qemu/base.qcow2`), `tests/automation/qemu/test`. The latter
builds the working tree and drives bcon on a headless Linux guest VT. See
[automation](tests/automation/README.md) for setup, individual cases and artifacts.
For rendering and input changes, inspect the relevant PNGs in the run directory
(`index.html` lists frames in order). Exercise the affected operation and
check its visible result and final state. When adding a regression case,
verify that it fails on the broken output. Use a physical TTY for hardware-specific checks.

For cross-terminal comparisons, run `tests/automation/qemu/compare --functional --jobs 4`
and run `tests/automation/qemu/compare --bench` separately on an idle host.
Check the per-terminal screenshots and raw results before attributing differences
to a terminal. The desktop clients run through Weston.

To update Unicode widths and emoji tables together, run
`python3 scripts/update-unicode.py 18.0.0 0.2.3` with the desired Unicode
and unicode-width crate versions, then run the tests above.

```bash
# Build
cargo build --release

# Switch to TTY2 and run
sudo chvt 2
sudo ./target/release/bcon

# Return to graphical session
sudo chvt 1  # or 7

# Test Sixel (requires libsixel)
img2sixel test.png
```

## Reference Projects

- **Ghostty** (Zig): https://github.com/ghostty-org/ghostty
- **foot** (C, Wayland): https://codeberg.org/dnkl/foot
- **yaft** (C, framebuffer + Sixel): https://github.com/uobikiemukot/yaft
- **kmscon** (C): https://github.com/dvdhrm/kmscon
- **alacritty** (Rust): https://github.com/alacritty/alacritty

## Commands for Coding Agents

When implementing, prefer:
- Small, focused commits
- Test each component in isolation before integration
- Add debug logging liberally during development
- Check Ghostty source for reference when stuck on specific problems

### Before any release

See the rule at the top. Never push/tag without explicit instruction.
