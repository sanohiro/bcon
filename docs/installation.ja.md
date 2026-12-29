# インストールガイド

**[English](installation.md)** | Japanese

<a name="bcon-を起動"></a>

## Quick Start

[インストール](#対応システム)後は、Linux のテキストコンソールで **一般ユーザーとして起動（rootless）** するのがおすすめです。

```bash
bcon
```

終了するには `exit` を入力します。

[ユーザー設定](#user-config) · [ログイン後に自動起動](#autostart) · [ログイン画面から使う（systemd）](#systemd)

## 対応システム

DRM/KMS 対応のローカルコンソールが必要です。お使いの OS の手順で bcon をインストールしたら、[そのまま起動](#quick-start)できます。設定ファイルは不要です。

<details>
<summary><strong>Ubuntu / Debian / Raspberry Pi OS</strong></summary>

```bash
sudo apt update
sudo apt install curl gpg ca-certificates
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon
```

本文用の等幅フォント（DejaVu Sans Mono）は bcon と一緒にインストールされます。ほかの等幅フォントも使えます。

**推奨** ・ 絵文字フォント（例：Noto Color Emoji）。お好みの絵文字フォントがすでに入っていれば、この手順は不要です。

```bash
sudo apt install fonts-noto-color-emoji
```

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、[Nerd Font](#nerd-font) を導入します。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo apt install fonts-noto-cjk
```

**任意** ・ 日本語入力用のパッケージ（[設定は後で行います](#japanese-input)）

```bash
sudo apt install --no-install-recommends fcitx5 fcitx5-mozc dbus-daemon
```

<details>
<summary><strong>配布版の選択と旧版からの更新</strong></summary>

インストーラーが環境に合った版を自動で選びます。どちらも機能は同じです。

| ディストリビューション | glibc | apt suite |
|---|---|---|
| Ubuntu 24.04+, Debian 13 (trixie)+ | 2.39+ | `stable` |
| Ubuntu 22.04, Debian 12 (bookworm), Raspberry Pi OS (bookworm, 64-bit) | 2.34+ | `legacy` |

Ubuntu 20.04 と Debian 11 (bullseye) は glibc 2.31 のため非対応です。
`ldd --version` で確認できます。

Ubuntu 22.04 または Debian 12 で `version 'GLIBC_2.39' not found` と表示される場合や、`apt upgrade` で bcon の更新が保留される場合は、インストーラーを再実行して `legacy` 版に切り替えてください。

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon
```

</details>

</details>

<details>
<summary><strong>Arch Linux</strong></summary>

一般ユーザーで [kay-ws さんが管理する AUR パッケージ](https://aur.archlinux.org/packages/bcon) を導入します。セッションファイルと `/etc/bcon/config.toml` が含まれています。

```bash
yay -S bcon
sudo pacman -S --needed ttf-dejavu
```

本文には等幅フォントが必要です。ここでは DejaVu Sans Mono を例にしています。お好みの等幅フォントがすでに入っていれば、上の `pacman` コマンドは不要です。

**推奨** ・ 絵文字フォント（例：Noto Color Emoji）。お好みの絵文字フォントがすでに入っていれば、この手順は不要です。

```bash
sudo pacman -S --needed noto-fonts-emoji
```

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、Nerd Font を導入します。フォントは bcon が起動時に自動検出します。

```bash
sudo pacman -S --needed ttf-dejavu-nerd
```

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo pacman -S --needed noto-fonts-cjk
```

**任意** ・ 日本語入力用のパッケージ（[設定は後で行います](#japanese-input)）

```bash
sudo pacman -S --needed dbus fcitx5 fcitx5-mozc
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
sudo dnf install bcon
```

本文用の等幅フォント（DejaVu Sans Mono）は bcon と一緒にインストールされます。ほかの等幅フォントも使えます。

**推奨** ・ 絵文字フォント（例：Noto Color Emoji）。お好みの絵文字フォントがすでに入っていれば、この手順は不要です。

```bash
sudo dnf install google-noto-color-emoji-fonts
```

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、[Nerd Font](#nerd-font) を導入します。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo dnf install --setopt=install_weak_deps=False google-noto-sans-cjk-jp-fonts
```

**任意** ・ 日本語入力用のパッケージ（[設定は後で行います](#japanese-input)）

```bash
sudo dnf install --setopt=install_weak_deps=False fcitx5 fcitx5-mozc dbus-daemon
```

QEMU の Fedora Cloud Base 45（x86_64、SELinux Enforcing）で確認しました。標準の Noto COLRv1 をそのまま使えます。

</details>

<details>
<summary><strong>openSUSE Leap / Tumbleweed</strong></summary>

[リリース一覧](https://github.com/sanohiro/bcon/releases) に RPM が公開されてから利用できます。curl がなければ先に導入し、鍵の登録時にはフィンガープリントを確認してください。以降は OS の通常の更新でアップデートできます。

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo zypper refresh bcon
sudo zypper install bcon
```

本文用の等幅フォント（DejaVu Sans Mono）は bcon と一緒にインストールされます。ほかの等幅フォントも使えます。

**推奨** ・ 絵文字フォント（例：Noto Color Emoji）。お好みの絵文字フォントがすでに入っていれば、この手順は不要です。

```bash
sudo zypper install google-noto-coloremoji-fonts
```

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、[Nerd Font](#nerd-font) を導入します。

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```bash
sudo zypper install --no-recommends google-noto-sans-cjk-fonts
```

**任意** ・ 日本語入力用のパッケージ（[設定は後で行います](#japanese-input)）

お使いのバージョンのコマンドだけを実行してください。

```bash
# Leap 16.0
sudo zypper install --no-recommends fcitx5 fcitx5-anthy dbus-1-daemon
```

```bash
# Tumbleweed
sudo zypper install --no-recommends fcitx5 fcitx5-mozc dbus-1-daemon
```

QEMU で Leap 16.0 と Tumbleweed 20261210 の Minimal VM Cloud（x86_64）を確認しました。img2sixel の出力が空になるときは `chafa -f sixels image.png` が使えます。

</details>

<details>
<summary><strong>NixOS</strong></summary>

リポジトリの flake が NixOS モジュールとパッケージを提供します。どちらも bcon をソースからビルドします。

flake の inputs に追加します。

```nix
{
    inputs = {
        bcon.url = "github:sanohiro/bcon";
    };
}
```

**モジュールを使う（推奨）**

NixOS の設定ファイルでモジュールを読み込み、bcon を有効にします。

```nix
imports = [ inputs.bcon.nixosModules.bcon ];
programs.bcon.enable = true;
```

これで `tty2` のログインが bcon に置き換わります。[ログイン画面から bcon を使う（systemd）](#systemd) の手順はモジュールが行うので、実行する必要はありません。

ほかのコンソールで使うには、`programs.bcon.ttys` を `[ "tty3" ]` のように設定します。ディスプレイマネージャーやデスクトップを使っている場合は、それらが使っていないコンソールを選んでください。確認方法は [仮想コンソールとは？](#仮想コンソールとは) にあります。

bcon が 3 分間に 3 回起動に失敗すると、そのコンソールでは代わりに通常のログインが起動します。原因を直したら、再起動するか、別のコンソールで次のコマンドを実行してください。

```bash
sudo systemctl reset-failed bcon@tty2
sudo systemctl start bcon@tty2
```

モジュールには次のオプションがあります。値は例です。必要なオプションだけをコピーしてください。

```nix
programs.bcon = {
    enable = true; # bcon を有効にする
    # bcon を有効にする tty を tty{n} の形式で並べる
    # `all` を指定すると、logind の `NAutoVTs` までのすべての tty が対象になる（logind が予約している tty は除く。既定では tty6）
    ttys = [ "tty2" ];
    # bcon の `/etc/bcon/config.toml` に書き出される設定
    # 以下は既定値ではなく、書き方を示すための例
    # TOML では次のようになる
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
    # bcon の systemd サービスに設定する `RUST_LOG` の値
    logLevel = "info";
    # bcon のサービスに追加する環境変数。モジュールの既定値に重ねて設定される
    extraEnvironment = { EXAMPLE = "value"; };
    # `wheel` グループのユーザーが bcon から再起動、電源オフ、ふたを閉じたときの動作の抑止を行えるようにする polkit ルールを追加する
    polkitPowerRules = false;
    # WirePlumber の Bluetooth シート監視を無効にして、bcon のセッションでも Bluetooth オーディオを使えるようにする
    disableBluezSeatMonitoring = false;
};
```

**推奨** ・ 絵文字フォント（例：Noto Color Emoji）。お好みの絵文字フォントがすでに入っていれば、この手順は不要です。

```nix
fonts.packages = [ pkgs.noto-fonts-color-emoji ];
programs.bcon.settings.font.emoji = "Noto Color Emoji";
```

**推奨** ・ Yazi や `eza --icons`、Starship のアイコンや記号を表示するには、Nerd Font を導入します。bcon は起動時にインストール済みのフォントを検出します。

```nix
fonts.packages = [ pkgs.nerd-fonts.jetbrains-mono ];
programs.bcon.settings.font.symbols = "JetBrainsMono NF";
```

**任意** ・ 日本語・中国語・韓国語の表示用フォント（CJK）

```nix
fonts.packages = [ pkgs.noto-fonts-cjk-sans ];
programs.bcon.settings.font.cjk = "Noto Sans CJK JP";
```

**任意** ・ 日本語入力の設定（[Fcitx5 の設定は後で行います](#japanese-input)）

```nix
i18n.inputMethod = {
  enable = true;
  type = "fcitx5";
  fcitx5.addons = [ pkgs.fcitx5-mozc ];
};
programs.bcon.settings.terminal.ime = true;
```

**モジュールを使わない場合**

パッケージだけを導入し、起動と設定を自分で用意することもできます。

```nix
environment.systemPackages = [ inputs.bcon.packages.${pkgs.stdenv.hostPlatform.system}.default ];
# bcon は GPU と EGL を使う。モジュールでは既定で有効になる
hardware.graphics.enable = true;
```

設定は `programs.bcon.settings` ではなく `/etc/bcon/config.toml` に書きます。

入力メソッドを使う場合は、bcon が Fcitx5 をアドオン込みで起動できるように、パッケージの行を次のように置き換えます。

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

## 追加設定（任意）

<a name="user-config"></a>

### ユーザー設定を作成する

キー操作や日本語入力を変更したい場合は、次のうち一つを選んで `~/.config/bcon/config.toml` を作成します。

| 設定例 | コマンド |
|---|---|
| 標準 | `bcon --init-config=user` |
| [日本語入力](#japanese-input) | `bcon --init-config=user,jp` |
| Vim 風のキーバインド | `bcon --init-config=user,vim` |
| Emacs 風のキーバインド ＋ 日本語入力 | `bcon --init-config=user,emacs,jp` |

[プリセット一覧](configuration.ja.md#利用可能なプリセット) · [キーバインド一覧](keybinds.ja.md)

<a name="japanese-input"></a>

<details>
<summary><strong>日本語入力を設定する（Fcitx5）</strong></summary>

日本語入力用のパッケージを導入し、[ユーザー設定](#user-config)で `,jp` を選びます。systemd 用に新規作成する場合は `sudo bcon --init-config=system,jp` を使います。

[設定ファイル](configuration.ja.md#設定ファイルの場所)がすでにある場合は、作り直さずに `[terminal]` で `ime = true` にします。Arch Linux の AUR 版などでシステム設定を編集するには `sudoedit /etc/bcon/config.toml` を使います。`[terminal]` がなければ次の 2 行を追加します。

```toml
[terminal]
ime = true
```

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

## 起動オプション

<a name="autostart"></a>

<details>
<summary><strong>ログイン後に自動起動する（rootless）</strong></summary>

`tty2` は一例です。自動起動したい[仮想コンソール](#仮想コンソールとは)の番号に変更できます。`tty` の判定で、SSH やほかのコンソールにログインしたときは bcon が起動しないようにしています。

`getty` は有効のまま、ログイン時に読み込まれるファイル（Bash なら既存の `~/.bash_profile` や `~/.profile`、Zsh なら `~/.zprofile`）の末尾に追加します。

```bash
if [ "$(tty)" = /dev/tty2 ] && command -v bcon >/dev/null 2>&1; then
    exec bcon
fi
```

`exec bcon` はログインシェルを置き換えるため、終了するとログアウトします。通常は元の `getty` が再びログインを受け付けます。次のログイン時もこの設定で bcon が起動します。自動起動を解除するには追記した部分を削除します。

元のシェルに戻りたいときは、シェルから `bcon` とだけ入力して起動してください。どちらの起動方法でも、systemd 版の `bcon-recovery@` は動作しません。

</details>

<a name="systemd"></a>

<details>
<summary><strong>ログイン画面から bcon を使う（systemd）</strong></summary>

システム起動時に、指定したコンソールで `getty` の代わりに bcon がログイン画面を表示します。別のコンソールか SSH から設定してください。

通常はユーザー名を確定した時点で `/bin/login` を起動します。SELinux 環境では `login` がユーザー名の入力も担当するため、ユーザー名の入力中もタイムアウトが適用されます。パスワードの受付と認証は `login` と PAM が担当します。

bcon がユーザー名を受け付ける画面では、Ctrl+C で入力中の行を消せます。短いホスト名を非表示にするには `/etc/login.defs` に `LOGIN_PLAIN_PROMPT yes` を設定します。`/bin/login` が利用できない場合は、復旧後に Enter を押すと再確認します。

ログイン前の案内文には `/etc`、`/run`、`/usr/lib` の順に、信頼できる最初の `issue` ファイルを使います。3 か所の `issue.d/*.issue` はまとめてファイル名順に表示し、同名のファイルには本体と同じ優先順位を適用します。配布元の断片を非表示にするには、`/etc/issue.d` に同名で `/dev/null` へのリンクを置きます。変更は次の新しいログイン画面で反映されます。

libinput で文字入力用キーボードが使えない間は、前面 VT でカーネルのコンソール配列を使用します。XKB と配列が異なる場合があります。文字入力用キーボードを再接続すると bcon のショートカットと XKB 入力に戻ります。

### 1. システム設定を作成する（任意）

既定の設定で使う場合は手順 2 に進みます。サービスはログインする人のユーザー設定を読み込みません。

`/etc/bcon/config.toml` がすでにある場合（Arch Linux の AUR 版など）は、そのファイルを編集して手順 2 に進みます。

| 設定例 | コマンド |
|---|---|
| 標準 | `sudo bcon --init-config=system` |
| Vim 風のキーバインド ＋ [日本語入力](#japanese-input) | `sudo bcon --init-config=system,vim,jp` |

### 2. 自動起動の有効化

> **必ず空いている仮想コンソールを指定してください。** `tty2` は一例です。`tty1` はログイン画面と競合することがあるため避けてください。
>
> `tty2` が使用中なら、以下の 2 行と復元手順の `tty2` を空いている番号（例：`tty3`）に置き換えます。[仮想コンソールとは？](#仮想コンソールとは)

```bash
sudo systemctl disable getty@tty2
sudo systemctl enable --now bcon@tty2
```

同じコンソールでは、直接起動用の `exec bcon` を併用しないでください。

ログイン子プロセスが 2 秒未満で 5 回連続して異常終了したときも、bcon はサービスの再起動を systemd に任せます。

3 分間に 3 回起動して次の起動が制限されると、同じ VT で通常のログインを開始するよう systemd に依頼します。両方のサービスファイルが必要です。通常は同じ VT の `autovt@` を起動します。systemd がユニットを見つけられない場合だけ `getty@` を直接要求します。`autovt@` の提供元をマスクしている場合は復旧しません。次回起動時の設定は変わりません。復旧後に bcon を起動すると、その VT のログインが終了します。先にログアウトし、別のコンソールから `sudo systemctl reset-failed bcon@tty2`、`sudo systemctl start bcon@tty2` の順に実行してください。

### 3. bcon の画面に切り替える

サービスを起動しても画面は自動で切り替わりません。`tty2` なら `Ctrl+Alt+F2` で bcon を表示します。[画面の切り替えとコマンド](#画面の切り替え)

サービス用のログインファイルの編集は不要です。対応する環境では、すべてのペインとタブが同じログインを共有します。**ログアウトするには全ペインとタブを閉じ、ユーザー名の入力画面に戻ったことを確認してください。**

古い `login` などで共有できない場合、分割先は独立したログインになり、電源操作で認証を求められることがあります。[対応条件と検証結果](tty-reliability.ja.md#サービスのログイン共有)

SELinux が有効な Fedora と openSUSE の RPM 版では、最初のログインが使用中の仮想コンソールに登録されます。更新後はログアウトしてから別のコンソールでサービスを再起動してください。`bcon@tty2` の場合、最初のペインで `loginctl show-session self -p Seat -p VTNr` を実行すると `seat0` と VT 番号 2 を確認できます。分割先は独立したログインです。電源操作の可否は OS のポリシーに従います。

<details>
<summary><strong>標準ログインへの戻し方とサービスの制限</strong></summary>

削除する前に標準のログインへ戻します。

```bash
sudo systemctl disable --now bcon@tty2
sudo systemctl enable --now getty@tty2
```

付属のサービスでは、`sudo` を使っても一部の管理操作が制限されます。必要な場合は通常のコンソールまたは SSH からログインしてください。

</details>

</details>

<details>
<summary><strong>GUI のログイン画面で bcon を選ぶ</strong></summary>

ディスプレイマネージャーに bcon セッションが表示される場合は、ログイン時に選択できます。

Arch Linux の AUR 版 1.7.1-1 では、デスクトップ用の起動スクリプトが `/usr/local/bin/bcon` を参照します。実際のインストール先は `/usr/bin/bcon` なので、このバージョンではテキストコンソールからの直接起動か、systemd のログイン画面を使ってください。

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

### パッケージ作成時のテスト

通常は `cargo test --locked` を実行します。疑似端末（PTY）を作成できてもビルド用ユーザーのログインシェルが使えない場合は、`SHELL="$(command -v sh)" cargo test --locked` を試してください。テストは `sh` や `sleep` などを `PATH` から探します。全件実行には Bash も必要です。

PTY を作成できない隔離環境では、実際に PTY を必要とするテストだけを除外できます。

```sh
cargo test --locked -- --skip requires_pty_
```

GNU Guix の `cargo-build-system` では `#:cargo-test-flags '("--" "--skip" "requires_pty_")` を指定します。この指定に対応した版へ更新する際は、古いモジュール別の除外リストを置き換えてください。PTY が使える環境でも別途、全件を実行してください。この指定が影響するのはテストだけです。bcon の実行には引き続き PTY とシェルが必要です。

## 仮想コンソールとは？

Linux では、1 台のモニターで複数の作業画面を切り替えられます。この一つひとつが仮想コンソールで、`tty1`、`tty2` のように番号が付いています。デスクトップもその一つです。

このガイドの自動起動の例では `tty2` を使います。デスクトップの端末で `sudo fgconsole` を実行すると、使用中の番号がわかります。

たとえばデスクトップが `tty2` で `tty3` が空いていれば、例の `tty2` を `tty3` に置き換えます。

### 画面の切り替え

`Ctrl+Alt+F2` と `sudo chvt 2` の `2` は、どちらも切替先の仮想コンソール番号（`tty2`）を表します。

| 操作 | キーボード | コマンド |
|---|---|---|
| `tty1` に切り替える | `Ctrl+Alt+F1` | `sudo chvt 1` |
| `tty2` に切り替える | `Ctrl+Alt+F2` | `sudo chvt 2` |
| `tty3` に切り替える | `Ctrl+Alt+F3` | `sudo chvt 3` |

別の画面に移っても bcon は終了しません。SSH から `chvt` を実行すると、接続先のマシンの画面が切り替わります。
