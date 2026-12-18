# bcon で Kitty Graphics を使う

[English](kitty-apps.md) · [対応一覧・検証バージョン](kitty-compatibility.ja.md) · [README](../README.ja.md)

まず bcon のペインで、下のコマンドを試してください。画像や動画のファイル名は手元のものに置き換えます。
bcon 自身が Kitty Graphics に対応しているので、端末名や `TERM` を変更する必要はありません。

[Kitty Graphics のプロトコル仕様（英語）](https://sw.kovidgoyal.net/kitty/graphics-protocol/)

## アプリ開発者の方へ

Kitty Graphics 対応アプリを開発されている方へ。bcon でも画像を自動表示できるようにしていただけるとうれしいです。

対応の確認には [Kitty Graphics の問い合わせ](https://sw.kovidgoyal.net/kitty/graphics-protocol/#querying-support-and-available-transmission-mediums)（`a=q`）をおすすめします。
端末名で判定する場合は、`TERM_PROGRAM=bcon` または XTVERSION の応答に含まれる `bcon <バージョン>` を使えます。既定の `TERM` は `xterm-256color` です。

## 動作を確認したアプリ

Debian の KVM ゲストで、bcon のログと実際の画面を確認しました。

[Chafa](#chafa) · [timg](#timg) · [casty](#casty) · [mpv](#mpv) · [desktui](#desktui) · [fzf](#fzf) · [presenterm](#presenterm) · [rmpc](#rmpc) · [terminal-code](#terminal-code) · [Yazi](#yazi) · [Fastfetch](#fastfetch)

共有メモリ（SHM）はアプリと bcon が同じ共有メモリにアクセスできる場合に使えます。SSH 先からは直接転送を使ってください。ファイル転送と共有メモリ転送は別の方式です。

## Chafa

Chafa 1.14.5 で Kitty Graphics を指定します。Sixel を使う場合は `-f sixels` に変更します。

```sh
chafa -f kitty photo.png
```

## timg

timg 1.6.0 で自動判定が文字ブロック表示になる場合は、Kitty Graphics を指定します。

```sh
timg -p kitty photo.jpg
```

## casty

casty 1.5.0 は自動で Kitty Graphics を使います。[インストール方法](../README.ja.md#bcon-で-web-を見る)

```sh
casty https://example.com
```

## mpv

mpv 0.40.0 ではローカルでも SSH 経由でも、まずは直接転送を試してください。

```sh
mpv --vo=kitty video.mp4
```

同じマシンで一般ユーザーとして再生する場合は、共有メモリで画像を渡すこともできます。

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

mpv 0.40.0 では[共有メモリ名の再利用（英語）](performance.md#who-removes-the-shared-memory-name)でフレームが欠ける場合があります。その場合は直接転送を使ってください。

## desktui

ローカルの bcon と desktui 0.4.0 の間で共有メモリを使います。接続先とパスワードファイルは環境に合わせてください。

```sh
desktui --transfer shm --password-file .vpass 127.0.0.1:4
```

## fzf

[fzf](https://github.com/junegunn/fzf) と `kitten icat` をインストールし、PNG があるディレクトリで実行します。上下キーでプレビューが切り替わります。

ローカルでは共有メモリを使えます。

```sh
printf '%s\n' ./*.png | fzf --layout=reverse --preview \
  'kitten icat --clear --transfer-mode=memory --stdin=no --place="${FZF_PREVIEW_COLUMNS}x${FZF_PREVIEW_LINES}@0x0" {}'
```

SSH 経由では直接転送を使います。

```sh
printf '%s\n' ./*.png | fzf --layout=reverse --preview \
  'kitten icat --clear --transfer-mode=stream --stdin=no --place="${FZF_PREVIEW_COLUMNS}x${FZF_PREVIEW_LINES}@0x0" {}'
```

## presenterm

同じディレクトリに `photo.png` と `slides.md` を置き、スライドに次の行を追加します。

```markdown
![demo](photo.png)
```

通常は自動判定で開けます。

```sh
presenterm slides.md
```

[画像方式](https://mfontanini.github.io/presenterm/configuration/settings.html)を指定する場合は、次のどちらかを選びます。両方ともローカルで確認しました。

ローカルのファイルを使った転送

```sh
presenterm --image-protocol kitty-local slides.md
```

直接転送（SSH 向け）

```sh
presenterm --image-protocol kitty-remote slides.md
```

## rmpc

曲と同じディレクトリに `cover.png` を置き、MPD で再生中に [rmpc](https://github.com/mierak/rmpc) を起動します。再生中と停止後のジャケット表示を確認しました。

```sh
rmpc
```

ローカルの MPD がポート 16600 を使う場合

```sh
MPD_HOST=127.0.0.1 MPD_PORT=16600 rmpc
```

## terminal-code

[terminal-code](https://terminal-code.com/) 0.4.7 と code-server 4.132.0 で表示、入力、Ctrl+S による保存を確認しました。bcon の共有メモリとキーボードの修正が必要です。

**仮想 X サーバーを使う場合**は Debian の `xvfb` と `xauth` を用意します。

```sh
xvfb-run -a tode example.py
```

**X11・Wayland なしで使う場合**（実験中）は、公式の既定パスにインストールした 0.4.7 で以下を Bash から実行します。同梱の描画プロセスを先に起動します。内部パスやソケット名はバージョンに依存します。

```bash
# 実験中。terminal-code 0.4.7 の既定のインストール先と同梱の Pixel を指定します。
app="$HOME/.local/lib/tode"
pixel="$app/node_modules/@zenbu-labs/pixel"

# X11・Wayland を使わず、仮想画面で描画するプロセスをバックグラウンドで起動します。
"$pixel/electron/dist/pixel" "$pixel/dist/bootstrap.js" "$app/dist/app/daemon.js" \
  --ozone-platform=headless '--screen-info={8192x8192}' </dev/null >/dev/null 2>&1 &

# 描画プロセスの通信用ソケットができるまで、最長約10秒待ちます。
for i in {1..100}; do
  [ -S "${XDG_STATE_HOME:-$HOME/.local/state}/tode/daemon/v0.4.7.sock" ] && break
  sleep 0.1
done

# 待ち時間を過ぎた場合も、ここでエディタの起動を試みます。
tode example.py
```

**終了は Ctrl+Q → Enter** を使います。検証時はこの手順で共有メモリが解放されました。ウィンドウを開いたまま別ペインから終了コマンドを実行したときは、送信側が確保した 40 MiB が残りました。

```sh
# 検証時に共有メモリが残った終了方法。通常は Ctrl+Q → Enter を使ってください。
# tode --shutdown
```

## Yazi

Yazi 26.9.1 は [端末名と対応機能](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-adapter/src/drivers/drivers.rs#L20-L58) から表示方式を選びます。
bcon では両方の方式を検出すると Sixel を優先します。

```sh
yazi ~/Pictures
```

**画像を次々に見たい場合**は、Yazi の `yazi.toml`（通常は `~/.config/yazi/yazi.toml`）でプレビューの待ち時間を短くできます。
既に `[preview]` があれば、その中の値だけを変更します。

```toml
[preview]
image_delay = 0
```

この設定だけでは転送方式は変わりません。スクロール中の画像処理が増えるので、重く感じたら既定の 30 ミリ秒に戻してください。

**Kitty Graphics を試す場合**は、bcon の仮想配置の修正を含むビルドで、次のコマンドを一度だけ実行してください。
古いビルドではプレビューが 1 セルに縮むことがあります。

```sh
env KITTY_WINDOW_ID=1 yazi ~/Pictures
```

これは [Yazi の端末判定](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-emulator/src/brand.rs#L51-L93) を利用した実験用の指定です。
`1` は実際の kitty ウィンドウ ID ではありません。Yazi から開くエディタやシェルにも引き継がれるため、シェル全体には export しないでください。
通常の起動方法で元の判定に戻ります。[連続切り替えの実測結果（英語）](performance.md#yazi-previews-and-kitty-placement)

プレビュー欄を広げ、Kitty Graphics で [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/) の静止画を表示した例です。

<a href="../demo/yazi.png"><img src="../demo/yazi.png" width="400" alt="Yazi で国際宇宙ステーションから見たオーロラの静止画をプレビュー"></a>

## Fastfetch

Fastfetch 2.40.4 でシステム情報の横にローカルの PNG を表示します。検証環境では `--kitty` だと文字のロゴになりました。

```sh
fastfetch --kitty-direct "$PWD/logo.png"
```

<a href="../demo/fastfetch.png"><img src="../demo/fastfetch.png" width="400" alt="Fastfetch で Debian のシステム情報とカラフルなリングのロゴを表示"></a>

## Bash・Zsh の alias

ローカルの bcon で、普段のコマンド名のまま Kitty Graphics を使う設定例です。使いたいものだけ `~/.bashrc` または `~/.zshrc` に追加してください。alias の名前はお好みで変更できます。

Fastfetch にはローカルの PNG を指定します。mpv は共有メモリを使いますが、[mpv 0.40.0 ではコマ落ちを確認しました](performance.md#december-15-2026-console-transfers)。このバージョンでは alias から `--vo-kitty-use-shm=yes` を外してください。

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

新しいシェルでの使用例

```sh
timg photo.jpg
chafa photo.png
mpv video.mp4
fastfetch
```

一度だけ alias を使わずに起動するには、コマンドの前に `command` を付けます。

```sh
command mpv --vo=kitty --vo-kitty-use-shm=no video.mp4
```

## ビューアとエディタ

以下も Debian KVM で Kitty のデコードと画面を確認しました。プラグインは単一の PNG の表示を試しました。[参照した実装（英語）](kitty-apps.md#source-review)

### kitten icat 0.41.1

ローカルで共有メモリを指定する例です。指定を省くと自動判定します。

```sh
kitten icat --transfer-mode=memory photo.png
```

転送方式の確認

```sh
kitten icat --detect-support
```

SSH 向けの直接転送もローカルで確認しました。

```sh
kitten icat --transfer-mode=stream photo.png
```

### ranger

[4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb) では Pillow を用意し、`~/.config/ranger/rc.conf` に次の設定を追加します。Debian の 1.9.4-2 は `TERM` に kitty がないと表示を拒否します。

```text
set preview_images true
set preview_images_method kitty
```

### image.nvim

ImageMagick とプラグインの描画 API で確認しました。

```lua
require("image").setup({ backend = "kitty", processor = "magick_cli" })
```

### snacks.nvim

プラグインの設定に次の項目を追加し、PNG を開きます。

```lua
image = { enabled = true, force = true },
```

### Überzug++

レイヤーを起動し、呼び出し側から画像の追加命令を送ります。

```sh
ueberzug layer -o kitty
```

### Neofetch

kitty のツールが必要です。

```sh
neofetch --kitty "$PWD/logo.png" --config none
```

## 自動判定とライブラリ

bcon は Kitty の画像 ID 付き問い合わせに先に返答し、その後に届く DA1（端末属性の問い合わせ）では Sixel 対応も伝えます。
両方使えるときの優先順位はアプリが決めます。端末名の偽装や Sixel の無効化は不要です。

- ratatui-image 13.0.0-rc.2 の CLI は自動判定で Kitty の共有メモリ転送を選択しました。
- Viu 1.7.0 は Sixel を優先しました。検証用に viuer の `use_sixel` を無効にしたビルドで Kitty の表示も確認しました。通常版のオプションではありません。

### textual-image 0.14.4

通常は Sixel が優先されます。Python で Kitty を指定する例です。

```python
from rich import print
from textual_image.renderable.tgp import Image

print(Image("photo.png"))
```

### term-image 0.7.2

問い合わせ後に端末名も確認します。次の指定は対応確認を省くため、bcon 内に限定してください。

```python
from term_image.image import KittyImage

KittyImage.forced_support = True
KittyImage.from_file("photo.png").draw()
```

## 画像が出ないとき

1. tmux や Zellij を抜けて、bcon のペインで次のコマンドを試します。

   ```sh
   chafa -f kitty photo.png
   ```

2. SSH 先からは直接転送を選びます。`--kitty-direct` という名前でも、Fastfetch が渡すのはファイルのパスです。接続先のファイルをローカルの bcon は読めません。
3. ローカルの一般ユーザーでファイル転送だけが失敗する場合は、[画像転送の権限](permissions.ja.md)を確認します。
4. mpv 0.40.0 の共有メモリ再生でコマ落ちする場合は、`--vo-kitty-use-shm=yes` を外します。[mpv の使い方](#mpv)
