# Installation Guide

English | **[Japanese](installation.ja.md)**

## Supported Systems

Open your distribution below. These examples start with a minimal installation and a local Linux console with DRM/KMS. The commands also work on desktops.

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

<details open>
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

When creating a bcon configuration, append `,jp` to the preset in the startup instructions. Use `sudo bcon --init-config=system,jp` for the login console or `bcon --init-config=user,jp` for per-user startup. If a configuration already exists, including the one shipped by the AUR package, set `ime = true` under `[terminal]` in that file.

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

## Start bcon

For details on the settings used below, see the [`--init-config` options](configuration.md#generating-a-config-file---init-config), [available presets](configuration.md#available-presets), and [keybindings](keybinds.md).

### What is a virtual console?

A virtual console is an independent Linux workspace you can switch to on the same monitor.

When started by systemd, bcon uses one virtual console. This guide uses `tty2` as an example. You can choose any available console.

By default, systemd starts a login prompt when you switch to an unused console from `tty1` through `tty6`. Your desktop also runs on a virtual console (tty).

> [!NOTE]
> **You can use bcon alongside your desktop.**
> Recent GNOME systems with GDM often use `tty1` for the login screen and **`tty2`** for the desktop. Run `sudo fgconsole` in a desktop terminal to check which console you’re using.
>
> If it prints `2` and `tty3` is free, run these commands in place of step 2 below. You can leave `bcon@.service` unchanged.
>
> ```bash
> sudo systemctl disable getty@tty3
> sudo systemctl enable --now bcon@tty3
> ```
>
> Press `Ctrl+Alt+F3` to switch to bcon and `Ctrl+Alt+F2` to return to your desktop. Use `tty3` when restoring the standard login prompt as well.

<details open>
<summary><strong>Run bcon at the login prompt (systemd, recommended)</strong></summary>

On **Arch Linux**, skip to **step 2**. The AUR package already includes `/etc/bcon/config.toml`.

Run these commands from another console or over SSH. Install fonts first. Japanese input requires `dbus-daemon` (included in the Arch Linux `dbus` package above).

### 1. Generate the configuration file (except on Arch Linux)

```bash
# Append ,vim or ,emacs for keybindings and ,jp for Japanese input.
# Example  sudo bcon --init-config=system,vim,jp
sudo bcon --init-config=system
```

### 2. Enable automatic startup

> You can use `tty1`, but we recommend avoiding it because it may conflict with the system login screen.
>
> If `tty2` is in use, replace `tty2` in both commands below with a free console such as `tty3`.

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
<summary><strong>Run bcon for your user only</strong></summary>

Install your fonts before generating the configuration. Switch to a free text console (for example Ctrl+Alt+F2) and log in. Run as your regular user. Skip configuration generation if you already have a config.

```bash
# Append ,vim or ,emacs for keybindings and ,jp for Japanese input.
# Example  bcon --init-config=user,emacs,jp
bcon --init-config=user
bcon
```

**Optional automatic startup after login**

Add this at the end of the login file your shell already reads (`~/.bash_profile` or `~/.profile` for Bash or `~/.zprofile` for Zsh). Use a free VT. Leave the system getty enabled.

```bash
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
```

This leaves SSH and desktop logins alone. Exit bcon to log out. Remove the block to undo.

</details>

<details>
<summary><strong>Desktop login and rootless mode</strong></summary>

If your display manager lists the packaged bcon session, select it at login.

On Arch Linux, the AUR 1.7.1-1 desktop session looks for `/usr/local/bin/bcon` but installs bcon in `/usr/bin`. With that version, use the systemd login console or launch bcon directly from a text console.

To try bcon as a regular user, log in on a free text console (often Ctrl+Alt+F3 on GNOME) and run `bcon`. Leave getty enabled. No `sudo` is needed.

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
