# 設定

**[English](configuration.md)** | Japanese

## 設定ファイルの場所

bcon は設定を複数のレイヤーでマージして読み込みます (XDG 流):

1. **組み込みデフォルト**: バイナリに埋め込まれた既定値 (常に存在)。
2. `/etc/bcon/config.toml`: サイト共通設定。通常はパッケージマネージャ
   がインストールします。組み込みデフォルトに上書き適用されます。
3. `~/.config/bcon/config.toml`: ユーザー個別の上書き。サイト共通設定に
   上書き適用されます。多くのユーザーが編集するのはこのレイヤーです。

ユーザー設定の所有者は bcon を起動したアカウントです。付属の systemd サービスは root の設定とシステムフォントを読みます。共用コンソールは `/etc/bcon/config.toml` で設定してください。個人のログインセッションから起動すると、そのアカウントの設定とフォントが使われます。

テーブルは再帰的にマージされ、スカラ・配列・`Option` フィールドは上位
レイヤーで丸ごと置き換えられます (helix / mpv と同じセマンティクス)。
ユーザーが書かなかったフィールドはサイト共通 → 組み込みデフォルトの順で
透けて見えるので、部分的なユーザー設定でも問題ありません (推奨)。

## 設定ファイルの生成: `--init-config`

`--init-config` はオプションのカンマ区切り引数を取ります。最初のトークン
が `system`、`user`、`/` または `~/` で始まるパスのいずれかであれば、
それが書き込み先になります。残りのトークンはプリセット名として扱われます。

### 書き込み先

| 形式 | 書き込み先 |
|---|---|
| `bcon --init-config=system` | `/etc/bcon/config.toml` |
| `bcon --init-config=user` | `~/.config/bcon/config.toml` |
| `bcon --init-config=/tmp/x.toml` | `/tmp/x.toml` (読み込みは `BCON_CONFIG` 参照、後述) |
| `bcon --init-config=~/foo.toml` | `$HOME/foo.toml` (tilde 展開、読み込みは `BCON_CONFIG` 参照、後述) |

`system` トークン使用時は `/etc/bcon/` への書き込み権限が必要なので
`sudo` で実行してください。

### コマンド実行例

```bash
sudo bcon --init-config=system,default
bcon --init-config=user,vim,jp
```

## 単一ファイルバイパス: `BCON_CONFIG`

環境変数 `BCON_CONFIG` にパスを設定し、そのファイルが存在する場合、
**そのファイルのみが読み込まれます** ─ `/etc/` と `~/.config/` の
レイヤーはスキップされ、マージは行われません。

主な用途は 2 つ:

1. **任意パスで生成したアドホック設定の読み込み**。
   `--init-config=/tmp/x.toml` や `--init-config=~/foo.toml` で生成
   したファイルは XDG 標準パス外なので、通常起動時には読み込まれません。
   `BCON_CONFIG` がそれら任意パス書き込みと実行時読み込みを橋渡しします。
2. **デバッグ**。`BCON_CONFIG=/dev/null bcon` は何もファイルを読まず
   組み込みデフォルトのみで起動するので、`/etc/bcon/` や `~/.config/bcon/`
   を触らずに baseline 比較ができます。

例:

```bash
bcon --init-config=~/foo.toml,vim       # ファイル生成
BCON_CONFIG=~/foo.toml bcon              # そのファイルだけを読み込み起動
```

## クリップボードと画像転送の権限

付属のサービスでは `/etc/bcon/config.toml`、個人で起動する場合は `~/.config/bcon/config.toml` で設定します。どちらの項目も既定値は `false` です。

```toml
[security]
allow_clipboard_read = false
allow_kitty_remote = false
```

- **クリップボード**　アプリからのコピーは既定で使えます。casty などのアプリで Ctrl+V を押すと、その貼り付けに必要な読み取りを許可します。Ctrl+Shift+V では bcon が貼り付けます。`allow_clipboard_read` を有効にすると、SSH 先のアプリを含め、キーを押さずに読み取れます。
- **画像転送**　付属の systemd サービスでも、直接転送と、ログインユーザーの非公開ディレクトリからのファイル転送（`t=f`）が既定で使えます。対象は `/tmp`、`/dev/shm`、`/run/user/<uid>` 以下です。SSH 越しなど端末からファイルを読めない環境では直接転送を使ってください。一般ユーザーで bcon を起動した場合は、`allow_kitty_remote` を有効にすると、ほかのパス・削除を伴う一時ファイル・共有メモリも使えます。

