# CLAUDE.md - Project Context for Claude Code

## ⛔ NEVER RELEASE WITHOUT EXPLICIT INSTRUCTION

Commit and push branches as needed for the requested work, including opening or updating a pull request. No separate push confirmation is needed.

Only create or push tags or publish a release when the user explicitly requests it.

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

bcon combines GPU rendering with built-in panes and tabs. Use the built-in
layout for Kitty graphics because tmux and zellij can interfere with graphics
passthrough. Users who need persistent sessions can run tmux or screen.

```
┌─────────────────────────────────┐
│  bcon                          │  ← GPU rendering, panes and tabs
├─────────────────────────────────┤
│  DRM/KMS + OpenGL ES           │  ← Hardware access
└─────────────────────────────────┘
```

### Features and performance

- Select features strictly. Add one only if it makes bcon clearly nicer to use
  for most people, and enable it by default. If it is not good enough to be on
  by default, leave it out. That another terminal has it is not a reason.
- Do not add features that are off or unbound by default. Nobody finds them,
  they still need maintenance, and a long list of options does not make users
  happier. bcon should be pleasant to use without any configuration.
- Keep the keys of released versions working as they did, also in a major
  release. Put a new action into the built-in key table (`Ctrl+Shift+P`). Give
  it a key of its own only if people use it all the time and no major shell,
  editor, multiplexer, chat client or AI tool binds that key by default.
- Give users control over features they may want to enable or disable.
- Make normal startup fast without tuning. Choose optimizations automatically
  based on the environment. Do not add CLI flags, environment variables or
  configuration keys for users to tune performance.
- Measure everyday input latency, rendering correctness, bulk output and
  memory use before adopting an optimization. Drop unsuccessful experiments.
  Keep benchmark controls in the test harness where possible.

### Repository language

Use English for code comments, messages, scripts and documentation by default.
Preserve localized documents and translations, and keep language-specific
samples where the exact text matters for rendering or input tests.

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
- `keybinds.preset` selects a preset (or `none`). `src/config/layer.rs` applies it, accepts names from 1.x and frees keys that a file assigns to another action
- `--init-config=[user|system|<path>,]preset[,preset...]` chooses the target explicitly; legacy `--init-config=vim,jp` still writes to `~/.config/bcon/config.toml`

## File Structure

```
src/
├── main.rs               # Entry point, event loop
├── startup.rs            # Fonts, GPU and input devices prepared on threads
├── pane_view.rs          # Backgrounds, text, lines and images of a pane
├── cell_ink.rs           # Ink of single cells, also under the cursor
├── overlay.rs            # Bars, notifications, tabs, cursor over the panes
├── ui/
│   ├── mod.rs            # Input state, prompts, what a turn hands to the handlers
│   ├── bindings.rs       # Shortcuts and key tables
│   ├── keys.rs           # Keys: panel, panes, tabs, copy mode, search, sending
│   ├── mouse.rs          # Pointer, drags, clicks, wheel, touchpad gestures
│   └── tests.rs          # Operations from the event to the result
├── config/
│   ├── mod.rs            # Configuration, keybinds, presets
│   ├── layer.rs          # Key presets, names from 1.x, key precedence
│   └── diagnostics.rs    # --check-config, --list-keybinds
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

Prioritize sharp, readable text and fast, smooth rendering.

### Pixel alignment

Round glyph vertex coordinates to whole pixels with `.round()` in
`push_char`, `push_glyph` and `push_text`. Linear texture filtering blurs
glyphs at fractional coordinates.

### Texture atlas

- Use a single R8 channel and read `alpha = texture.r` in the fragment shader.
- Reserve a solid 2×2 white block (R=255) from (0,0) through (1,1).
- Use `atlas.solid_uv()` in `push_rect` for opaque rectangles. Sampling the
  center of a glyph can produce near-zero alpha between strokes.

### Font selection

Use a monospaced primary font such as DejaVu Sans Mono or Fira Code.
The advance width of its `M` sets the cell width. Keep CJK fonts such as
Noto Sans CJK as fallbacks to prevent spacing errors.

### Readability

Maintain enough contrast between text and background. Give preedit text
and other overlays a style that clearly distinguishes them from committed text.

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
- When adding or changing an x86-64 AVX optimization (including AVX2 and
  AVX-512), include the equivalent AArch64 NEON path in the same change.
  Keep runtime feature checks and a portable fallback. Use shared tests
  that check both paths against the same reference. Report which paths
  ran on hardware, ran under emulation or were only cross-compiled.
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

Follow the tag and release rules at the top of this file.
Before every release, run `tests/automation/qemu/test issue58` on Linux with
KVM. Require both 16 MiB Bochs VGA 1080p cases to pass and inspect the input
frames before handing the candidate over for Mac validation. See the
[release regression](tests/automation/README.md#release-regression).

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

### Visual review

For visible changes, judge how the result feels in everyday use. Choose
checks that fit the change and the likely failure modes.

- Compare before and after at actual size with the same content and settings.
  Zoom in to investigate specific issues. Use a familiar application or a
  user-provided reference when it helps clarify the intended quality.
- Include conditions likely to expose weaknesses. For text, consider light
  and dark backgrounds, dense Japanese characters, Latin text, regular and
  bold weights, and sizes people commonly use.
- Look for regressions and remaining problems even when tests pass or one
  aspect improved. Fix clear issues and inspect the result again.
- Report what you observed and any limits of the comparison. Separate
  screenshot evidence from judgments that require a physical display.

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

Follow the tag and release rules at the top of this file.
