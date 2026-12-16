# Installation Guide

English | **[Japanese](installation.ja.md)**

<a name="start-bcon"></a>

## Quick Start

We recommend **rootless startup** for your first run. [Install bcon for your distribution](#supported-systems), then log in as a regular user on a free local text console (try `Ctrl+Alt+F3`).

```bash
bcon
```

Leave `getty` enabled. You can start bcon without `sudo` or a config file. Type `exit` in the last shell to return to your original shell.

[User settings](#user-config) · [Start automatically after login](#autostart) · [Use bcon at the login prompt (systemd)](#systemd)

### What is a virtual console?

Linux lets you switch between workspaces (virtual consoles) while keeping your desktop open. For example, if GNOME is on `tty2`, press `Ctrl+Alt+F3` to switch to `tty3` and `Ctrl+Alt+F2` to return. Run `sudo fgconsole` in a desktop terminal to check its console number.

## Supported Systems

You need a local Linux console with DRM/KMS. Follow the instructions for your distribution, then [try bcon](#quick-start).

<details>
<summary><strong>Ubuntu / Debian / Raspberry Pi OS</strong></summary>

```bash
sudo apt update
sudo apt install curl gpg ca-certificates
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon
```

The bcon package installs DejaVu Sans Mono for terminal text. You can use another monospace font if you prefer.

**Recommended** · Install an emoji font such as Noto Color Emoji. Skip this step if you already have an emoji font you like.

```bash
sudo apt install fonts-noto-color-emoji
```

**Recommended** · Install a [Nerd Font](#nerd-font) for icons and symbols in Yazi, `eza --icons` and Starship.

**Optional** · CJK fonts for Chinese, Japanese and Korean text

```bash
sudo apt install fonts-noto-cjk
```

**Optional** · For Japanese input, install the following packages and [configure Fcitx5](#japanese-input).

```bash
sudo apt install --no-install-recommends fcitx5 fcitx5-mozc dbus-daemon
```

<details>
<summary><strong>Build selection and older installations</strong></summary>

The installer selects the appropriate build automatically. Both have the same features.

| Distribution | glibc | apt suite |
|---|---|---|
| Ubuntu 24.04+, Debian 13 (trixie)+ | 2.39+ | `stable` |
| Ubuntu 22.04, Debian 12 (bookworm), Raspberry Pi OS (bookworm, 64-bit) | 2.34+ | `legacy` |

Ubuntu 20.04 and Debian 11 (bullseye) ship glibc 2.31 and are not supported.
Run `ldd --version` to check what you have.

On Ubuntu 22.04 or Debian 12, if bcon reports `version 'GLIBC_2.39' not found` or `apt upgrade` keeps bcon back, rerun the installer to switch to the `legacy` build.

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon
```

</details>

</details>

<details>
<summary><strong>Arch Linux</strong></summary>

Install the [AUR package maintained by kay-ws](https://aur.archlinux.org/packages/bcon) as your regular user. The package includes the session files and `/etc/bcon/config.toml`.

```bash
yay -S bcon
sudo pacman -S --needed ttf-dejavu
```

Terminal text requires a monospace font. DejaVu Sans Mono is one example. Skip the `pacman` command above if you already have a monospace font you like.

**Recommended** · Install an emoji font such as Noto Color Emoji. Skip this step if you already have an emoji font you like.

```bash
sudo pacman -S --needed noto-fonts-emoji
```

**Recommended** · Install a Nerd Font for icons and symbols in Yazi, `eza --icons` and Starship. bcon detects installed fonts at startup.

```bash
sudo pacman -S --needed ttf-dejavu-nerd
```

**Optional** · CJK fonts for Chinese, Japanese and Korean text

```bash
sudo pacman -S --needed noto-fonts-cjk
```

**Optional** · For Japanese input, install the following packages and [configure Fcitx5](#japanese-input).

```bash
sudo pacman -S --needed dbus fcitx5 fcitx5-mozc
```

For the systemd login console, run `sudoedit /etc/bcon/config.toml` to enable Japanese input. If the file has no `[terminal]` section, append these two lines. If it already has one, set `ime = true` in that section.

```toml
[terminal]
ime = true
```

<details>
<summary><strong>Installing yay</strong></summary>

```bash
sudo pacman -S --needed git base-devel
git clone https://aur.archlinux.org/yay.git
cd yay && makepkg -si
```

</details>

</details>

<details>
<summary><strong>Fedora</strong></summary>

Available from the first [release with RPM assets](https://github.com/sanohiro/bcon/releases). Install curl if missing. Check the signing key fingerprint when prompted. Subsequent updates use the normal distribution tools.

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo dnf install bcon
```

The bcon package installs DejaVu Sans Mono for terminal text. You can use another monospace font if you prefer.

**Recommended** · Install an emoji font such as Noto Color Emoji. Skip this step if you already have an emoji font you like.

```bash
sudo dnf install google-noto-color-emoji-fonts
```

**Recommended** · Install a [Nerd Font](#nerd-font) for icons and symbols in Yazi, `eza --icons` and Starship.

**Optional** · CJK fonts for Chinese, Japanese and Korean text

```bash
sudo dnf install --setopt=install_weak_deps=False google-noto-sans-cjk-jp-fonts
```

**Optional** · For Japanese input, install the following packages and [configure Fcitx5](#japanese-input).

```bash
sudo dnf install --setopt=install_weak_deps=False fcitx5 fcitx5-mozc dbus-daemon
```

Tested on Fedora Cloud Base 45 x86_64 in QEMU with SELinux enforcing. The standard Noto COLRv1 font works.

</details>

<details>
<summary><strong>openSUSE Leap / Tumbleweed</strong></summary>

Available from the first [release with RPM assets](https://github.com/sanohiro/bcon/releases). Install curl if missing. Check the signing key fingerprint when prompted. Subsequent updates use the normal distribution tools.

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo zypper refresh bcon
sudo zypper install bcon
```

The bcon package installs DejaVu Sans Mono for terminal text. You can use another monospace font if you prefer.

**Recommended** · Install an emoji font such as Noto Color Emoji. Skip this step if you already have an emoji font you like.

```bash
sudo zypper install google-noto-coloremoji-fonts
```

**Recommended** · Install a [Nerd Font](#nerd-font) for icons and symbols in Yazi, `eza --icons` and Starship.

**Optional** · CJK fonts for Chinese, Japanese and Korean text

```bash
sudo zypper install --no-recommends google-noto-sans-cjk-fonts
```

**Optional** · For Japanese input, install the following packages and [configure Fcitx5](#japanese-input).

Run only the command for your version.

```bash
# Leap 16.0
sudo zypper install --no-recommends fcitx5 fcitx5-anthy dbus-1-daemon
```

```bash
# Tumbleweed
sudo zypper install --no-recommends fcitx5 fcitx5-mozc dbus-1-daemon
```

Tested on Leap 16.0 and Tumbleweed 20261210 Minimal VM Cloud (x86_64) in QEMU. If img2sixel produces no output, try `chafa -f sixels image.png`.

</details>

---

<a name="nerd-font"></a>

<details>
<summary><strong>Nerd Font icons (recommended for all distributions)</strong></summary>

Skip this step if you installed `ttf-dejavu-nerd` on Arch Linux.

Paste the entire block into Bash or `sh` as a regular user. It uses `sudo` to install DejaVuSansM Nerd Font Mono for all users and refresh the font cache.

```sh
(
    set -e
    font=$(mktemp)
    trap 'rm -f "$font"' EXIT
    curl -fsSL https://raw.githubusercontent.com/ryanoasis/nerd-fonts/v3.4.0/patched-fonts/DejaVuSansMono/Regular/DejaVuSansMNerdFontMono-Regular.ttf -o "$font"
    echo "f0ad5d5e932a02c7c0169b67bb4a7a1d8ecde33ab42c7d584b4c91cebef98300  $font" | sha256sum -c -
    sudo install -Dm644 "$font" /usr/local/share/fonts/DejaVuSansMNerdFontMono-Regular.ttf
    sudo fc-cache -f
)
```

</details>

<a name="japanese-input"></a>

<details>
<summary><strong>Configure Japanese input (optional, all distributions)</strong></summary>

Run `bcon --init-config=user,jp` for your own account or `sudo bcon --init-config=system,jp` for the systemd service. If you already have a [config file](configuration.md#config-file-locations), set `ime = true` under `[terminal]` instead.

For a fresh Fcitx5 profile, run the following as the login user before starting Fcitx5. Choose `anthy` on Leap 16.0 and `mozc` elsewhere. Change both occurrences of `us` for another keyboard layout. If a profile already exists, add the engine to its active group.

```sh
. /etc/os-release
engine=mozc
if [ "$ID" = opensuse-leap ]; then engine=anthy; fi
mkdir -p ~/.config/fcitx5
if [ ! -e ~/.config/fcitx5/profile ]; then
    cat >"$HOME/.config/fcitx5/profile" <<PROFILE
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=$engine

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=$engine
Layout=

[GroupOrder]
0=Default
PROFILE
fi
```

Use Ctrl+Space to toggle input. Type `nihongo`, then press Space and Enter to commit 日本語.

**Emacs users:** Ctrl+Space conflicts with `set-mark-command` (C-SPC). To use Super(Win)+Space instead:

```bash
mkdir -p ~/.config/fcitx5
cat >> ~/.config/fcitx5/config << 'EOF'
[Hotkey/TriggerKeys]
0=Super+space
EOF
```

</details>

## Startup options

<a name="user-config"></a>

### Create a user config (optional)

After installing fonts, choose one command to create `~/.config/bcon/config.toml`.

| Example | Command |
|---|---|
| Default | `bcon --init-config=user` |
| [Japanese input](#japanese-input) | `bcon --init-config=user,jp` |
| Vim keybindings | `bcon --init-config=user,vim` |
| Emacs keybindings + Japanese input | `bcon --init-config=user,emacs,jp` |

[Available presets](configuration.md#available-presets) · [Keybindings](keybinds.md)

<a name="autostart"></a>

<details>
<summary><strong>Start automatically after login (rootless)</strong></summary>

Add this at the end of the login file your shell already reads (`~/.bash_profile` or `~/.profile` for Bash or `~/.zprofile` for Zsh). Use a free VT. Leave the system getty enabled.

```bash
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
```

This leaves SSH and desktop logins alone. Exit bcon to log out. Remove the block to undo.

</details>

<a name="systemd"></a>

<details>
<summary><strong>Use bcon at the login prompt (systemd)</strong></summary>

The service replaces `getty` on one console and starts bcon at boot, before login. Set it up from another console or over SSH.

### 1. Create the system config

You can keep your user config. The service does not read the signed-in user’s settings.

If `/etc/bcon/config.toml` already exists (as on Arch Linux with the AUR package), edit it and continue to step 2.

| Example | Command |
|---|---|
| Default | `sudo bcon --init-config=system` |
| Vim keybindings + [Japanese input](#japanese-input) | `sudo bcon --init-config=system,vim,jp` |

### 2. Enable automatic startup

Linux lets you switch between multiple workspaces (virtual consoles) on one monitor. Your desktop occupies one of them. Choose a free console for bcon. This example uses `tty2`. Avoid `tty1` because it may conflict with the login screen.

> **Using bcon alongside your desktop**
>
> Run `sudo fgconsole` in a desktop terminal to check its console number. For example, if GNOME uses `tty2` and `tty3` is free, replace `tty2` with `tty3` in both commands below and in the restore instructions. Press `Ctrl+Alt+F3` for bcon and `Ctrl+Alt+F2` to return to your desktop.

```bash
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
```

Do not also start bcon from your login file on the same console.

### 3. Switch to bcon

Starting the service leaves your current screen in view. To switch from `tty1` to bcon on `tty2` and back, use either the shortcuts or the commands below.

The `2` in both `Ctrl+Alt+F2` and `sudo chvt 2` is the number of the console you switch to (`tty2`).

| Action | Keyboard | Command |
|---|---|---|
| Show bcon on tty2 | `Ctrl+Alt+F2` | `sudo chvt 2` |
| Return to tty1 in this example | `Ctrl+Alt+F1` | `sudo chvt 1` |

Switching away keeps your bcon session running. Running `chvt` over SSH switches the screen on the remote machine.

<details>
<summary><strong>Restore the default login and review service restrictions</strong></summary>

Restore the default login before uninstalling.

```bash
sudo systemctl disable --now bcon@tty2
sudo systemctl enable --now getty@tty2
```

The bundled service limits some administrative tasks even when you use `sudo`. For those tasks, log in from a standard text console or over SSH.

</details>

</details>

<details>
<summary><strong>Choose bcon at the desktop login screen</strong></summary>

If your display manager lists the packaged bcon session, select it at login.

On Arch Linux, the AUR 1.7.1-1 desktop session looks for `/usr/local/bin/bcon` but installs bcon in `/usr/bin`. With that version, launch bcon directly from a text console or use the systemd login console.

</details>

## Build from source

<details>
<summary><strong>Set up the build environment on Ubuntu / Debian</strong></summary>

```bash
# Build dependencies
sudo apt install \
    libdrm-dev libgbm-dev \
    libegl1-mesa-dev libgles2-mesa-dev \
    libxkbcommon-dev libinput-dev libudev-dev \
    libdbus-1-dev libwayland-dev \
    libfontconfig1-dev libfreetype-dev \
    libseat-dev libsystemd-dev \
    pkg-config cmake clang

# Run from the repository root with stable Rust installed
cargo build --locked --release
```

To try the build, log in on a free console and run `./target/release/bcon` from the repository root.

</details>