`allow_kitty_remote = true` を設定すると、同じマシンの
`mpv --vo=kitty --vo-kitty-use-shm=yes VIDEO` から POSIX 共有メモリ（`t=s`）で転送できます。
systemd サービスでは `/etc/bcon/config.toml` に設定します。ペインごとにログインユーザーの
権限で共有メモリを開き、読み取り後に削除します。ログイン前と root ログイン時は使えません。
ファイルのパス制限と一時ファイルの削除禁止は維持されます。SSH 先を含む端末出力から
ユーザー所有の共有メモリの読み取りと削除を要求できるため、信頼できる環境でのみ有効に
してください。通常の `mpv --vo=kitty VIDEO` にはこの許可は不要です。

ファイルと共有メモリは
256 MiB 以下の通常ファイルが対象です。生の画素データは展開後のサイズが画像の寸法と
形式に一致する必要があります。複数の画像を含む場合は `O` と `S` で対象範囲を指定します。
mpv 0.40.0 では bcon が開く前に同じ名前を再利用することがあり、フレームが欠ける場合があります。

## 日本語入力の起動

IME が有効な場合、bcon は接続後に fcitx5 の現在の入力グループをバックグラウンドで
確認します。Mozc が含まれていれば、初回入力時の待ち時間を減らすために設定の
読み取りを要求し、先読みを促します。共有の fcitx5 が CPU やメモリを使い始める
時期が早まる場合があります。選択中の入力方式や設定は変わりません。
グループ情報を取得できない場合は fcitx5 に読み込みを任せます。

## 画面の回転

タブレットや縦置きモニターでは、設定に次を追加します。

```toml
[display]
rotation = 90

[font]
render_mode = "grayscale"
```

`rotation` は時計回りに `0`（既定）、`90`、`180`、`270` 度を指定します。
変更後は bcon を再起動してください。90/270 度では端末の論理的な幅と高さが
入れ替わり、文字・画像・UI・ポインター座標に同じ回転が適用されます。
対応していない正の角度は警告を出し、`0` に戻ります。

グレースケールにすると、回転後の文字とパネルのサブピクセル配列が合わない
場合の色にじみを避けられます。LCD 描画を使う場合は、回転後の配列に合わせて
`lcd_subpixel`（`rgb`、`bgr`、`vrgb`、`vbgr`）を選んでください。
描画モードやサブピクセル配列の変更後も再起動が必要です。

`bcon@tty2.service` を使う場合は `/etc/bcon/config.toml` を編集し、
`sudo systemctl restart bcon@tty2` の後に `Ctrl+Alt+F2` で tty2 に切り替えます。
rootless セッションでは `~/.config/bcon/config.toml` を使えます。

## 利用可能なプリセット

| プリセット | 説明 |
|-----------|------|
| `default` | 標準キーバインド (Ctrl+Shift+C/V など) |
| `vim` | Vim ライクスクロール (Ctrl+Shift+U/D) |
| `emacs` | Emacs ライクスクロール (Alt+Shift+V/N) |
| `japanese` / `jp` | CJK フォント + IME 自動無効化 |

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
ime_disabled_apps = ["vim", "nvim", "emacs", "less", "man"]

[keyboard]
repeat_delay = 400           # キーリピート遅延 (ms)
repeat_rate = 30             # キーリピートレート (ms)
xkb_layout = "jp"            # XKB キーボードレイアウト
xkb_options = "ctrl:nocaps"  # XKB オプション (Caps Lock を Ctrl に)

[mouse]
speed = 1.0                  # カーソル速度倍率 (デフォルト: 1.0、4K では 1.5〜2.0 推奨)

[display]
prefer_external = true       # 外部モニター優先 (HDMI/DP > 内蔵)
auto_switch = true           # ホットプラグ時に自動切り替え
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

