# 設定

**[English](configuration.md)** | Japanese

## 設定ファイルの場所

| 起動方法 | 編集するファイル |
|---|---|
| 付属の systemd サービス | `/etc/bcon/config.toml`（システム設定） |
| 自分で `bcon` を実行 | `~/.config/bcon/config.toml`（ユーザー設定） |

優先順位は **ユーザー設定 → システム設定 → 既定値** です。変更したい項目だけを書いてください。
付属のサービスでは、ユーザー設定は root のものです。

## 設定ファイルの生成: `--init-config`

- システム設定を作成するには `sudo bcon --init-config=system` を実行します。
- ユーザー設定を作成するには `bcon --init-config=user` を実行します。

既存のファイルを上書きする前に確認が表示されます。

## 利用可能なプリセット

コマンドの末尾にプリセットを追加できます。たとえば、システム設定で Vim 風のキー操作と日本語入力を使うには `sudo bcon --init-config=system,vim,jp` を実行します。

| プリセット | 説明 |
|---|---|
| `default`（省略可） | 標準のキー操作（コピーは Ctrl+Shift+C、貼り付けは Ctrl+Shift+V） |
| `vim` | Ctrl+Shift+U/D でスクロール |
| `emacs` | Alt+Shift+V/N でスクロール |
| `japanese` / `jp` | 日本語入力を有効にする（[Fcitx5 の設定](installation.ja.md#japanese-input)が必要） |

## 別の設定を試す

普段の設定を変えずに試すには、別のファイルを作成し、起動時に `BCON_CONFIG` で指定します。保存先は絶対パスか `~/` で指定できます。

```bash
bcon --init-config=~/test.toml,vim
BCON_CONFIG="$HOME/test.toml" bcon
```

指定したファイルを読み込める場合、そのファイルだけを使います。既定値だけで試すには `BCON_CONFIG=/dev/null bcon` を実行します。

## クリップボードと画像転送の権限

**casty や mpv は既定の設定で使えます。** systemd で bcon を起動しても、一般ユーザーでログインすれば共有メモリを使えます。

### コピーと貼り付け

- **bcon** では、選択した文字を `Ctrl+Shift+C` でコピーし、`Ctrl+Shift+V` で貼り付けます。
- **casty** では `Ctrl+V` で貼り付けます。`allow_clipboard_read` は `false` のままで使えます。

ログイン後に開いたペインやタブの間でもコピーできます。ログインし直すとクリップボードは空になります。

### Kitty の画像転送

| アプリの実行環境 | 使える転送方法 |
|---|---|
| 手元のマシンで一般ユーザーとして実行 | 直接転送、ファイル、一時ファイル、共有メモリ |
| SSH 接続先 | 直接転送（接続先のファイルや共有メモリは使えません） |
| ログイン前、または root でログイン | 直接転送のみ |

[mpv の実行例](../README.ja.md#mpv-で動画を再生) · [転送サイズの上限とファイルの扱い](kitty-graphics-status.ja.md#転送モード)

### 権限を変更する場合

`config.toml` の `[security]` で変更できます。

| 設定 | 既定値 | 変更するとどうなるか |
|---|---|---|
| `allow_clipboard_read` | `false` | `true` にすると、SSH 接続先のアプリも貼り付け操作なしでクリップボードを読めます。 |
| `allow_kitty_remote` | `true` | `false` にすると、直接転送と本人専用の一時ディレクトリからのファイル転送だけを許可します。共有メモリは使えません。 |

**SSH 接続時の注意**　既定では、接続先のアプリも bcon に手元のファイルを画像として読み込むよう要求できます。転送後に一時ファイルや共有メモリを削除する場合もあります。いずれも手元のログインユーザーの権限で行います。

**共有メモリが使えないとき**は、以前の設定に `allow_kitty_remote = false` が残っていないか、起動時に設定の読み込みエラーが出ていないかを確認してください。

## 日本語入力

[Fcitx5 を設定](installation.ja.md#japanese-input)し、`[terminal]` に `ime = true` を指定します。`jp` プリセットでは設定済みです。
日本語と英数字の切替には Fcitx5 の切替キー（通常は `Ctrl+Space`）を使います。

## 設定ファイル例

```toml
[font]
main = "JetBrains Mono"             # リガチャフォント推奨 (推奨フォント参照)
cjk = "Noto Sans CJK JP"           # またはフルパス: "/usr/share/fonts/.../X.ttf"
emoji = "Noto Color Emoji"
symbols = "Hack Nerd Font Mono"
size = 16.0                          # フォントサイズ (px, デフォルト: 16.0)
render_mode = "lcd"
lcd_filter = "light"

[keybinds]
# OSC 133 のプロンプト間を移動。既定では割り当てなし
previous_prompt = "ctrl+shift+pageup"
next_prompt = "ctrl+shift+pagedown"
copy = ["ctrl+shift+c", "ctrl+insert"]
paste = ["ctrl+shift+v", "shift+insert"]
screenshot = ["printscreen", "ctrl+shift+s"]
select_left = ["shift+left"]     # also select_right/up/down/home/end

[terminal]
scrollback_lines = 10000
# ime = true                 # 日本語入力を使う場合

[keyboard]
repeat_delay = 400           # キーリピート遅延 (ms)
repeat_rate = 30             # キーリピートレート (ms)
xkb_layout = "jp"            # XKB キーボードレイアウト
xkb_options = "ctrl:nocaps"  # XKB オプション (Caps Lock を Ctrl に)

[mouse]
speed = 1.0                  # カーソル速度倍率 (デフォルト: 1.0、4K では 1.5〜2.0 推奨)

[display]
prefer_external = true       # 外部モニター優先 (HDMI/DP > 内蔵)
auto_switch = true           # 優先度の高いモニターを接続したときに切り替える
resolution = "auto"          # 回転前の物理解像度
rotation = 0                 # 時計回り: 0、90、180、270 度。変更後は再起動が必要

[drm]
device = "auto"              # "auto" は各 GPU を probe して接続中のディスプレイを自動選択
                             # または明示的パス: "/dev/dri/card1"

[notifications]
enabled = true               # OSC 9/99 通知を有効化 (デフォルト: true)

[paths]
screenshot_dir = "~/Pictures"
clipboard_file = ""          # 既定はメモリに保存
```

一般ユーザーで実行する場合は `paths.clipboard_file` に本人だけが読み書きできるファイルを指定できます。

スクリーンショットは権限 0600 で保存します。root サービスでは、開いている全ペインと表示中の通知が同じ一般ユーザーに属するときに撮影できます。保存処理はそのユーザーの権限で実行し、`~` はそのホームを指します。保存先のディレクトリは事前に作成してください。

## ディスプレイ設定

`[display]` はすべてのモニターに共通の設定です。画面ごとに変更する場合は、`bcon --list-modes` でモニター ID を確認してください。[モニターごとの設定例と優先順位](display-selection.ja.md)

解像度や回転を変更したら bcon を再起動します。`bcon@tty2.service` の場合は `/etc/bcon/config.toml` を編集し、作業を保存してから `sudo systemctl restart bcon@tty2` を実行します。

### 画面解像度

既定の `resolution = "auto"` は、現在と推奨のうち総画素数が多い方を選びます。たとえば推奨が 1280×800 でも、Linux が `video=1920x1080` を適用済みなら 1920×1080 を維持します。起動時が 1024×768 なら 1280×800 に切り替えます。

### 画面の回転

縦置きなら `rotation = 90` または `270` を指定します。文字に色がにじむときは、`[font]` で `render_mode = "grayscale"` を試すか、回転後の配列に合わせて `lcd_subpixel`（`rgb`、`bgr`、`vrgb`、`vbgr`）を選びます。

### モニターの切替と復旧

`Ctrl+Alt+Shift+P` を 2 秒間長押しして次の画面に切り替えます。確認画面が出たら `F12` で確定します。[自動切替と復旧の手順](display-selection.ja.md#モニターの接続と切断)

### DRM デバイス選択

`device = "auto"` (デフォルト) は各 `/dev/dri/card*` を probe し、ディスプレイが接続されている GPU を自動選択します。明示的にデバイスを指定することも可能です:

```toml
[drm]
device = "/dev/dri/card1"    # 特定の GPU を使用
```

bcon がどのデバイスを使用しているか確認するには、起動ログを参照してください:

```bash
journalctl -u bcon@tty2 -e | grep "DRM"
```

```
DRM auto-detect: /dev/dri/card0 has no connected connectors, skipping
DRM auto-detect: /dev/dri/card1 has 1 connected connector(s), selected
DRM device: /dev/dri/card1 (auto-detected)
```

### Optimus ラップトップ (Intel + NVIDIA)

Optimus 環境では、NVIDIA GPU が存在してもディスプレイは通常 Intel iGPU 経由で出力されます。`device = "auto"` はこれを自動的に処理します — 接続中のディスプレイがない GPU はスキップされます。

`No connected connector found` エラーで bcon が起動しない場合、どの GPU にディスプレイが接続されているか確認してください:

```bash
# 利用可能な DRM デバイスを確認
ls -l /dev/dri/card*

# 各デバイスの GPU を確認
udevadm info -a /dev/dri/card0 | grep -i vendor
udevadm info -a /dev/dri/card1 | grep -i vendor
```

**NVIDIA GPU を直接使用したい場合**、カーネルモードセッティングを有効にしてください:

```bash
echo 'options nvidia-drm modeset=1' | sudo tee /etc/modprobe.d/nvidia-drm.conf
sudo update-initramfs -u
sudo reboot
```

それでも動作しない場合 (Optimus では一般的)、Intel iGPU を明示的に指定してください:

```toml
[drm]
device = "/dev/dri/card1"    # NVIDIA ではなく Intel iGPU を使用
```

## Nerd Fonts (アイコン表示)

**yazi**, **ranger**, **lsd**, **eza**, **fish** などでアイコンを表示するには Nerd Font が必要:

```bash
# Hack Nerd Font をダウンロード・インストール
sudo mkdir -p /usr/local/share/fonts
cd /usr/local/share/fonts
sudo curl -OL https://github.com/ryanoasis/nerd-fonts/releases/latest/download/Hack.tar.xz
sudo tar xf Hack.tar.xz && sudo rm Hack.tar.xz
sudo fc-cache -fv
```

`config.toml` で設定 — フォント名でもファイルパスでも指定可能:

```toml
[font]
symbols = "Hack Nerd Font Mono"    # フォント名で指定 (推奨)
# symbols = "/usr/local/share/fonts/HackNerdFontMono-Regular.ttf"  # パスでも可
```

`symbols` フォントは Powerline グリフ (U+E000-U+F8FF) や Nerd Font アイコンのフォールバックとして使用されます。指定しない場合、bcon は fontconfig 経由でインストール済みの Nerd Font を自動検出します。

注: Powerline 矢印グリフ (E0B0-E0B7) はフォントに関係なくプログラムでピクセルパーフェクトに描画されます。

## 推奨フォント

デフォルトの等幅フォント (DejaVu Sans Mono) は**リガチャ非対応**です。`=>` `->` `!=` `===` などのリガチャを有効にするには、リガチャ対応フォントをインストールしてください:

| フォント | リガチャ | インストール (Debian/Ubuntu) | 備考 |
|---------|---------|---------------------------|------|
| **JetBrains Mono** | `=>` `->` `!=` `<=` | `sudo apt install fonts-jetbrains-mono` | 普段使いにおすすめ — 可読性のバランスが良い |
| **FiraCode** | `=>` `->` `!=` `===` `>=` `\|>` ... | `sudo apt install fonts-firacode` | リガチャの種類が最も多い — デモ映えする |
| **Cascadia Code** | `=>` `->` `!=` `<=` | [GitHub releases](https://github.com/microsoft/cascadia-code/releases) | Microsoft 製コーディングフォント |

```toml
[font]
main = "JetBrains Mono"    # または "Fira Code"
```

## フォントサイズ

デフォルトのフォントサイズは `16.0` (px) です。高解像度ディスプレイでは、見やすいサイズに変更してください:

| 解像度 | 推奨サイズ |
|--------|-----------|
| 1080p (FHD) | 16.0 (デフォルト) |
| 1440p (QHD) | 18.0 – 20.0 |
| 2160p (4K) | 22.0 – 28.0 |

```toml
[font]
size = 24.0
```

ランタイムでも `Ctrl+Plus` / `Ctrl+Minus` で変更可能です (`Ctrl+0` でリセット)。
