# Configuration

English | **[Japanese](configuration.ja.md)**

## Config File Locations

| How you start bcon | File to edit |
|---|---|
| Run `bcon` as a regular user | `~/.config/bcon/config.toml` |
| Bundled systemd service | `/etc/bcon/config.toml` |

When you start bcon yourself, the priority is **user settings → system settings → built-in defaults**. The bundled service runs as root, so it does not read the signed-in user’s config.

## Generating a Config File: `--init-config`

The user and system files are separate, so you can create them in either order. bcon asks before overwriting an existing file.

| Example | User config | System config |
|---|---|---|
| Default | `bcon --init-config=user` | `sudo bcon --init-config=system` |
| [Japanese input](installation.md#japanese-input) | `bcon --init-config=user,jp` | `sudo bcon --init-config=system,jp` |
| Vim | `bcon --init-config=user,vim` | `sudo bcon --init-config=system,vim` |
| Emacs + Japanese input | `bcon --init-config=user,emacs,jp` | `sudo bcon --init-config=system,emacs,jp` |

## Available Presets

| Preset | Description |
|---|---|
| `default` (optional) | Standard shortcuts (Ctrl+Shift+C to copy, Ctrl+Shift+V to paste) |
| `vim` | Scroll with Ctrl+Shift+U/D |
| `emacs` | Scroll with Alt+Shift+V/N |
| `japanese` / `jp` | Enable Japanese input (requires [Fcitx5 setup](installation.md#japanese-input)) |

## Try a different configuration

To experiment without changing your usual settings, create a separate file using an absolute path or `~/`. Set `BCON_CONFIG` when starting bcon.

```bash
bcon --init-config=~/test.toml,vim
BCON_CONFIG="$HOME/test.toml" bcon
```

If bcon can load that file, it uses only that file. To try the built-in defaults alone, run `BCON_CONFIG=/dev/null bcon`.

## Check settings and shortcuts

```bash
bcon --check-config
bcon --list-keybinds
BCON_CONFIG="$HOME/test.toml" bcon --check-config
```

Both commands read the settings for the current invocation without opening a console. Use `BCON_CONFIG=/etc/bcon/config.toml` to check the system file alone. The list includes inherited shortcuts and shows `[]` for unbound actions.

Invalid TOML, type errors, unknown fields, unsupported key names and invalid display rotation or resolution formats cause a nonzero exit. The check does not probe connected monitors. Duplicate shortcuts and conflicts with VT switching (`Ctrl+Alt+F1` through `F12`, including Shift) produce warnings on stderr and allow the configuration to load. Some shortcuts apply only in certain modes.

bcon compares its own bindings at startup, on reload and in both commands. It recognizes aliases and modifier order. It does not read Emacs, Vim or tmux settings. The Vim and Emacs presets configure bcon itself.

When a watched file changes, a brief notice reports success, warnings or failure. On error bcon keeps the previous settings. Run `bcon --check-config` with the same configuration for details. Shortcuts update immediately on a successful reload. Display profile changes require a restart.

## Copy recent or historical command output

Set `copy_last_output = "ctrl+shift+alt+o"` under `[keybinds]` to try it. All presets leave this action unbound. Check the chosen combination with `bcon --check-config`.

Set `copy_url = "ctrl+shift+g"` under `[keybinds]` to list visible links in the focused pane. This action is unbound by default. Press 1–9 to copy, Left, Right or the scroll wheel to change pages, or Esc to cancel. An OSC 8 target takes precedence over its displayed label. No external application is launched. Plain text links support HTTP, HTTPS, FTP, FTPS, SFTP and file schemes in any letter case. Copying preserves the original spelling.

Under `[mouse]`, `word_delimiters` adds characters to the default whitespace boundaries used for double-click selection. Paths stay intact by default. With `select_quoted = true`, double-click inside matching single or double quotes to select the contents, including spaces and visible soft wraps. With `hide_when_typing = true`, pressing a printable key (including Shift) hides the pointer unless dragging or holding Ctrl, Alt or Super. Movement, clicks and scrolling restore it.

Clicks on scrollback stay local. When part of the live screen is visible, mouse reports on those rows use the application’s coordinates. Wheel and trackpad scrolling stay local until you return to the bottom.

The shell must emit OSC 133 C before output and D at completion. The action copies text between these marks from the current pane, joining soft wraps and preserving line breaks. The clipboard stays unchanged for an empty or incomplete range, on the alternate screen, or if the start has left scrollback. The action reads the retained cells, so later edits within the range can change what gets copied. At the bottom of the terminal, the last output remains available until the next command starts.

In scrollback, put a command's prompt at the top of the view and use the same binding. This also requires OSC 133 A at the start of each prompt. Each pane tracks up to 256 completed ranges and remaps them when lines reflow. If no retained range matches the top row, the clipboard stays unchanged.

## Mark a line in scrollback

Run this command on the primary screen to mark the current line. Use it before printing a long log to find its beginning later.

```sh
printf '\033]1337;SetMark\007'
```

Once the line enters scrollback, use `previous_prompt` and `next_prompt` to visit both marks and OSC 133 prompts. Both actions are unbound by default. Marks leave the command output copy range unchanged and expire with their rows.

## Paste and scroll behavior

This example changes all three defaults. Edit existing entries in place or add missing settings to the corresponding sections.

```toml
[terminal]
confirm_multiline_paste = true
scroll_on_input = false

[mouse]
paste_on_middle_click = false
```

- Ordinary and bracketed paste replace control characters with spaces, except tabs and line breaks. Ordinary paste converts LF and CRLF to Enter. Bracketed paste preserves line endings.
- `confirm_multiline_paste` defaults to `false`. When enabled, any CR or LF in ordinary paste, even a trailing newline, prompts for confirmation. Repeat the same paste in the same pane within five seconds to send it, or press Esc to cancel. Search and applications already using bracketed paste skip this check. Changes to the clipboard, foreground process group or bracketed paste mode during confirmation require a fresh confirmation.
- `scroll_on_input` defaults to `true`. Disable it to read scrollback while typing or pasting. Input still reaches the application. Applications can suspend input following with `CSI ? 1011 l` and restore the configured behavior with `CSI ? 1011 h`. Output preserves the view by default. Use `CSI ? 1010 l` to follow screen edits and `CSI ? 1010 h` to restore the default. Search, copy mode and active selections suppress output following.
- `paste_on_middle_click` defaults to `true`. Disabling it preserves mouse reporting to applications.

These actions are unbound in every preset. Set the desired actions in `[keybinds]` and check for conflicts with `bcon --check-config`.

| Example | Action |
|---|---|
| `copy_path = "ctrl+shift+b"` | Copy the shell working directory. When unavailable, use the OSC 7 (file URL, kitty-shell-cwd URL or literal absolute path), OSC 9;9 or OSC 1337 CurrentDir report. Applications supply these reports, so bcon never uses them to launch a shell. |
| `paste_single_line = "ctrl+shift+e"` | Collapse consecutive line breaks and tabs to one space, dropping leading and trailing breaks or tabs and other control characters. |
| `toggle_last_tab = "ctrl+shift+a"` | Switch back and forth between two tabs. Closing the previous tab clears the target. |
| `toggle_last_pane = "ctrl+shift+r"` | Return to the most recently focused surviving pane in this tab. Press again to switch back. Zoom follows focus. With one pane, the application receives the key. |
| `move_tab_left = "ctrl+alt+pageup"` | Move the active tab one position left. |
| `move_tab_right = "ctrl+alt+pagedown"` | Move the active tab one position right. Neither move wraps at the edge. |
| `toggle_split_orientation = "ctrl+alt+o"` | Switch the nearest split around the focused pane between side by side and stacked, keeping its ratio. Does nothing while zoomed. |
| `equalize_splits = "ctrl+alt+e"` | Give the panes that share a row or a column the same size. Does nothing while zoomed or when a pane would become smaller than one cell. |
| `clear_history = "ctrl+alt+k"` | Erase the scrollback of the focused pane. The screen stays. Does nothing while a full-screen application runs. |
| `history_file = "ctrl+alt+f"` | Save the scrollback and the screen of the focused pane as plain text in `/tmp`, readable only by you, and insert the path. Type `less ` or `vim `, press the key, then Enter. In Vim it also works after `:e `. |
| `detach_pane = "ctrl+alt+t"` | Move the focused pane of a split into a new tab immediately to the right. The running process and scrollback follow the pane. |
| `join_tab_right = "ctrl+alt+h"` | Move the sole pane of the current tab to the right of the focused pane in the tab immediately to the left. |
| `join_tab_down = ["ctrl+alt+j"]` | Join the same way, placing the pane below the destination. Both joins require room for the split. In service mode all involved panes must have the same known login UID. |

## Key tables

A key table groups actions behind a prefix, so that single keys work without taking them away from applications. Nothing is reserved until you add a table.

```toml
[key_tables.panes]           # Any name; shown while the table is active
enter = "ctrl+b"             # Key or keys that activate the table
pane_left = "h"
pane_right = "l"
resize_left = "shift+h"
resize_right = "shift+l"
equalize_splits = "e"

[key_tables.tabs]
enter = "ctrl+a"
once = true                  # Leave after one action
new_tab = "c"
next_tab = "n"
select_tab = ["1", "2", "3"]
```

- A table accepts every action of `[keybinds]` except `display_next`, `display_restore` and `display_safe`, which always work.
- While a table is active, its keys replace those in `[keybinds]` and no key reaches the application. There is no time limit. A bar at the bottom lists the keys.
- `Esc` leaves the table. The prefix leaves it too and goes to the application, so press it twice to send it. Search, copy mode, labels and the notification panel also end the table.
- With `once = true` any other key also leaves the table.

`clear_defaults = true` in `[keybinds]` unbinds every action that the same file does not set, except the three display actions. Use it to keep only a prefix for bcon. Add the shortcuts you still want, such as `paste`.

## Keyboard layout

If XKB cannot compile the configured layout, bcon logs a warning and retries with the system XKB settings from `/etc/default/keyboard` or `/etc/vconsole.conf`. This retry drops all four bcon overrides (model, layout, variant and options). Check the service journal for the selected layout before entering a password if keys produce unexpected characters.

## Keyboard reports to applications

Applications select application keypad mode with `ESC =` or `CSI ? 66 h` and leave it with `ESC >` or `CSI ? 66 l`. It applies to unmodified legacy keypad input with Num Lock off. Dedicated arrows and enhanced Kitty reports retain their usual encoding.

Applications can suppress key repeat in their terminal with `CSI ? 8 l` and allow it again with `CSI ? 8 h`. This respects a repeat rate of zero. Use `CSI ? 1037 h` to send DEL (`0x7f`) for plain Delete and `CSI ? 1037 l` to restore the default `CSI 3 ~`. Modified Delete and enhanced Kitty key reports keep their usual encoding.

Applications can request BS (0x08) for Backspace with `CSI ? 67 h` and restore the default DEL (0x7f) with `CSI ? 67 l`. They can query the current modifyOtherKeys level with `CSI ? 4 m` and replay the reply to restore it.

Applications can request alternate keys with flag 4 of the Kitty Keyboard Protocol. For keys already reported as CSI u, bcon can include the shifted symbol and the corresponding physical US-layout key. This requires no shortcut configuration. Flag 4 alone keeps ordinary text input unchanged.

## Japanese input

[Set up Fcitx5](installation.md#japanese-input) and set `ime = true` under `[terminal]`. The `jp` preset already enables it.
Use the Fcitx5 shortcut (usually `Ctrl+Space`) to switch between Japanese and Latin input.

## Configuration File Example

```toml
[font]
main = "JetBrains Mono"             # Ligature font recommended (see Recommended Fonts)
cjk = "Noto Sans CJK JP"           # or full path: "/usr/share/fonts/.../X.ttf"
emoji = "Noto Color Emoji"
symbols = "Hack Nerd Font"
size = 16.0                          # Font size in px (default: chosen from the resolution)
render_mode = "grayscale"           # Default. Use "lcd" for subpixel rendering.

[keybinds]
# Optional OSC 133 prompt and SetMark navigation, unbound by default
previous_prompt = "ctrl+shift+pageup"
next_prompt = "ctrl+shift+pagedown"
# copy_last_output = "ctrl+shift+alt+o"
# copy_url = "ctrl+shift+g"
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
screenshot = ["printscreen", "ctrl+shift+s"]
select_left = ["shift+left"]     # also select_right/up/down/home/end

[terminal]
scrollback_lines = 10000
smooth_scroll = true         # Animate half-page scrolling through history
# inherit_cwd = true         # Rootless splits and tabs follow the foreground login shell
# confirm_close_tab = true   # Repeat within four seconds to close multiple panes, Esc cancels
# ime = true                 # Enable Japanese input

[keyboard]
repeat_delay = 400           # Key repeat delay (ms)
repeat_rate = 30             # Repeat interval in ms, 0 disables repeat
# numlock = true             # Num Lock at startup. Unset keeps the state of the console
xkb_layout = "us"            # XKB keyboard layout
xkb_options = "ctrl:nocaps"  # XKB options (Caps Lock as Ctrl)

[mouse]
word_delimiters = ""
select_quoted = false
hide_when_typing = false
hide_after_ms = 0           # Idle pointer timeout in ms. Zero disables it.
speed = 1.0                  # Cursor speed multiplier (default: 1.0)
                             # Auto-scaled by resolution (e.g. 2.0x on 4K)
natural_scroll = false       # Reverse two-finger scrolling on touchpads
wheel_natural_scroll = false # Reverse the wheel of mice
kinetic_scroll = true        # Coast through history after a touchpad flick
# See "Mouse and touchpad settings" for acceleration, left-handed use and scrolling

[display]
prefer_external = true       # Prefer external monitors (HDMI/DP) over internal
auto_switch = true           # Switch when a higher-priority monitor connects
# resolution = "1920x1080"   # Optional. Specify physical dimensions before rotation.
rotation = 0                 # Clockwise degrees: 0, 90, 180, or 270; restart to apply

[drm]
device = "auto"              # "auto" probes each GPU and selects one with a connected display
                             # or explicit path: "/dev/dri/card1"

[notifications]
enabled = true               # Enable OSC 9/99/777 notifications (default: true)
command_finish = "never"     # Report finished commands: "never", "unfocused" (other panes, tabs and consoles) or "always"
command_finish_after = 5     # Only commands that ran for at least this many seconds

[paths]
screenshot_dir = "~/Pictures"
clipboard_file = ""          # Use memory for the clipboard (default)

[appearance]
scrollbar = true             # Show the position at the right edge while viewing history
inactive_pane_opacity = 1.0  # Below 1.0, fade the panes without keyboard focus (0.1 to 1.0)
```

`command_finish` needs a shell that reports commands through OSC 133. Fish 4 does so by itself, other shells through their shell integration scripts.

Unprivileged sessions can set `paths.clipboard_file` to a private file owned by the user.

<a id="clipboard-and-image-permissions"></a>

Clipboard and image transfers normally need no configuration. To change what apps can access, see [security settings](permissions.md).

Screenshots are saved with mode 0600. In a root service, all open panes and visible notifications must belong to the same non-root login account. The writer runs as that user and resolves `~` to their home. The destination directory must already exist.

## Display settings

bcon skips DRM outputs marked `non-desktop`, such as VR headsets, when selecting a monitor.

Settings in `[display]` apply to all monitors. To customize one screen, find its monitor ID with `bcon --list-modes`. See [per-monitor examples and priority](display-selection.md).

Restart bcon after changing resolution or rotation. For `bcon@tty2.service`, edit `/etc/bcon/config.toml`, save your work and run `sudo systemctl restart bcon@tty2`.

### Display resolution

If you omit `resolution`, the default depends on how you start bcon.

- **Manual launch** (`bcon` or `sudo bcon`) uses `current`. It keeps the active resolution, which helps prevent a virtual machine window from resizing.
- **Login service** (such as `bcon@tty2.service`) uses `auto`. It switches to the monitor’s preferred resolution only if it has more pixels than the current one.

An explicit setting takes precedence. For example, set `resolution = "auto"` in `[display]` to use automatic selection even when launching manually.

### Display rotation

For portrait orientation, set `rotation = 90` or `270`. Grayscale rendering is the default and works in any orientation. If you explicitly select `render_mode = "lcd"` in `[font]`, set `lcd_subpixel` to match the rotated panel layout (`rgb`, `bgr`, `vrgb`, or `vbgr`).

### Switching and recovering a display

Hold `Ctrl+Alt+Shift+P` for 2 seconds to switch to the next monitor. If prompted, press `F12` to confirm. See [automatic switching and recovery](display-selection.md#connecting-and-disconnecting-monitors).

### DRM Device Selection

`device = "auto"` (default) probes each `/dev/dri/card*` and selects the first GPU with a connected display. You can also specify a device path explicitly:

```toml
[drm]
device = "/dev/dri/card1"    # Use a specific GPU
```

To check which device bcon is using, look at the startup log:

```bash
journalctl -u bcon@tty2 -e | grep "DRM"
```

```
DRM auto-detect: /dev/dri/card0 has no connected connectors, skipping
DRM auto-detect: /dev/dri/card1 has 1 connected connector(s), selected
DRM device: /dev/dri/card1 (auto-detected)
```

### Optimus Laptops (Intel + NVIDIA)

On Optimus laptops, displays are typically routed through the Intel iGPU even when an NVIDIA GPU is present. `device = "auto"` handles this automatically — it skips GPUs with no connected displays.

If bcon fails to start with an error like `No connected connector found`, check which GPU has connected displays:

```bash
# Find available DRM devices
ls -l /dev/dri/card*

# Check which GPU each device uses
udevadm info -a /dev/dri/card0 | grep -i vendor
udevadm info -a /dev/dri/card1 | grep -i vendor
```

**If you want to use the NVIDIA GPU directly**, enable kernel modesetting:

```bash
echo 'options nvidia-drm modeset=1' | sudo tee /etc/modprobe.d/nvidia-drm.conf
sudo update-initramfs -u
sudo reboot
```

If this still doesn't work (common on Optimus), set the Intel iGPU explicitly:

```toml
[drm]
device = "/dev/dri/card1"    # Use Intel iGPU instead of NVIDIA
```

## Nerd Fonts (Icons)

For icon display in **yazi**, **ranger**, **lsd**, **eza**, **fish**, and Powerline prompts:

```bash
# Download and install Hack Nerd Font
sudo mkdir -p /usr/local/share/fonts
cd /usr/local/share/fonts
sudo curl -OL https://github.com/ryanoasis/nerd-fonts/releases/latest/download/Hack.tar.xz
sudo tar xf Hack.tar.xz && sudo rm Hack.tar.xz
sudo fc-cache -fv
```

Configure in `config.toml` — font name or file path both work:

```toml
[font]
symbols = "Hack Nerd Font"    # by name (recommended)
# symbols = "/usr/local/share/fonts/HackNerdFont-Regular.ttf"  # by path
```

The `symbols` font is used as fallback for Powerline glyphs (U+E000-U+F8FF) and Nerd Font icons. If not specified, bcon auto-detects installed Nerd Fonts via fontconfig.

Icons followed by a blank cell are drawn at their full size and the others fit one cell. The `Mono` variants work too. bcon enlarges their shrunk icons when there is room.

Note: Powerline separators (E0B0-E0BF) and branch symbols for commit graphs (F5D0-F60D) are drawn programmatically for pixel-perfect rendering regardless of font.

## Recommended Fonts

The default monospace font (DejaVu Sans Mono) does **not** support ligatures. To enable ligatures like `=>` `->` `!=` `===`, install a ligature-capable font:

| Font | Ligatures | Install (Debian/Ubuntu) | Notes |
|------|-----------|------------------------|-------|
| **JetBrains Mono** | `=>` `->` `!=` `<=` | `sudo apt install fonts-jetbrains-mono` | Recommended for daily use — balanced readability |
| **FiraCode** | `=>` `->` `!=` `===` `>=` `|>` ... | `sudo apt install fonts-firacode` | Most ligature variants — great for demos |
| **Cascadia Code** | `=>` `->` `!=` `<=` | [GitHub releases](https://github.com/microsoft/cascadia-code/releases) | Microsoft's coding font |

```toml
[font]
main = "JetBrains Mono"    # or "Fira Code"
```

## Bold and italic text

bcon looks up matching bold, italic and bold italic faces for the main
monospace family on first use. For double-width characters supplied by
`font.cjk`, bcon can also use the family's bold face and add a slant for
bold italic. Install the matching faces where Fontconfig can find them.
If the requested face or glyph is missing or its advance is incompatible,
bcon keeps the synthetic style. No extra configuration is required.

For variable fonts with a single weight axis (`wght`), bcon uses the named
instance selected by Fontconfig for both shaping and rendering. To use
Regular and Bold, specify the family name, for example `cjk = "Noto Serif JP"`.
A direct file path starts at the font file's default weight, which can be
as light as Thin.

## Mouse and touchpad settings

On a desktop, the compositor configures pointing devices. bcon reads them directly, so it has settings of its own. `[mouse]` applies to mice, trackpoints and trackballs, `[touchpad]` to touchpads. Options you leave out keep the default of each device. Changes take effect when you save the file, and removing a line restores the default.

```toml
[mouse]
accel_speed = 0.3            # -1.0 (slowest) to 1.0 (fastest)
accel_profile = "flat"       # Same distance at any speed. "adaptive" accelerates fast motion
left_handed = true           # Swap the left and right buttons
middle_emulation = true      # Left and right together act as the middle button
scroll_factor = 1.5          # Scrolling distance, 0.1 to 10.0

[touchpad]
accel_speed = 0.3
scroll_factor = 0.7
click_method = "clickfinger" # Press with two fingers for a right click, three for a middle click
disabled_on_external_mouse = true
```

| Option | Section | Values |
|--------|---------|--------|
| `accel_speed` | both | `-1.0` to `1.0` |
| `accel_profile` | both | `"adaptive"`, `"flat"` |
| `left_handed`, `middle_emulation` | both | `true`, `false` |
| `scroll_factor` | both | `0.1` to `10.0`, default `1.0` |
| `scroll_method` | both | `"none"`, `"two_finger"`, `"edge"`, `"on_button_down"`, as far as the device supports it |
| `scroll_button` | `[mouse]` | `"left"`, `"right"`, `"middle"`, `"side"`, `"extra"`. Hold it and move to scroll with `"on_button_down"` |
| `scroll_button_lock` | `[mouse]` | `true`: press once to start scrolling and again to stop |
| `click_method` | `[touchpad]` | `"button_areas"`, `"clickfinger"` |
| `tap_button_map` | `[touchpad]` | `"left_right_middle"`, `"left_middle_right"` for taps with one, two and three fingers |
| `tap_and_drag`, `drag_lock` | `[touchpad]` | `true`, `false` |
| `disabled_on_external_mouse` | `[touchpad]` | `true`, `false` (default) |

`tap_to_click`, `natural_scroll` and `disable_while_typing` stay in `[mouse]` and apply to touchpads. `speed` in `[mouse]` multiplies the motion of every device after acceleration.

## Font Size

By default, bcon chooses the font size from the shorter side of the screen:

| Resolution | Size |
|------------|------|
| Up to 1440p (FHD, QHD) | 16 px |
| 2880×1800 | 20 px |
| 2160p (4K) | 24 px |
| 2880p (5K) | 32 px |

The size changes with the monitor when you switch displays. To use one fixed size on every monitor, set it:

```toml
[font]
size = 20.0
```

Setting `scale` in `[appearance]` also turns off the automatic size. It multiplies `size`, or 16 px if `size` is not set. Restart bcon after changing either setting.

You can also adjust at runtime with `Ctrl+Plus` / `Ctrl+Minus` (`Ctrl+0` to reset).
