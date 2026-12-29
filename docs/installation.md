# Installation Guide

English | **[Japanese](installation.ja.md)**

<a name="start-bcon"></a>

## Quick Start

After [installation](#supported-systems), we recommend running bcon **as a regular user (rootless)** on a local Linux text console.

```bash
bcon
```

Type `exit` to quit.

[User settings](#user-config) · [Start automatically after login](#autostart) · [Use bcon at the login prompt (systemd)](#systemd)

## Supported Systems

You need a local Linux console with DRM/KMS. Once you install bcon for your distribution, [try it](#quick-start) without a config file.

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

**Optional** · Packages for Japanese input ([configure Fcitx5 later](#japanese-input))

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

**Optional** · Packages for Japanese input ([configure Fcitx5 later](#japanese-input))

```bash
sudo pacman -S --needed dbus fcitx5 fcitx5-mozc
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

**Optional** · Packages for Japanese input ([configure Fcitx5 later](#japanese-input))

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

**Optional** · Packages for Japanese input ([configure Fcitx5 later](#japanese-input))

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

<details>
<summary><strong>NixOS</strong></summary>

Available through the package output of the flake in the repo or through the NixOS module also exposed through the flake in the repo. This requires building bcon from source.

Adding the flake to flake inputs.
```nix
{
    inputs = {
        bcon.url = "github:sanohiro/bcon";
    };
}
```

Then (if using the module) in any NixOS configuration file.
```nix
imports = [ inputs.bcon.nixosModules.bcon ];
```

Then you can use the module in any NixOS configuration file (only if using the module, having done the step above).
```nix
programs.bcon = {
    enable = true; # Enables bcon
    # An array of names in the format tty{n} showing which ttys should have bcon enabled
    # This also accepts `all` for every tty up to logind's `NAutoVTs`, except the one logind reserves (tty6 by default)
    ttys = [ "tty2" ];
    # The nix for settings which will be written to bcon's `/etc/bcon/config.toml`
    # The configs below are not the default but are an example used to show how this works
    # It maps to (in toml):
    # [font]
    # main = "JetBrainsMono Nerd Font Mono"
    # emoji = "Noto Color Emoji"
    # size = 18
    settings = {
        font = {
            main = "JetBrainsMono Nerd Font Mono";
            emoji = "Noto Color Emoji";
            size = 18;
        };
    };
    # The value of `RUST_LOG` for the systemd services setup for bcon
    logLevel = "info";
    # Any extra environment variables for the bcon services, merged over the module's defaults
    extraEnvironment = { EXAMPLE = "value"; };
    # Adds a polkit power rule which lets any user who is a member of `wheel` reboot, power off and inhibit the lid switch from bcon
    polkitPowerRules = false;
    # Disables WirePlumber's Bluetooth seat monitoring so Bluetooth audio keeps working from a bcon session
    disableBluezSeatMonitoring = false;
};
```

bcon replaces the login on each console in `ttys`. If you use a display manager or a desktop, choose consoles they do not use. [What is a virtual console?](#what-is-a-virtual-console) explains how to check.

If bcon fails to start three times in three minutes, the module starts a plain login on that console. After fixing the cause, log out of it. From a different console, run `sudo systemctl reset-failed bcon@tty2` and then `sudo systemctl start bcon@tty2`.

If not using the module (note that this means you will need to configure bcon's startup yourself, and handle its configuration yourself as the module will not be used to provide this for you).
```nix
environment.systemPackages = [ inputs.bcon.packages.${pkgs.stdenv.hostPlatform.system}.default ];
 # This is required, and is set as default in the module (unless overridden) as bcon needs GPU/EGL access
hardware.graphics.enable = true;
```

**Recommended** · Install an emoji font such as Noto Color Emoji. Skip this step if you already have an emoji font you like.

```nix
fonts.packages = [ pkgs.noto-fonts-color-emoji ];
```

And remember to add it in bcon.settings.font (if using the module) or /etc/bcon/config.toml (if not using the module).
```nix
programs.bcon.settings.font.emoji = "Noto Color Emoji";
```

**Recommended** · Install a Nerd Font for icons and symbols in Yazi, `eza --icons` and Starship. bcon detects installed fonts at startup.

```nix
fonts.packages = [ pkgs.nerd-fonts.jetbrains-mono ];
```

And remember to add it in bcon.settings.font (if using the module) or /etc/bcon/config.toml (if not using the module).
```nix
programs.bcon.settings.font.symbols = "JetBrainsMono NF";
```

**Optional** · CJK fonts for Chinese, Japanese and Korean text

```nix
fonts.packages = [ pkgs.noto-fonts-cjk-sans ];
```

And remember to add it in bcon.settings.font (if using the module) or /etc/bcon/config.toml (if not using the module).
```nix
programs.bcon.settings.font.cjk = "Noto Sans CJK JP";
```

**Optional** · Configuration for Japanese input ([configure Fcitx5 later](#japanese-input))

```nix
i18n.inputMethod = {
  enable = true;
  type = "fcitx5";
  fcitx5.addons = [ pkgs.fcitx5-mozc ];
};
```

And remember to add it in bcon.settings.terminal (if using the module) or /etc/bcon/config.toml (if not using the module).
```nix
programs.bcon.settings.terminal.ime = true;
```

Without the module, also pass the input method to the package so bcon can start Fcitx5 with its addons.
```nix
environment.systemPackages = [
    (inputs.bcon.packages.${pkgs.stdenv.hostPlatform.system}.default.override {
        imePackage = config.i18n.inputMethod.package;
    })
];
```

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

## Optional configuration

<a name="user-config"></a>

### Create a user config

To customize keybindings or enable Japanese input, choose one command to create `~/.config/bcon/config.toml`.

| Example | Command |
|---|---|
| Default | `bcon --init-config=user` |
| [Japanese input](#japanese-input) | `bcon --init-config=user,jp` |
| Vim keybindings | `bcon --init-config=user,vim` |
| Emacs keybindings + Japanese input | `bcon --init-config=user,emacs,jp` |

[Available presets](configuration.md#available-presets) · [Keybindings](keybinds.md)

<a name="japanese-input"></a>

<details>
<summary><strong>Set up Japanese input with Fcitx5</strong></summary>

Install the Japanese input packages for your distribution and choose a [user config](#user-config) with `,jp`. For a new systemd config, use `sudo bcon --init-config=system,jp`.

If you already have a [config file](configuration.md#config-file-locations), set `ime = true` under `[terminal]`. To edit a system config such as the one shipped by the Arch Linux AUR package, run `sudoedit /etc/bcon/config.toml`. If the section is missing, append these lines.

```toml
[terminal]
ime = true
```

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

<a name="autostart"></a>

<details>
<summary><strong>Start automatically after login (rootless)</strong></summary>

`tty2` is just an example. Choose the number of the [virtual console](#what-is-a-virtual-console) where you want bcon to start. The `tty` check prevents bcon from starting when you log in over SSH or on another console.

Leave `getty` enabled and add this block to the end of your shell’s login file (`~/.bash_profile` or `~/.profile` for Bash, `~/.zprofile` for Zsh).

```bash
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
```

`exec bcon` replaces your login shell. Exiting logs you out and the original `getty` normally accepts a new login. The block starts bcon again on your next login. Remove it to disable automatic startup.

To return to the same shell on exit, run `bcon` directly from the shell. Both rootless launch methods leave the systemd recovery service `bcon-recovery@` unused.

</details>

<a name="systemd"></a>

<details>
<summary><strong>Use bcon at the login prompt (systemd)</strong></summary>

The service replaces `getty` on one console and starts bcon at boot, before login. Set it up from another console or over SSH.

The service normally waits for a username before starting `/bin/login`. On SELinux systems `login` displays the username prompt, so the login timeout also applies while entering the username. Passwords and account policies stay with `login` and PAM.

At bcon’s username prompt, Ctrl+C clears the current line. Set `LOGIN_PLAIN_PROMPT yes` in `/etc/login.defs` to omit the short hostname. If `/bin/login` is unavailable, press Enter after it is restored to retry. These controls apply when bcon reads the username.

The service uses the first available trusted `issue` file in `/etc`, `/run`, then `/usr/lib`. It merges `issue.d/*.issue` from all three locations in filename order. For duplicate names, the same directory priority applies. Use a local link to `/dev/null` to suppress a vendor fragment. Changes appear at the next fresh login prompt.

When the service loses its typing keyboard in libinput, the foreground VT can still use the kernel console keymap. This may differ from your XKB layout. Reconnecting a typing keyboard restores bcon shortcuts and XKB input.

### 1. Create the system config (optional)

Skip to step 2 to use the defaults. The service does not read the signed-in user’s settings.

If `/etc/bcon/config.toml` already exists (as on Arch Linux with the AUR package), edit it and continue to step 2.

| Example | Command |
|---|---|
| Default | `sudo bcon --init-config=system` |
| Vim keybindings + [Japanese input](#japanese-input) | `sudo bcon --init-config=system,vim,jp` |

### 2. Enable automatic startup

> **Choose an unused virtual console.** `tty2` is only an example. Avoid `tty1` because it may conflict with the login screen.
>
> If `tty2` is in use, replace it with a free console such as `tty3` in both commands below and in the restore instructions. [What is a virtual console?](#what-is-a-virtual-console)

```bash
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
```

Do not use the rootless `exec bcon` startup block on the same console.

If five consecutive login children each fail in under two seconds, bcon exits so systemd can restart the service.

If the service hits its start limit (three starts in three minutes), bcon asks systemd to start the usual VT login on that console. Install both service templates. Recovery starts `autovt@` on that VT. If systemd reports the unit as missing, recovery requests `getty@` directly. Masking the provider blocks recovery. The boot configuration stays unchanged. After fixing the cause, log out of the fallback console first. From a different console, run `sudo systemctl reset-failed bcon@tty2` and then `sudo systemctl start bcon@tty2`. Starting bcon stops the login on that VT.

### 3. Switch to bcon

Starting the service leaves your current screen in view. For `tty2`, press `Ctrl+Alt+F2` to see bcon. [Keyboard shortcuts and commands](#switching-consoles)

The service needs no edits to your shell profile. On supported systems, tabs and panes automatically share one login. **To log out, close all tabs and panes and check that the username prompt has returned.**

Older versions of `login` without `--shell` and unsupported shells keep separate sessions. Power operations may prompt for authentication in additional panes. Compare `loginctl show-session self -p Id -p Seat -p Scope` in two panes to check whether they share a session.

On Fedora and openSUSE with SELinux, the RPM registers the first login on the physical console. After an upgrade, log out and restart the service from another console to load the new binary. For `bcon@tty2`, check that `loginctl show-session self -p Seat -p VTNr` reports `seat0` and VT 2. Additional panes have separate logins. Power operations follow your system policy.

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

### Tests for package builds

Run `cargo test --locked` by default. If the build user has no login shell
but can allocate a pseudo-terminal (PTY), try
`SHELL="$(command -v sh)" cargo test --locked`. The tests use tools such
as `sh` and `sleep` from `PATH`. The full suite also needs Bash.

In a sandbox without usable PTYs, exclude only the tests that allocate one.

```sh
cargo test --locked -- --skip requires_pty_
```

For GNU Guix, the equivalent argument to `cargo-build-system` is
`#:cargo-test-flags '("--" "--skip" "requires_pty_")`. Replace any older
module skip list when packaging a version that supports this filter.
Run the full suite on a PTY-capable host as well. The filter affects
tests only. Running bcon still requires a working PTY and a shell.

## What is a virtual console?

Linux lets you switch between several workspaces on one monitor. Each workspace is a virtual console with a name like `tty1` or `tty2`. Your desktop occupies one of them.

Both startup examples use `tty2`. Run `sudo fgconsole` in a desktop terminal to check which console your desktop uses.

For example, if your desktop uses `tty2` and `tty3` is free, replace `tty2` with `tty3` in the examples.

### Switching consoles

The `2` in both `Ctrl+Alt+F2` and `sudo chvt 2` is the number of the console you switch to (`tty2`).

| Action | Keyboard | Command |
|---|---|---|
| Switch to `tty1` | `Ctrl+Alt+F1` | `sudo chvt 1` |
| Switch to `tty2` | `Ctrl+Alt+F2` | `sudo chvt 2` |
| Switch to `tty3` | `Ctrl+Alt+F3` | `sudo chvt 3` |

Switching away keeps your bcon session running. Running `chvt` over SSH switches the screen on the remote machine.
