# bcon で Kitty Graphics を使う

[English](kitty-apps.md) · [対応一覧・検証バージョン](kitty-compatibility.ja.md) · [README](../README.ja.md)

まず bcon のペインで、下のコマンドを試してください。画像や動画のファイル名は手元のものに置き換えます。
bcon 自身が Kitty Graphics に対応しているので、端末名や `TERM` を変更する必要はありません。

[Kitty Graphics のプロトコル仕様（英語）](https://sw.kovidgoyal.net/kitty/graphics-protocol/)

[コマンド](#コマンド) · [Neovim プラグイン](#neovim-プラグイン) · [ライブラリ](#ライブラリ) · [画像が出ないとき](#画像が出ないとき) · [アプリ開発者の方へ](#アプリ開発者の方へ)

## コマンド

bcon は Kitty Graphics と Sixel の両方に対応しています。通常はそのまま画像を表示できますが、アプリによっては Kitty Graphics を明示的に指定する必要があります。

Debian の KVM ゲストで、bcon のログと実際の画面を確認しました。

各画像は bcon 上で Kitty Graphics を使って表示した画面です。クリックすると原寸で開きます。オーロラの映像と静止画は [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/) を使用しました。

[Chafa](#chafa) · [timg](#timg) · [casty](#casty) · [mpv](#mpv) · [desktui](#desktui) · [fzf](#fzf) · [presenterm](#presenterm) · [rmpc](#rmpc) · [terminal-code](#terminal-code) · [Yazi](#yazi) · [Fastfetch](#fastfetch) · [kitten icat](#kitten-icat-0411) · [ranger](#ranger) · [Überzug++](#überzug) · [Neofetch](#neofetch) · [Viu](#viu) · [ratatui-image](#ratatui-image-cli)

共有メモリ（SHM）はアプリと bcon が同じ共有メモリにアクセスできる場合に使えます。SSH 先からは直接転送を使ってください。ファイル転送と共有メモリ転送は別の方式です。

### Chafa

写真やイラストを端末に表示するコマンドライン画像ビューアです。

Chafa 1.14.5 で Kitty Graphics を指定します。Sixel を使う場合は `-f sixels` に変更します。

```sh
chafa -f kitty photo.png
```

<a href="../demo/chafa.png"><img src="../demo/chafa.png" width="400" alt="Chafa で色分けした立体グラフを表示"></a>

### timg

画像や動画を端末に表示し、複数の画像を並べて見比べられるビューアです。

timg 1.6.0 で自動判定が文字ブロック表示になる場合は、Kitty Graphics を指定します。

```sh
timg -p kitty photo.jpg
```

<a href="../demo/kitty/timg.png"><img src="../demo/kitty/timg.png" width="400" alt="timg で宇宙から見た地球とオーロラを表示"></a>

### casty

X11 や Wayland なしで JavaScript や CSS を使ったサイトも閲覧できる、Chrome ベースの TUI ブラウザです。

casty 1.5.0 は自動で Kitty Graphics を使います。[インストール方法](../README.ja.md#bcon-で-web-を見る)

```sh
casty https://example.com
```

<a href="../demo/casty.png"><img src="../demo/casty.png" width="400" alt="casty でローカルの bcon デモページを表示"></a>

### mpv

動画や音楽を再生でき、映像を端末に直接出力できるメディアプレーヤーです。

mpv 0.40.0 ではローカルでも SSH 経由でも、まずは直接転送を試してください。

```sh
mpv --vo=kitty video.mp4
```

同じマシンで一般ユーザーとして再生する場合は、共有メモリで画像を渡すこともできます。

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

mpv 0.40.0 では[共有メモリ名の再利用（英語）](performance.md#who-removes-the-shared-memory-name)でフレームが欠ける場合があります。その場合は直接転送を使ってください。

<a href="../demo/mpv.png"><img src="../demo/mpv.png" width="400" alt="mpv で国際宇宙ステーションから見たオーロラを再生"></a>

### desktui

リモートのデスクトップを端末から操作できる VNC クライアントです。

ローカルの bcon と desktui 0.4.0 の間で共有メモリを使います。接続先とパスワードファイルは環境に合わせてください。

```sh
desktui --transfer shm --password-file .vpass 127.0.0.1:4
```

<a href="../demo/kitty/desktui.png"><img src="../demo/kitty/desktui.png" width="400" alt="desktui で VNC 接続先の端末と時計を表示"></a>

### fzf

ファイル名などをあいまい検索し、候補をプレビューしながら選べるツールです。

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

<a href="../demo/kitty/fzf.png"><img src="../demo/kitty/fzf.png" width="400" alt="fzf で選択した波形の画像を右側にプレビュー"></a>

### presenterm

Markdown で書いたスライドを画像付きで上映できる端末用のプレゼンテーションツールです。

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

<a href="../demo/kitty/presenterm.png"><img src="../demo/kitty/presenterm.png" width="400" alt="presenterm で南極のオーロラのスライドを表示"></a>

### rmpc

アルバムのジャケットを見ながら曲を選べる Music Player Daemon（MPD）用の音楽クライアントです。

曲と同じディレクトリに `cover.png` を置き、MPD で再生中に [rmpc](https://github.com/mierak/rmpc) を起動します。再生中と停止後のジャケット表示を確認しました。

```sh
rmpc
```

ローカルの MPD がポート 16600 を使う場合

```sh
MPD_HOST=127.0.0.1 MPD_PORT=16600 rmpc
```

<a href="../demo/kitty/rmpc.png"><img src="../demo/kitty/rmpc.png" width="400" alt="rmpc の再生キューとアルバムのジャケット"></a>

### terminal-code

code-server を使って、端末の中で VS Code の編集画面を操作できるツールです。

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

<a href="../demo/terminal-code.png"><img src="../demo/terminal-code.png" width="400" alt="terminal-code で Python ファイルを編集"></a>

### Yazi

ファイルを選ぶたびに画像や文書のプレビューが切り替わる端末用ファイルマネージャーです。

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

**Kitty Graphics を試す場合**は、次のコマンドで起動してください。

```sh
env KITTY_WINDOW_ID=1 yazi ~/Pictures
```

[Yazi の端末判定](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-emulator/src/brand.rs#L51-L93)を利用して Kitty Graphics を有効にしています。ほかのアプリにも影響するため、この環境変数は Yazi の起動時だけ指定してください。

[連続切り替えの実測結果（英語）](performance.md#yazi-previews-and-kitty-placement)

画面例ではプレビュー欄を広げています。

<a href="../demo/yazi.png"><img src="../demo/yazi.png" width="400" alt="Yazi で国際宇宙ステーションから見たオーロラの静止画をプレビュー"></a>

### Fastfetch

OS やハードウェアの情報を好きなロゴと一緒に表示できるツールです。

Fastfetch 2.40.4 でシステム情報の横にローカルの PNG を表示します。検証環境では `--kitty` だと文字のロゴになりました。

```sh
fastfetch --kitty-direct "$PWD/logo.png"
```

<a href="../demo/fastfetch.png"><img src="../demo/fastfetch.png" width="400" alt="Fastfetch で Debian のシステム情報とカラフルなリングのロゴを表示"></a>

### kitten icat 0.41.1

kitty に付属するコマンドで、画像ファイルを端末に直接表示できます。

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

<a href="../demo/kitty/icat.png"><img src="../demo/kitty/icat.png" width="400" alt="kitten icat で立体グラフを表示"></a>

### ranger

Vim 風のキー操作でフォルダーを移動し、ファイルの中身を確認できるファイルマネージャーです。

[4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb) では Pillow を用意し、`~/.config/ranger/rc.conf` に次の設定を追加します。Debian の 1.9.4-2 は `TERM` に kitty がないと表示を拒否します。

```text
set preview_images true
set preview_images_method kitty
```

<a href="../demo/kitty/ranger.png"><img src="../demo/kitty/ranger.png" width="400" alt="ranger のファイル一覧とオーロラのプレビュー"></a>

### Überzug++

ファイルマネージャーなどのアプリから、端末の指定位置に画像を表示するためのツールです。

レイヤーを起動し、呼び出し側から画像の追加命令を送ります。

```sh
ueberzug layer -o kitty
```

<a href="../demo/kitty/ueberzug.png"><img src="../demo/kitty/ueberzug.png" width="400" alt="Überzug++ で色付きの曲線を重ねて表示"></a>

### Neofetch

OS やシェルなどのシステム情報をロゴの横にまとめて表示するツールです。

kitty のツールが必要です。

```sh
neofetch --kitty "$PWD/logo.png" --config none
```

<a href="../demo/kitty/neofetch.png"><img src="../demo/kitty/neofetch.png" width="400" alt="Neofetch のシステム情報とカスタムロゴ"></a>

### Viu

コマンド一つで端末に画像を表示できる、Rust 製の画像ビューアです。

```sh
viu photo.png
```

通常版の Viu 1.7.0 はこのコマンドで Sixel を使います。下の画像は、Kitty Graphics の動作確認用に viuer の `use_sixel` を無効にした**検証用ビルド**で撮影しました。

<a href="../demo/kitty/viu-test.png"><img src="../demo/kitty/viu-test.png" width="400" alt="Viu の検証用ビルドで波形の画像を表示"></a>

### ratatui-image CLI

付属の CLI（13.0.0-rc.2）では、次のコマンドで自動的に Kitty Graphics の共有メモリ転送が選ばれました。

```sh
ratatui-image photo.png
```

<a href="../demo/kitty/ratatui-image.png"><img src="../demo/kitty/ratatui-image.png" width="400" alt="ratatui-image の CLI で曲線の画像と Kitty の判定結果を表示"></a>

### Bash・Zsh の alias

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

## Neovim プラグイン

### image.nvim

Markdown などの文書内に画像を表示できる Neovim プラグインです。

ImageMagick とプラグインの描画 API で確認しました。

```lua
require("image").setup({ backend = "kitty", processor = "magick_cli" })
```

<a href="../demo/kitty/image-nvim.png"><img src="../demo/kitty/image-nvim.png" width="400" alt="image.nvim で Markdown の本文にグラフを表示"></a>

### snacks.nvim

画像ファイルをエディタ内でプレビューできる機能を備えた Neovim プラグイン集です。

プラグインの設定に次の項目を追加し、PNG を開きます。

```lua
image = { enabled = true, force = true },
```

<a href="../demo/kitty/snacks-nvim.png"><img src="../demo/kitty/snacks-nvim.png" width="400" alt="snacks.nvim でオーロラの画像を開いた画面"></a>

## ライブラリ

### ratatui-image

Rust の TUI フレームワーク Ratatui で画像を表示するためのウィジェットです。

Rust アプリでは `Picker::from_query_stdio()` で端末の表示方式とセルサイズを取得できます。[実装例](https://github.com/benjajaja/ratatui-image/tree/c3d6142/examples) · [付属の CLI で試す](#ratatui-image-cli)

### textual-image 0.14.4

Textual や Rich を使った Python アプリに画像を組み込めるライブラリです。

通常は Sixel が優先されます。Python で Kitty を指定する例です。

```python
from rich import print
from textual_image.renderable.tgp import Image

print(Image("photo.png"))
```

<a href="../demo/kitty/textual-image.png"><img src="../demo/kitty/textual-image.png" width="400" alt="textual-image でカラーの波形を表示"></a>

### term-image 0.7.2

Python から端末に画像を表示し、表示サイズや配置を調整できるライブラリです。

問い合わせ後に端末名も確認します。次の指定は対応確認を省くため、bcon 内に限定してください。

```python
from term_image.image import KittyImage

KittyImage.forced_support = True
KittyImage.from_file("photo.png").draw()
```

<a href="../demo/kitty/term-image.png"><img src="../demo/kitty/term-image.png" width="400" alt="term-image で複数の波が交差するグラフを表示"></a>

## 画像が出ないとき

1. tmux や Zellij を抜けて、bcon のペインで次のコマンドを試します。

   ```sh
   chafa -f kitty photo.png
   ```

2. SSH 先からは直接転送を選びます。`--kitty-direct` という名前でも、Fastfetch が渡すのはファイルのパスです。接続先のファイルをローカルの bcon は読めません。
3. ローカルの一般ユーザーでファイル転送だけが失敗する場合は、[画像転送の権限](permissions.ja.md)を確認します。
4. mpv 0.40.0 の共有メモリ再生でコマ落ちする場合は、`--vo-kitty-use-shm=yes` を外します。[mpv の使い方](#mpv)

## アプリ開発者の方へ

Kitty Graphics 対応アプリを開発されている方へ。bcon でも画像を自動表示できるようにしていただけるとうれしいです。

対応の確認には [Kitty Graphics の問い合わせ](https://sw.kovidgoyal.net/kitty/graphics-protocol/#querying-support-and-available-transmission-mediums)（`a=q`）をおすすめします。
端末名で判定する場合は、`TERM_PROGRAM=bcon` または XTVERSION の応答に含まれる `bcon <バージョン>` を使えます。既定の `TERM` は `xterm-256color` です。