ログイン済みのペインから開いた分割ペインやタブはクリップボードを共有します。新しいログインは空のクリップボードで始まります。一般ユーザーで実行する場合は `paths.clipboard_file` に本人だけが読み書きできるファイルを指定できます。

スクリーンショットは権限 0600 で保存します。root サービスでは、開いている全ペインと表示中の通知が同じ一般ユーザーに属するときに撮影できます。保存処理はそのユーザーの権限で実行し、`~` はそのホームを指します。保存先のディレクトリは事前に作成してください。

### 画面解像度

既存の `[display]` セクションに `resolution` を設定し、bcon を再起動します。幅と高さは `rotation` を適用する前の値で指定してください。

| 設定値 | モードの選び方 |
| --- | --- |
| `"auto"`（既定） | 選択した端子で現在出力中のモードと DRM の推奨モードを総画素数（幅 × 高さ）で比較し、大きい方を選びます。同じなら現在のモードを維持します。 |
| `"current"` | 低解像度でも現在のモードを維持します。出力中のモードがなければ推奨モードを使います。 |
| `"preferred"` | 従来どおり、DRM が推奨とした最初のモードを使います。 |
| `"1920x1080"` | 指定した幅と高さに一致するモードを、現在、推奨、その他の DRM 一覧順に探します。 |
| `"1920x1080@60"` | 幅と高さに加えて、DRM が報告するリフレッシュレート（整数 Hz）も一致するモードを選びます。 |

たとえば KVM の推奨が 1280×800 でも、Linux が `video=1920x1080` を適用済みなら、`auto` は 1920×1080 を維持します。起動時が 1024×768 なら 1280×800 に切り替えます。一覧にさらに大きいモードがあっても、この判断には影響しません。

`auto` で現在と推奨の片方しか取得できない場合は、取得できた方を使います。両方ない場合や、`preferred` で推奨がない場合は一覧の先頭を使います。指定が不正な場合や一致するモードがない場合は、警告をログに残して `auto` に戻ります。

### モニターの切替と復旧

選択した GPU で 1 画面を使用します。ローカルの evdev キーボードで Ctrl、Alt、Shift を先に押し、**文字キーを加えた 4 キーを 2 秒間押し続けます**。途中で離すと取り消し、押し続けても 1 回しか発動しません。短押しも端末には送りません。既存の `[keybinds]` セクションで変更でき、`[]` で個別に無効化できます。

```toml
[keybinds]
display_next = ["ctrl+alt+shift+p"]
display_restore = ["ctrl+alt+shift+r"]
display_safe = ["ctrl+alt+shift+s"]
```

- **P** で次のモニターを試します。1 台しかない場合は切り替わりません。
- **R** で直前の出力先と表示モードへの復帰を試みます。
- **S** で再検出し、対応モードから 60 Hz に近い低負荷の候補を試します。動画用プレーンと VRR を無効にします。解像度が変わらない場合もあります。

手動または自動で未確認のモニターに切り替えたら、**F12** で確定します。**Esc** または 15 秒経過で元の画面への復帰を試みます。通常の文字入力では確定しません。確認結果はメモリ内に保持し、接続構成の変更を検出すると破棄します。確認中は端末の行数・桁数を維持します。解像度が異なる場合も再起動せず、確定後に回転に合わせてペインとポインター座標を調整します。

`auto_switch` と `prefer_external` が有効なら、優先度の高い外部モニターを接続すると確認画面に切り替わります。`auto_switch = false` で使用中の画面を維持できます。この場合も使用中の画面が切断されると復旧を試みます。使用中に全画面が切断された場合は、シェルを維持し、新たな文字入力を抑止して、再試行の間隔を延ばしながら再接続を待ちます。Ctrl+Alt+Fn での VT 切替は引き続き使えます。ログインサービスの起動時に DRM デバイスにモニターが接続されていない場合は、テキストモードのまま接続を待ちます。

DRM デバイスにアクセスできる環境では `bcon --list-modes` でモードを確認できます。`bcon --safe-mode` で起動すると現在のモードを優先し、KMS の追加機能を無効にします。Atomic KMS では適用前に構成を検証しますが、物理モニターに映ることまでは保証できません。従来のドライバーで別の CRTC を先に停止する必要がある切替は見送ります。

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
