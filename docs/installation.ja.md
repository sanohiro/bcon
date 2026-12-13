# インストールガイド

**[English](installation.md)** | Japanese

## 対応システム

お使いの OS を開いてください。デスクトップなしの最小構成と、DRM/KMS 対応のローカルコンソールを想定しています。GUI 導入済みでも同じ手順です。

<details>
<summary><strong>Ubuntu / Debian / Raspberry Pi OS</strong></summary>

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon fonts-noto-color-emoji
```

ここでは一般的な組み合わせとして、**等幅フォント**に DejaVu Sans Mono、**絵文字フォント**に Noto Color Emoji を使います。どちらもお好みの書体に変更できます。

本文の表示に必要な等幅フォントは、bcon と一緒にインストールされます。絵文字がすでに表示できる場合は、上のコマンドから絵文字パッケージを省けます。

[Nerd Font](#nerd-font) の導入を**推奨**します。Yazi や `eza --icons` のファイル・フォルダーのアイコン、Starship のプロンプトの記号などに使われます。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo apt install fonts-noto-cjk
```

**任意** ・ 日本語入力を使う場合は、次のパッケージを導入して [Fcitx5 を設定](#japanese-input)します。

```bash
sudo apt install --no-install-recommends fcitx5 fcitx5-mozc
```

<details>
<summary><strong>配布版の選択と旧版からの更新</strong></summary>

bcon は 2 種類のバイナリを配布しています。`install.sh` が glibc のバージョンを
判定して適切な方を選ぶため、通常はどちらか意識する必要はありません。

| ディストリビューション | glibc | apt suite |
|---|---|---|
| Ubuntu 24.04+, Debian 13 (trixie)+ | 2.39+ | `stable` |
| Ubuntu 22.04, Debian 12 (bookworm), Raspberry Pi OS (bookworm, 64-bit) | 2.34+ | `legacy` |

Ubuntu 20.04 と Debian 11 (bullseye) は glibc 2.31 のため非対応です。
`ldd --version` で確認できます。

`legacy` ビルドは Ubuntu 22.04 上でビルドしたもので、機能は同一です。
古い glibc にリンクしている点だけが異なります。

> **Ubuntu 22.04 / Debian 12 で以前のバージョンから更新する場合**
>
> 以前のリリースは `stable` ビルドのみだったため、起動時に
> `version 'GLIBC_2.39' not found` で失敗します。この状態で `apt upgrade` を
> 実行しても、必要な glibc が無いため bcon は *kept back* となり更新されません。
> インストーラを再実行すると `legacy` に切り替わります。
>
> ```bash
> curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
> sudo apt install bcon
> ```
>
> バージョンが変わらない場合でも、インストール済みのパッケージがどの suite からも
> 提供されなくなるため、apt は legacy 版で置き換えます。

</details>

</details>

<details>
<summary><strong>Arch Linux</strong></summary>

一般ユーザーで [kay-ws さんが管理する AUR パッケージ](https://aur.archlinux.org/packages/bcon) を導入します。セッションファイルと `/etc/bcon/config.toml` が含まれています。

```bash
yay -S bcon
sudo pacman -S --needed ttf-dejavu noto-fonts-emoji
```

ここでは一般的な組み合わせとして、**等幅フォント**に DejaVu Sans Mono、**絵文字フォント**に Noto Color Emoji を使います。どちらもお好みの書体に変更できます。

本文の表示に必要な等幅フォントは、bcon と一緒にインストールされます。絵文字がすでに表示できる場合は、上のコマンドから絵文字パッケージを省けます。

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、Nerd Font を導入します。フォントは bcon が起動時に自動検出します。

```bash
sudo pacman -S --needed ttf-dejavu-nerd
```

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo pacman -S --needed noto-fonts-cjk
```

**任意** ・ 日本語入力を使う場合は、次のパッケージを導入して [Fcitx5 を設定](#japanese-input)します。

```bash
sudo pacman -S --needed dbus fcitx5 fcitx5-mozc
```

ログイン画面から bcon を使う場合は、`sudoedit /etc/bcon/config.toml` で日本語入力を有効にします。`[terminal]` がなければ、ファイル末尾に次の 2 行を追加します。すでにある場合は、その中で `ime = true` に設定します。

```toml
[terminal]
ime = true
```

<details>
<summary><strong>yay がない場合</strong></summary>

```bash
sudo pacman -S --needed git base-devel
git clone https://aur.archlinux.org/yay.git
cd yay && makepkg -si
```

</details>

</details>

<details>
<summary><strong>Fedora</strong></summary>

[リリース一覧](https://github.com/sanohiro/bcon/releases) に RPM が公開されてから利用できます。curl がなければ先に導入し、鍵の登録時にはフィンガープリントを確認してください。以降は OS の通常の更新でアップデートできます。

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo dnf install bcon google-noto-color-emoji-fonts
```

ここでは一般的な組み合わせとして、**等幅フォント**に DejaVu Sans Mono、**絵文字フォント**に Noto Color Emoji を使います。どちらもお好みの書体に変更できます。

本文の表示に必要な等幅フォントは、bcon と一緒にインストールされます。絵文字がすでに表示できる場合は、上のコマンドから絵文字パッケージを省けます。

[Nerd Font](#nerd-font) の導入を**推奨**します。Yazi や `eza --icons` のファイル・フォルダーのアイコン、Starship のプロンプトの記号などに使われます。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo dnf install --setopt=install_weak_deps=False google-noto-sans-cjk-jp-fonts
```

**任意** ・ 日本語入力を使う場合は、次のパッケージを導入して [Fcitx5 を設定](#japanese-input)します。

```bash
sudo dnf install --setopt=install_weak_deps=False fcitx5 fcitx5-mozc
```

QEMU の Fedora Cloud Base 45（x86_64、SELinux Enforcing）で確認しました。標準の Noto COLRv1 をそのまま使えます。

</details>

<details>
<summary><strong>openSUSE Leap / Tumbleweed</strong></summary>

[リリース一覧](https://github.com/sanohiro/bcon/releases) に RPM が公開されてから利用できます。curl がなければ先に導入し、鍵の登録時にはフィンガープリントを確認してください。以降は OS の通常の更新でアップデートできます。

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo zypper refresh bcon
sudo zypper install bcon google-noto-coloremoji-fonts
```

ここでは一般的な組み合わせとして、**等幅フォント**に DejaVu Sans Mono、**絵文字フォント**に Noto Color Emoji を使います。どちらもお好みの書体に変更できます。

本文の表示に必要な等幅フォントは、bcon と一緒にインストールされます。絵文字がすでに表示できる場合は、上のコマンドから絵文字パッケージを省けます。

[Nerd Font](#nerd-font) の導入を**推奨**します。Yazi や `eza --icons` のファイル・フォルダーのアイコン、Starship のプロンプトの記号などに使われます。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo zypper install --no-recommends google-noto-sans-cjk-fonts
```

**任意** ・ 日本語入力を使う場合は、次のパッケージを導入して [Fcitx5 を設定](#japanese-input)します。

お使いのバージョンのコマンドだけを実行してください。

```bash
# Leap 16.0
sudo zypper install --no-recommends fcitx5 fcitx5-anthy
```

```bash
# Tumbleweed
sudo zypper install --no-recommends fcitx5 fcitx5-mozc
```

QEMU で Leap 16.0 と Tumbleweed 20261210 の Minimal VM Cloud（x86_64）を確認しました。img2sixel の出力が空になるときは `chafa -f sixels image.png` が使えます。

</details>

---

<a name="nerd-font"></a>

<details open>
<summary><strong>Nerd Font のアイコン（全 OS 共通・推奨）</strong></summary>

Arch Linux で上記の `ttf-dejavu-nerd` を導入済みの場合、この手順は不要です。

一般ユーザーで Bash または `sh` を開き、下のブロックを丸ごと貼り付けて実行してください。`sudo` で DejaVuSansM Nerd Font Mono を全ユーザー向けに導入し、フォントキャッシュを更新します。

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
<summary><strong>日本語入力の設定（任意・全 OS 共通）</strong></summary>

Fcitx5 の初回起動前に、ログインする一般ユーザーで次の設定を作成します。Leap 16.0 は標準リポジトリの Anthy を使い、ほかは Mozc を使います。US 配列以外の場合は 2 か所の `us` を配列に合わせて変更してください。既存のプロファイルには使用中のグループに変換エンジンを追加します。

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

Ctrl+Space で入力を切り替えます。`nihongo` と入力してスペースで変換し、Enter で「日本語」を確定します。

**Emacs ユーザー向け:** Ctrl+Space は `set-mark-command` (C-SPC) とバッティングします。Super(Win)+Space に変更する場合:

```bash
mkdir -p ~/.config/fcitx5
cat >> ~/.config/fcitx5/config << 'EOF'
[Hotkey/TriggerKeys]
0=Super+space
EOF
```

</details>

## bcon を起動

**Arch Linux** の AUR 版には `/etc/bcon/config.toml` が含まれています。ログイン画面で bcon を自動起動する場合は、**手順 2** に進んでください。

[`--init-config` の指定方法](configuration.ja.md#設定ファイルの生成---init-config) · [プリセット一覧](configuration.ja.md#利用可能なプリセット) · [キーバインド一覧](keybinds.ja.md)

<details open>
<summary><strong>ログイン画面から bcon を使う（systemd・推奨）</strong></summary>

ここでは空いているコンソールとして `tty2` を使います。先にフォントを導入し、別のコンソールまたは SSH から実行してください。日本語入力には `dbus-daemon` が必要です（Arch Linux では上記の `dbus` に含まれます）。

**Fedora と openSUSE** では、次の「ユーザー単位で起動する」を選んでください。検証環境ではサービス経由で認証するとログイン画面に戻りました。

### 1. 設定ファイルの生成（Arch Linux を除く）

```bash
# キーバインドは ,vim または ,emacs を指定できます。日本語入力には ,jp を追加します。
# 例  sudo bcon --init-config=system,vim,jp
sudo bcon --init-config=system
```

### 2. 自動起動の有効化

```bash
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
```

Ctrl+Alt+F2 で bcon のログイン画面に切り替えます。同じコンソールでは、ログインファイルによる自動起動を併用しないでください。

<details>
<summary><strong>標準ログインへの戻し方とサービスの制限</strong></summary>

削除する前に標準のログインへ戻します。

```bash
sudo systemctl disable --now bcon@tty2
sudo systemctl enable --now getty@tty2
```

サービスのログインと、認証済みユーザーが開く分割ペインはシステムの login と PAM を通ります。unit の `CapabilityBoundingSet` は、そこから起動した sudo を含むプロセスにも適用されます。指定外の capability が必要な管理作業には、通常の getty または SSH ログインを使用してください。

</details>

</details>

<details>
<summary><strong>ユーザー単位で起動する</strong></summary>

フォントは設定ファイルの生成前に導入してください。空いているコンソール（例：Ctrl+Alt+F2）に切り替えてログインし、一般ユーザーで実行します。既存の設定がある場合は生成を省いてください。

```bash
# キーバインドは ,vim または ,emacs を指定できます。日本語入力には ,jp を追加します。
# 例  bcon --init-config=user,emacs,jp
bcon --init-config=user
bcon
```

**ログイン後の自動起動（任意）**

ログイン時に読み込まれるファイル（Bash なら既存の `~/.bash_profile` や `~/.profile`、Zsh なら `~/.zprofile`）の末尾に追加します。tty2 は空いている VT に読み替え、getty は有効のままにします。

```bash
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
```

次のログインから tty2 だけで起動します。SSH や GUI には影響しません。bcon を終了するとログアウトします。解除するには追記した部分を削除します。

</details>

<details>
<summary><strong>GUI のログイン画面と一般ユーザーでの起動</strong></summary>

ディスプレイマネージャーに bcon セッションが表示される場合は、ログイン時に選択できます。

bcon はデフォルトで libseat 対応。以下が可能:
- root 権限なしで実行
- セッション追跡 (`loginctl list-sessions`)
- スクリーンロック、電源管理との連携
- GDM/SDDM ログインセッション

同じバイナリが `sudo` でもユーザーセッションでも動作します。

rootless で試す場合は空いているテキスト VT（GNOME では通常
`Ctrl+Alt+F3`）に切り替え、
そこでログインしてから `bcon --backend=seatd` を実行します。この対話的な
起動では getty を停止する必要はありません。ログイン後は getty から
ログインセッションへ VT が引き継がれています。システムサービスから
VT 上で bcon を直接起動する場合は、同じ VT の競合を避けるため
その VT の getty を停止してください。

</details>

## ソースからビルド

<details>
<summary><strong>Ubuntu / Debian でビルド環境を準備する</strong></summary>

```bash
# ビルド依存パッケージ
sudo apt install \
    libdrm-dev libgbm-dev \
    libegl1-mesa-dev libgles2-mesa-dev \
    libxkbcommon-dev libinput-dev libudev-dev \
    libdbus-1-dev libwayland-dev \
    libfontconfig1-dev libfreetype-dev \
    libseat-dev libsystemd-dev \
    pkg-config cmake clang

# 安定版の Rust を導入し、リポジトリのルートで実行
cargo build --locked --release
```

ビルドしたバイナリを試すには、空いているコンソールにログインし、リポジトリのルートで `./target/release/bcon` を実行します。

</details>
