# Configuration

English | **[Japanese](configuration.ja.md)**

## Config File Locations

| How you start bcon | File to edit |
|---|---|
| Bundled systemd service | `/etc/bcon/config.toml` (system settings) |
| Running `bcon` yourself | `~/.config/bcon/config.toml` (user settings) |

Priority is **user settings → system settings → built-in defaults**. Only specify what you want to change.
The bundled service uses root’s user settings.

## Generating a Config File: `--init-config`

- Run `sudo bcon --init-config=system` to create the system configuration.
- Run `bcon --init-config=user` to create your user configuration.

bcon asks before overwriting an existing file.

## Available Presets

Append presets to the command. For example, run `sudo bcon --init-config=system,vim,jp` for system-wide Vim shortcuts and Japanese input.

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

## Clipboard and image permissions

**casty and mpv work with the default settings.** Even when systemd starts bcon, shared memory is available once you sign in as a regular user.

### Copy and paste

- **In bcon**, press `Ctrl+Shift+C` to copy selected text and `Ctrl+Shift+V` to paste.
- **In casty**, press `Ctrl+V` to paste. You can leave `allow_clipboard_read` set to `false`.

Panes and tabs opened from the same login share a clipboard. A new login starts with an empty clipboard.

### Kitty image transfers

| Where you run the app | Transfer methods |
|---|---|
| Locally as a regular user | Direct, file, temporary file and shared memory |
| On another machine over SSH | Direct transfer. Remote files and shared memory are unavailable to bcon. |
| At the login prompt or logged in as root | Direct only |

[mpv examples](../README.md#video-playback-with-mpv) · [Size limits and file handling](kitty-graphics-status.md#transfer-modes)

### Changing permissions

You can change these settings under `[security]` in `config.toml`.

| Setting | Default | What changes |
|---|---|---|
| `allow_clipboard_read` | `false` | Set to `true` to let apps, including those on an SSH server, read your clipboard without a paste action. |
| `allow_kitty_remote` | `true` | Set to `false` to allow only direct transfers and files from your private temporary directories. This disables shared memory. |

**Over SSH**, remote apps can by default ask bcon to read local files as images. bcon may remove temporary files or shared memory after transfer. These operations use the local login account’s permissions.

**If shared memory does not work**, check for an old `allow_kitty_remote = false` setting or a configuration error at startup.

## Japanese input

[Set up Fcitx5](installation.md#japanese-input) and set `ime = true` under `[terminal]`. The `jp` preset already enables it.
Use the Fcitx5 shortcut (usually `Ctrl+Space`) to switch between Japanese and Latin input.

## Configuration File Example

```toml
[font]
main = "JetBrains Mono"             # Ligature font recommended (see Recommended Fonts)
cjk = "Noto Sans CJK JP"           # or full path: "/usr/share/fonts/.../X.ttf"
emoji = "Noto Color Emoji"
symbols = "Hack Nerd Font Mono"
size = 16.0                          # Font size in px (default: 16.0)
render_mode = "lcd"
lcd_filter = "light"

[keybinds]
# Optional OSC 133 prompt navigation, unbound by default
previous_prompt = "ctrl+shift+pageup"
next_prompt = "ctrl+shift+pagedown"
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
screenshot = ["printscreen", "ctrl+shift+s"]
select_left = ["shift+left"]     # also select_right/up/down/home/end

[terminal]
scrollback_lines = 10000
# ime = true                 # Enable Japanese input

[keyboard]
repeat_delay = 400           # Key repeat delay (ms)
repeat_rate = 30             # Key repeat rate (ms)
xkb_layout = "us"            # XKB keyboard layout
xkb_options = "ctrl:nocaps"  # XKB options (Caps Lock as Ctrl)

[mouse]
speed = 1.0                  # Cursor speed multiplier (default: 1.0)
                             # Auto-scaled by resolution (e.g. 2.0x on 4K)

[display]
prefer_external = true       # Prefer external monitors (HDMI/DP) over internal
auto_switch = true           # Switch when a higher-priority monitor connects
resolution = "auto"          # Physical mode before rotation
rotation = 0                 # Clockwise degrees: 0, 90, 180, or 270; restart to apply

[drm]
device = "auto"              # "auto" probes each GPU and selects one with a connected display
                             # or explicit path: "/dev/dri/card1"

[notifications]
enabled = true               # Enable OSC 9/99 notifications (default: true)

[paths]
screenshot_dir = "~/Pictures"
clipboard_file = ""          # Use memory for the clipboard (default)
```

Unprivileged sessions can set `paths.clipboard_file` to a private file owned by the user.

Screenshots are saved with mode 0600. In a root service, all open panes and visible notifications must belong to the same non-root login account. The writer runs as that user and resolves `~` to their home. The destination directory must already exist.

## Display settings

Settings in `[display]` apply to all monitors. To customize one screen, find its monitor ID with `bcon --list-modes`. See [per-monitor examples and priority](display-selection.md).

Restart bcon after changing resolution or rotation. For `bcon@tty2.service`, edit `/etc/bcon/config.toml`, save your work and run `sudo systemctl restart bcon@tty2`.

### Display resolution

The default `resolution = "auto"` chooses whichever of the current and preferred resolutions has more pixels. For example, if the monitor prefers 1280×800 and Linux has already applied `video=1920x1080`, bcon keeps 1920×1080. If Linux starts at 1024×768, bcon switches to 1280×800.

### Display rotation

For portrait orientation, set `rotation = 90` or `270`. If you see colored edges on text, try `render_mode = "grayscale"` in `[font]` or set `lcd_subpixel` to match the rotated panel layout (`rgb`, `bgr`, `vrgb`, `vbgr`).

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
symbols = "Hack Nerd Font Mono"    # by name (recommended)
# symbols = "/usr/local/share/fonts/HackNerdFontMono-Regular.ttf"  # by path
```

The `symbols` font is used as fallback for Powerline glyphs (U+E000-U+F8FF) and Nerd Font icons. If not specified, bcon auto-detects installed Nerd Fonts via fontconfig.

Note: Powerline arrow glyphs (E0B0-E0B7) are drawn programmatically for pixel-perfect rendering regardless of font.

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

## Font Size

The default font size is `16.0` (px). For high-resolution displays, increase the size for readability:

| Resolution | Recommended size |
|------------|-----------------|
| 1080p (FHD) | 16.0 (default) |
| 1440p (QHD) | 18.0 – 20.0 |
| 2160p (4K) | 22.0 – 28.0 |

```toml
[font]
size = 24.0
```

You can also adjust at runtime with `Ctrl+Plus` / `Ctrl+Minus` (`Ctrl+0` to reset).
