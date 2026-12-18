# Using Kitty graphics in bcon

[Japanese](kitty-apps.ja.md) · [Compatibility and tested versions](kitty-compatibility.md) · [README](../README.md)

Try these commands in a bcon pane with your own files. You can keep your usual `TERM` setting.

[Kitty Graphics protocol specification](https://sw.kovidgoyal.net/kitty/graphics-protocol/)

[Commands](#commands) · [Neovim plugins](#neovim-plugins) · [Libraries](#libraries) · [Troubleshooting](#troubleshooting) · [For app developers](#for-app-developers)

## Commands

bcon supports both Kitty Graphics and Sixel. Images usually display without extra settings, but some apps require you to select Kitty Graphics explicitly.

In a Debian KVM guest, we checked both the decoder log and screen pixels.
Multiplexers can change detection and transport.

Each screenshot shows Kitty Graphics in bcon. Click to view at full size. Aurora footage and stills come from [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/).

[Chafa](#chafa) · [timg](#timg) · [casty](#casty) · [mpv](#mpv) · [desktui](#desktui) · [fzf](#fzf) · [presenterm](#presenterm) · [rmpc](#rmpc) · [terminal-code](#terminal-code) · [Yazi](#yazi) · [Fastfetch](#fastfetch) · [kitten icat](#kitten-icat-0411) · [ranger](#ranger) · [Überzug++](#überzug) · [Neofetch](#neofetch) · [Viu](#viu) · [ratatui-image](#ratatui-image-cli)

Shared memory (SHM) requires the application and bcon to share access to the same memory objects. Use inline transfer over SSH. File transfer and shared memory are separate modes.

### Chafa

A command-line image viewer for displaying photos and illustrations in the terminal.

[Chafa](https://github.com/hpjansson/chafa/blob/6c19a0f/chafa/chafa-term-db.c#L689-L694) 1.14.5 uses a terminal database, environment variables and optional probes. Select Kitty explicitly with the following command.

```sh
chafa -f kitty photo.png
```

<a href="../demo/chafa.png"><img src="../demo/chafa.png" width="400" alt="Chafa displaying a multicolored wireframe surface"></a>

### timg

A terminal viewer for images and videos that can also show several pictures side by side.

[timg](https://github.com/hzeller/timg/blob/a401484/src/term-query.cc#L236-L342) 1.6.0 checks terminal names and XTVERSION before testing for Sixel. To select Kitty, run the following command.

```sh
timg -p kitty photo.jpg
```

<a href="../demo/kitty/timg.png"><img src="../demo/kitty/timg.png" width="400" alt="timg showing Earth and the aurora from orbit"></a>

### casty

A terminal web browser that uses headless Chrome to render pages with JavaScript and CSS without X11 or Wayland.

[casty](https://github.com/sanohiro/casty) 1.5.0 recognizes bcon for local file transfer. We tested automatic transfer and forced inline PNG.

```sh
casty https://example.com
```

<a href="../demo/casty.png"><img src="../demo/casty.png" width="400" alt="casty displaying a local bcon demo page"></a>

### mpv

A media player that can play music and render video directly in the terminal.

For local playback or SSH, start with the [Kitty output driver](https://mpv.io/manual/stable/#video-output-drivers-kitty) in mpv 0.40.0 using direct transfer.

```sh
mpv --vo=kitty video.mp4
```

For local playback as a regular user, you can also transfer frames through shared memory.

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

If mpv 0.40.0 skips frames due to [shared memory name reuse](performance.md#who-removes-the-shared-memory-name), use direct transfer.

<a href="../demo/mpv.png"><img src="../demo/mpv.png" width="400" alt="mpv playing aurora footage from the ISS"></a>

### desktui

A VNC client for controlling a remote desktop from the terminal.

Use shared memory between desktui 0.4.0 and bcon on the same machine. Substitute your VNC address and password file.

```sh
desktui --transfer shm --password-file .vpass 127.0.0.1:4
```

<a href="../demo/kitty/desktui.png"><img src="../demo/kitty/desktui.png" width="400" alt="desktui showing a terminal and clock on a VNC desktop"></a>

### fzf

A fuzzy finder that lets you preview files as you narrow down the results.

With [fzf](https://github.com/junegunn/fzf) and `kitten icat` installed, run this in a directory containing PNG files. Use the arrow keys to change previews.

Use shared memory locally.

```sh
printf '%s\n' ./*.png | fzf --layout=reverse --preview \
  'kitten icat --clear --transfer-mode=memory --stdin=no --place="${FZF_PREVIEW_COLUMNS}x${FZF_PREVIEW_LINES}@0x0" {}'
```

Use inline transfer over SSH.

```sh
printf '%s\n' ./*.png | fzf --layout=reverse --preview \
  'kitten icat --clear --transfer-mode=stream --stdin=no --place="${FZF_PREVIEW_COLUMNS}x${FZF_PREVIEW_LINES}@0x0" {}'
```

<a href="../demo/kitty/fzf.png"><img src="../demo/kitty/fzf.png" width="400" alt="fzf previewing a selected waveform on the right"></a>

### presenterm

A terminal presentation tool for showing Markdown slides with images.

Save `photo.png` next to `slides.md` and add this line to the slide.

```markdown
![demo](photo.png)
```

Open the slides with automatic detection.

```sh
presenterm slides.md
```

To select a [protocol](https://mfontanini.github.io/presenterm/configuration/settings.html), choose one of the following commands. We tested both locally.

Local file transfer

```sh
presenterm --image-protocol kitty-local slides.md
```

Inline transfer for SSH

```sh
presenterm --image-protocol kitty-remote slides.md
```

<a href="../demo/kitty/presenterm.png"><img src="../demo/kitty/presenterm.png" width="400" alt="presenterm showing a slide about the southern lights"></a>

### rmpc

A music client for Music Player Daemon (MPD) that displays album art alongside the play queue.

Place `cover.png` next to a track in MPD's library and start [rmpc](https://github.com/mierak/rmpc) during playback. We checked cover art during playback and after stopping.

```sh
rmpc
```

For a local MPD server on port 16600

```sh
MPD_HOST=127.0.0.1 MPD_PORT=16600 rmpc
```

<a href="../demo/kitty/rmpc.png"><img src="../demo/kitty/rmpc.png" width="400" alt="Album artwork beside the rmpc play queue"></a>

### terminal-code

A tool that brings the VS Code editor into the terminal using code-server.

We verified display, typing and saving with Ctrl+S in [terminal-code](https://terminal-code.com/) 0.4.7 with code-server 4.132.0. This requires the shared memory and keyboard fixes in bcon.

**With a virtual X server**, install Debian's `xvfb` and `xauth` packages first.

```sh
xvfb-run -a tode example.py
```

**Without X11 or Wayland (experimental)**, start the bundled renderer first. Run the following in Bash with 0.4.7 installed in its default location. Internal paths and the socket name depend on the version.

```bash
# Experimental. Locate terminal-code 0.4.7 and its bundled Pixel in the default installation.
app="$HOME/.local/lib/tode"
pixel="$app/node_modules/@zenbu-labs/pixel"

# Start the renderer in the background with a virtual screen, without X11 or Wayland.
"$pixel/electron/dist/pixel" "$pixel/dist/bootstrap.js" "$app/dist/app/daemon.js" \
  --ozone-platform=headless '--screen-info={8192x8192}' </dev/null >/dev/null 2>&1 &

# Wait up to about 10 seconds for the renderer’s Unix socket.
for i in {1..100}; do
  [ -S "${XDG_STATE_HOME:-$HOME/.local/state}/tode/daemon/v0.4.7.sock" ] && break
  sleep 0.1
done

# Open the file in the editor even if the wait timed out.
tode example.py
```

**Quit with Ctrl+Q, then Enter.** This released all shared buffers in our test. Requesting shutdown from another pane with the editor still open left 40 MiB allocated by the sender.

```sh
# This left shared memory allocated in testing. Prefer Ctrl+Q, then Enter.
# tode --shutdown
```

<a href="../demo/terminal-code.png"><img src="../demo/terminal-code.png" width="400" alt="Editing a Python file in terminal-code"></a>

### Yazi

A terminal file manager that previews images and documents as you move through a directory.

[Yazi 26.9.1](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-adapter/src/drivers/drivers.rs#L20-L58) normally selects Sixel in bcon. We tested both Kitty drivers using temporary overrides in test VMs. [Measurements](performance.md#yazi-previews-and-kitty-placement)

```sh
yazi ~/Pictures
```

To reduce the delay between previews, change the existing `[preview]` section
in `~/.config/yazi/yazi.toml` or add it if missing.

```toml
[preview]
image_delay = 0
```

This increases work while scrolling. Restore 30 ms if necessary.
It does not change the graphics driver.

To try Kitty Graphics previews, start Yazi with the following command.

```sh
env KITTY_WINDOW_ID=1 yazi ~/Pictures
```

This setting enables Kitty Graphics through [Yazi’s terminal detection](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-emulator/src/brand.rs#L51-L93). Set it only when launching Yazi because it can affect other applications.

The screenshot uses a wider preview pane.

<a href="../demo/yazi.png"><img src="../demo/yazi.png" width="400" alt="Yazi previewing a frame of the southern lights from the ISS"></a>

### Fastfetch

A system information tool that displays OS and hardware details alongside a custom logo.

[Fastfetch](https://github.com/fastfetch-cli/fastfetch/blob/0e3a118/src/logo/logo.c#L709-L729) 2.40.4 checks terminal process names. Use a local PNG. The plain `--kitty` option fell back to text in our VM.

```sh
fastfetch --kitty-direct "$PWD/logo.png"
```

<a href="../demo/fastfetch.png"><img src="../demo/fastfetch.png" width="400" alt="Fastfetch showing a colorful ring beside Debian system information"></a>

### kitten icat 0.41.1

A command bundled with kitty that displays image files directly in the terminal.

Select shared memory locally. Omit the option for automatic detection.

```sh
kitten icat --transfer-mode=memory photo.png
```

Check transfer support

```sh
kitten icat --detect-support
```

We also tested inline transfer for SSH locally.

```sh
kitten icat --transfer-mode=stream photo.png
```

<a href="../demo/kitty/icat.png"><img src="../demo/kitty/icat.png" width="400" alt="kitten icat displaying a wireframe plot"></a>

### ranger

A file manager with Vim-style navigation and a preview pane for the selected file.

For [4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb), install Pillow and add these settings to `~/.config/ranger/rc.conf`. Debian 1.9.4-2 requires kitty in `TERM` and rejects bcon.

```text
set preview_images true
set preview_images_method kitty
```

<a href="../demo/kitty/ranger.png"><img src="../demo/kitty/ranger.png" width="400" alt="ranger showing an aurora preview beside the file list"></a>

### Überzug++

A helper that lets file managers and other apps place images at specific positions in the terminal.

Start the layer and send an image add command from the calling application.

```sh
ueberzug layer -o kitty
```

<a href="../demo/kitty/ueberzug.png"><img src="../demo/kitty/ueberzug.png" width="400" alt="Überzug++ displaying overlapping colored curves"></a>

### Neofetch

A tool that prints system details such as the OS and shell beside a logo.

Install the kitty tools first.

```sh
neofetch --kitty "$PWD/logo.png" --config none
```

<a href="../demo/kitty/neofetch.png"><img src="../demo/kitty/neofetch.png" width="400" alt="Neofetch showing system information and a custom logo"></a>

### Viu

A command-line image viewer written in Rust that displays pictures in the terminal.

```sh
viu photo.png
```

Stock Viu 1.7.0 uses Sixel with this command. The screenshot shows Kitty Graphics in a **diagnostic build** with viuer’s `use_sixel` disabled.

<a href="../demo/kitty/viu-test.png"><img src="../demo/kitty/viu-test.png" width="400" alt="Waveforms displayed by a diagnostic build of Viu"></a>

### ratatui-image CLI

The bundled CLI (13.0.0-rc.2) automatically selected Kitty Graphics over shared memory with this command.

```sh
ratatui-image photo.png
```

<a href="../demo/kitty/ratatui-image.png"><img src="../demo/kitty/ratatui-image.png" width="400" alt="The ratatui-image CLI showing a plot and the detected Kitty protocol"></a>

### Bash and Zsh aliases

To default to Kitty Graphics under the usual command names in a local bcon shell, add the aliases you want to `~/.bashrc` or `~/.zshrc`. Feel free to rename them.

Choose a local PNG for Fastfetch. The mpv alias uses shared memory. [We observed dropped frames with mpv 0.40.0](performance.md#december-15-2026-console-transfers), so omit `--vo-kitty-use-shm=yes` on that version.

```sh
if [ "${TERM_PROGRAM:-}" = bcon ] && [ -z "${TMUX:-}${STY:-}${ZELLIJ:-}${SSH_CONNECTION:-}${SSH_TTY:-}" ]; then
    alias timg='timg -p kitty'
    alias chafa='chafa -f kitty'
    alias mpv='mpv --vo=kitty --vo-kitty-use-shm=yes'
    if [ -r "$HOME/Pictures/logo.png" ]; then
        alias fastfetch='fastfetch --kitty-direct "$HOME/Pictures/logo.png"'
    fi
fi
```

Examples in a new shell

```sh
timg photo.jpg
chafa photo.png
mpv video.mp4
fastfetch
```

To bypass an alias for one invocation, prefix the program name with `command`.

```sh
command mpv --vo=kitty --vo-kitty-use-shm=no video.mp4
```

## Neovim plugins

### image.nvim

A Neovim plugin that displays images inline in documents such as Markdown files.

We tested with ImageMagick and the plugin’s rendering API.

```lua
require("image").setup({ backend = "kitty", processor = "magick_cli" })
```

<a href="../demo/kitty/image-nvim.png"><img src="../demo/kitty/image-nvim.png" width="400" alt="image.nvim rendering a plot inside a Markdown buffer"></a>

### snacks.nvim

A collection of Neovim utilities that includes an image previewer.

Add this field to the plugin settings and open a PNG.

```lua
image = { enabled = true, force = true },
```

<a href="../demo/kitty/snacks-nvim.png"><img src="../demo/kitty/snacks-nvim.png" width="400" alt="An aurora image opened in Neovim with snacks.nvim"></a>

## Libraries

### ratatui-image

An image widget for Ratatui, a Rust framework for terminal interfaces.

In Rust, use `Picker::from_query_stdio()` to detect the graphics protocol and cell size. [Rust examples](https://github.com/benjajaja/ratatui-image/tree/c3d6142/examples) · [Try the bundled CLI](#ratatui-image-cli)

### textual-image 0.14.4

A Python library for adding images to terminal apps built with Textual or Rich.

The default prefers Sixel. Select Kitty explicitly in Python.

```python
from rich import print
from textual_image.renderable.tgp import Image

print(Image("photo.png"))
```

<a href="../demo/kitty/textual-image.png"><img src="../demo/kitty/textual-image.png" width="400" alt="Color waveforms rendered by textual-image"></a>

### term-image 0.7.2

A Python library for displaying, sizing and positioning images in the terminal.

The library checks terminal identity after probing. Limit this override to bcon because it bypasses those checks.

```python
from term_image.image import KittyImage

KittyImage.forced_support = True
KittyImage.from_file("photo.png").draw()
```

<a href="../demo/kitty/term-image.png"><img src="../demo/kitty/term-image.png" width="400" alt="Intersecting waves rendered by term-image"></a>

## Troubleshooting

Try this outside tmux or Zellij.

```sh
chafa -f kitty photo.png
```

Over SSH use inline
transport. Fastfetch's `--kitty-direct` passes a local path that bcon cannot
open on a remote machine. For local failures check [permissions](permissions.md).
If mpv 0.40.0 drops frames, omit `--vo-kitty-use-shm=yes`.

## For app developers

If your app supports Kitty graphics, we'd love to see it display images automatically in bcon.

We recommend a [Kitty graphics query](https://sw.kovidgoyal.net/kitty/graphics-protocol/#querying-support-and-available-transmission-mediums) (`a=q`) to check support.
If your app uses terminal names, please recognize `TERM_PROGRAM=bcon` or `bcon <version>` in the XTVERSION response. The default `TERM` is `xterm-256color`.

## Source review

A direct RGB probe with image ID 31 returned `i=31;OK` before the primary
device attributes response. The identical probe with Yazi's ID 278941603
also succeeded. The primary attributes include Sixel support. An application
can detect both and still choose Sixel.

Versions and build options matter.

| Application | How it decides |
| --- | --- |
| [kitten icat](https://github.com/kovidgoyal/kitty/blob/1676cad/kittens/icat/main.go#L284-L309) | In detection mode it checks direct, file and shared memory support independently. |
| [ranger](https://github.com/ranger/ranger/blob/4bd20bb/ranger/ext/img_display.py#L778-L814) | With `preview_images` enabled and `preview_images_method kitty`, probes using a temporary file and selects a transfer method. |
| [Viu](https://github.com/atanunq/viu/blob/3a1be37/src/config.rs#L47) | [viuer 0.12](https://docs.rs/crate/viuer/0.12.0/source/src/printer/kitty.rs) tests inline support followed by local file access. |
| [ratatui-image](https://github.com/benjajaja/ratatui-image/blob/c3d6142/src/picker.rs#L645-L720) | Its querying picker prefers Kitty when available, subject to terminal-specific exclusions. Callers can override it. |
| [Überzug++](https://github.com/jstkdng/ueberzugpp/blob/13c8618/src/terminal.cpp#L217-L225) | Sends a direct Kitty query. Other available outputs can take precedence. |
| [image.nvim](https://github.com/3rd/image.nvim/blob/365e2ac/lua/image/init.lua#L16-L20) | Kitty is the default backend. |
| [snacks.nvim](https://github.com/folke/snacks.nvim/blob/c3c86b1/lua/snacks/image/terminal.lua#L7-L36) | Checks terminal identity. Its image module also has a [force option](https://github.com/folke/snacks.nvim/blob/c3c86b1/lua/snacks/image/init.lua#L217-L220). |

Keep the reported terminal identity accurate. Setting `TERM=xterm-kitty`
changes what applications expect from terminfo. Inventing `KITTY_WINDOW_ID`
or `KITTY_PID` can also make clients assume kitty-specific window management
or remote control. For name-based clients the next step is a targeted
upstream change recognizing bcon, with a successful protocol probe where
possible. Preserve Sixel for clients choosing it and fall back to inline
transfer when local paths are inaccessible. No broader file permissions
are required.
