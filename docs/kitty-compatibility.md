# Kitty graphics compatibility

[Japanese](kitty-compatibility.ja.md) · [Commands and configuration](kitty-apps.md) · [README](../README.md)

**Kitty by default** means no graphics option is needed after installation.
**Sixel by default** also displays images out of the box. See “How to use Kitty” if you specifically want Kitty graphics.

## Applications

| Application | Purpose | Tested version | In bcon | How to use Kitty | Comments |
| --- | --- | --- | --- | --- | --- |
| casty | Web browser | 1.5.0 | Kitty by default | `casty https://example.com` | Selects Kitty automatically. |
| kitten icat | Image viewer | 0.41.1 | Kitty by default | `kitten icat --transfer-mode=memory photo.png` | Local shared memory. Omit the option for automatic detection. |
| presenterm | Slide viewer | 0.16.1 | Kitty by default | `presenterm slides.md` | To select Kitty explicitly, run `presenterm --image-protocol kitty-local slides.md`. |
| rmpc | Music player | 0.12.0 | Kitty by default | `rmpc` | Requires MPD and cover art. |
| fzf | File finder | 0.76.0 | Pass a flag | [Image preview command](kitty-apps.md#fzf) | Tested with kitten icat 0.41.1. |
| terminal-code | Code editor | 0.4.7 | Setup required | `xvfb-run -a tode example.py` | [Running without X is experimental](kitty-apps.md#terminal-code). Tested on a development build of bcon. |
| Chafa | Image converter | 1.14.5 | Pass a flag | `chafa -f kitty photo.png` | Use `-f sixels` for Sixel. |
| timg | Image viewer | 1.6.0 | Pass a flag | `timg -p kitty photo.jpg` | Use this if you see block characters. |
| mpv | Video player | 0.40.0 | Pass a flag | `mpv --vo=kitty video.mp4` | Prefer inline transfer. Shared memory can drop frames. |
| Fastfetch | System info | 2.40.4 | Pass a flag | `fastfetch --kitty-direct "$PWD/logo.png"` | Local PNG only in this test. `--kitty` showed a text logo. |
| Neofetch | System info | 7.1.0 (`ccd5d9f`) | Pass a flag | `neofetch --kitty "$PWD/logo.png" --config none` | Requires kitty tools. |
| Überzug++ | Image layer | `13c8618` | Pass a flag | `ueberzug layer -o kitty` | The caller must send an image add command. |
| ranger | File manager | 1.9.4 (Debian 1.9.4-2) | Unsupported | See development build below | The release requires kitty in `TERM`. |
| ranger | File manager | [4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb) | Configure | `ranger --cmd='set preview_images true' --cmd='set preview_images_method kitty' ~/Pictures` | **Unreleased.** Requires Pillow. |
| Yazi | File manager | 26.9.1 | Sixel by default | `env KITTY_WINDOW_ID=1 yazi ~/Pictures` | [Experimental](kitty-apps.md#yazi). Affects child processes. Never export globally. |
| Viu | Image viewer | 1.7.0 (`3a1be37`) | Sixel by default | `viu photo.png` uses Sixel. No Kitty flag. | **Diagnostic build only.** Tested with viuer 0.12.0 and `use_sixel` disabled. |
| ratatui-image CLI | Image viewer | 13.0.0-rc.2 (`c3d6142`) | Kitty by default | `ratatui-image photo.png` | **Release candidate.** Selected shared memory. Other callers may differ. |

## Additional tests

| App | Purpose | Version | Behavior in bcon | How to use Kitty | Notes |
| --- | --- | --- | --- | --- | --- |
| tdf | PDF viewer | 0.5.0 | Kitty by default | `tdf demo.pdf` | Shared memory. Verified the next page with `j`. |
| mddog | Markdown viewer | 1.16.0 | Kitty by default | `mdd demo.md` | Displayed a PNG linked by a relative path. |
| desktui | VNC client | 0.4.0 | Kitty by default | `desktui --transfer shm --password-file .vpass 127.0.0.1:4` | Verified display and keyboard input with a VNC server inside the guest. |
| Chawan | Web browser | 0.5.4 | Enable image loading | `cha -o buffer.images=true URL` | Selected Kitty automatically. Also tested `-o display.image-mode=kitty`. |
| gnuplot | Plotting | 6.0.2 | Command option | `gnuplot -e "set term kittycairo size 600,360; plot sin(x)"` | Also tested `kittygd`. |
| Broot | File manager | 1.63.0 | Sixel by default | `broot --conf kitty.toml photos` | Put `kitty_graphics_display = "direct"` in `kitty.toml`. Select an image and press Ctrl+Right. Setting only `BROOT_GRAPHICS_PROTOCOL=kitty` produced block characters. |
| Pi | Coding agent | 1.10.0 | Environment variable | `PI_IMAGE_PROTOCOL=kitty pi` | Tested an image in a saved session. No image by default. |
| Neovim | Editor | 0.13.0 | Built-in Lua API | See command below | **Experimental API.** Verified PNG display and deletion without plugins. |
| Codex CLI | Coding agent | 0.178.0 | No image by default | No verified standard option | Ctrl+T showed only the image path. Kitty rendering worked when overriding terminal detection for diagnosis. |

To display a PNG in Neovim, run

```sh
nvim --clean -c "lua vim.ui.img.set(vim.fn.readblob('photo.png'),{row=3,col=4,width=32,height=9,zindex=50})"
```

We used a local test session for Pi and a mock API with `--no-daemon` for Codex CLI to check `view_image` results. We did not test external services.

## Neovim plugins

| Application | Purpose | Tested version | In bcon | How to use Kitty | Comments |
| --- | --- | --- | --- | --- | --- |
| image.nvim | Neovim images | `365e2ac` | Configure | `backend = "kitty", processor = "magick_cli"` | Kitty is the default backend. Tested a PNG via the plugin API and ImageMagick. |
| snacks.nvim | Neovim previews | `c3c86b1` | Configure | `image = { enabled = true, force = true }` → `nvim photo.png` | Tested a PNG with the terminal check overridden. |

## Libraries

| Application | Purpose | Tested version | In bcon | How to use Kitty | Comments |
| --- | --- | --- | --- | --- | --- |
| ratatui-image | Rust images | 13.0.0-rc.2 (`c3d6142`) | Automatic detection | [Rust usage](kitty-apps.md#ratatui-image) | The application controls protocol selection. |
| textual-image | Python images | 0.14.4 | Sixel by default | `python3 -c 'from textual_image.renderable.tgp import Image; from rich import print; print(Image("photo.png"))'` | Choose Kitty in Python. The generic `Image` prefers Sixel. |
| term-image | Python images | 0.7.2 | Force support | `python3 -c 'from term_image.image import KittyImage; KittyImage.forced_support=True; KittyImage.from_file("photo.png").draw()'` | **Experimental.** Bypasses capability checks. Limit to bcon. |

## Test conditions

On December 17, 2026, we checked decoder logs and visible pixels in a bcon pane on Debian under QEMU/KVM.
We used a development build of bcon (`89facd2` plus graphics and keyboard fixes) and Neovim 0.13.0. Short hashes identify tested Git commits.
Results may differ on bcon 1.9.1 or through SSH, tmux or Zellij.
