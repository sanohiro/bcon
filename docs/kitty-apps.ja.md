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

| アプリ | コマンド | ポイント |
| --- | --- | --- |
| Chafa 1.14.5 | `chafa -f kitty photo.png` | 画像の出力形式を指定します。Sixel なら `-f sixels` を使います。 |
| timg 1.6.0 | `timg -p kitty photo.jpg` | 自動判定で文字のブロックが表示される場合も、画像として表示できます。 |
| Yazi 26.9.1 | `yazi ~/Pictures` | 通常は Sixel です。[Kitty で試す方法](#yazi)もあります。 |
| mpv 0.40.0 | `mpv --vo=kitty video.mp4` | ローカルでも SSH 先でも使える直接転送です。 |
| Fastfetch 2.40.4 | `fastfetch --kitty-direct "$PWD/logo.png"` | bcon が読めるローカルの PNG を指定します。検証環境では `--kitty` だと文字のロゴになりました。 |
| casty 1.5.0 | `casty https://example.com` | 自動で Kitty Graphics を使います。[インストール方法](../README.ja.md#bcon-で-web-を見る) |

## mpv

ローカルでも SSH 経由でも、まずは直接転送の `mpv --vo=kitty video.mp4` を試してください。

同じマシンで一般ユーザーとして再生する場合は、共有メモリで画像を渡すこともできます。

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

mpv 0.40.0 では[共有メモリ名の再利用（英語）](performance.md#who-removes-the-shared-memory-name)でフレームが欠ける場合があります。その場合は直接転送を使ってください。

## fzf

[fzf](https://github.com/junegunn/fzf) と `kitten icat` をインストールし、PNG があるディレクトリで実行します。上下キーでプレビューが切り替わります。

```sh
printf '%s\n' ./*.png | fzf --layout=reverse --preview \
  'kitten icat --clear --transfer-mode=stream --stdin=no --place="${FZF_PREVIEW_COLUMNS}x${FZF_PREVIEW_LINES}@0x0" {}'
```

## presenterm

`slides.md` に `![demo](photo.png)` を書き、`presenterm slides.md` で開きます。
[画像方式](https://mfontanini.github.io/presenterm/configuration/settings.html)の指定は `--image-protocol kitty-local`、直接転送は `--image-protocol kitty-remote` です。両方ともローカルで確認しました。

## rmpc

[MPD クライアントの rmpc](https://github.com/mierak/rmpc) で、曲と同じディレクトリに `cover.png` を置き、再生中に `rmpc` を起動します。MPD が 16600 番なら `MPD_HOST=127.0.0.1 MPD_PORT=16600 rmpc` です。アルバム画像の表示と停止時の切り替えを確認しました。

## terminal-code

[terminal-code](https://terminal-code.com/) 0.4.7 と code-server 4.132.0 で表示、入力、Ctrl+S による保存を確認しました。bcon の共有メモリとキーボードの修正が必要です。

- **仮想 X サーバーを使う場合**は Debian の `xvfb` と `xauth` を用意して `xvfb-run -a tode example.py`。
- **X11・Wayland なしで使う場合**（実験中）は、公式の既定パスにインストールした 0.4.7 で以下を Bash から実行します。同梱の描画プロセスを先に起動します。内部パスやソケット名はバージョンに依存します。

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

**終了は Ctrl+Q → Enter** を使います。検証時はこの手順で共有メモリが解放されました。ウィンドウを開いたまま別ペインから `tode --shutdown` を実行したときは、送信側が確保した 40 MiB が残りました。

## Yazi

Yazi 26.9.1 は [端末名と対応機能](https://github.com/sxyazi/yazi/blob/v26.9.1/yazi-adapter/src/drivers/drivers.rs#L20-L58) から表示方式を選びます。
bcon では両方の方式を検出すると Sixel を優先します。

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
通常の `yazi` で元の判定に戻ります。[連続切り替えの実測結果（英語）](performance.md#yazi-previews-and-kitty-placement)

プレビュー欄を広げ、Kitty Graphics で [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/) の静止画を表示した例です。

<a href="../demo/yazi.png"><img src="../demo/yazi.png" width="400" alt="Yazi で国際宇宙ステーションから見たオーロラの静止画をプレビュー"></a>

## Fastfetch

ローカルの PNG 画像をシステム情報の横に表示できます。

```sh
fastfetch --kitty-direct "$PWD/logo.png"
```

<a href="../demo/fastfetch.png"><img src="../demo/fastfetch.png" width="400" alt="Fastfetch で Debian のシステム情報とカラフルなリングのロゴを表示"></a>

## Bash・Zsh の alias

頻繁に使うものだけ `~/.bashrc` または `~/.zshrc` に追加できます。元のコマンドはそのまま使えます。

```sh
if [ "${TERM_PROGRAM:-}" = bcon ] && [ -z "${TMUX:-}${STY:-}${ZELLIJ:-}" ]; then
    alias kimg='timg -p kitty'
    alias kchafa='chafa -f kitty'
    alias kmpv='mpv --vo=kitty'
    alias kfetch='fastfetch --kitty-direct'
fi
```

新しいシェルで `kimg photo.jpg` や `kfetch "$PWD/logo.png"` と入力します。
Yazi の実験用指定も使うなら、上の `fi` の直前に `alias kyazi='env KITTY_WINDOW_ID=1 yazi'` を追加できます。

## ビューアとエディタ

以下も Debian KVM で Kitty のデコードと画面を確認しました。プラグインは単一の PNG の表示を試しました。[参照した実装（英語）](kitty-apps.md#source-review)

| アプリ | 使い方 |
| --- | --- |
| kitten icat 0.41.1 | `kitten icat photo.png`。転送方式の確認は `kitten icat --detect-support`。リモート向けの `kitten icat --transfer-mode=stream photo.png` もローカルで確認しました。 |
| ranger [4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb) | Pillow を用意し、`~/.config/ranger/rc.conf` に `set preview_images true` と `set preview_images_method kitty` を別々の行で追加します。Debian の 1.9.4-2 は `TERM` に kitty がないと拒否します。 |
| Neovim の image.nvim | `require("image").setup({ backend = "kitty", processor = "magick_cli" })`。ImageMagick とプラグインの API で確認しました。 |
| Neovim の snacks.nvim | 既存の設定に `image = { enabled = true, force = true }` を指定し、PNG を開きます。 |
| Überzug++ | 呼び出し側で `ueberzug layer -o kitty` を指定します。画像の追加命令は別途必要です。 |
| Neofetch | `neofetch --kitty "$PWD/logo.png" --config none`。kitty のツールが必要です。 |

## 自動判定とライブラリ

bcon は Kitty の画像 ID 付き問い合わせに先に返答し、その後に届く DA1（端末属性の問い合わせ）では Sixel 対応も伝えます。
両方使えるときの優先順位はアプリが決めます。端末名の偽装や Sixel の無効化は不要です。

- ratatui-image 13.0.0-rc.2 の CLI は自動判定で Kitty の共有メモリ転送を選択しました。
- Viu 1.7.0 は Sixel を優先しました。検証用に viuer の `use_sixel` を無効にしたビルドで Kitty の表示も確認しました。通常版のオプションではありません。
- textual-image 0.14.4 は Sixel 優先です。Python で `from textual_image.renderable import TGPImage` を使うと Kitty を選べます。
- term-image 0.7.2 は問い合わせ後に端末名も確認します。Python の検証では `from term_image.image import KittyImage` の後、`KittyImage.forced_support = True` を設定して表示しました。この指定は対応確認を省くので、bcon で使う場合に限ってください。

## 画像が出ないとき

1. tmux や Zellij を抜けて、bcon のペインで `chafa -f kitty photo.png` を試します。
2. SSH 先からは直接転送を選びます。`--kitty-direct` という名前でも、Fastfetch が渡すのはファイルのパスです。接続先のファイルをローカルの bcon は読めません。
3. ローカルの一般ユーザーでファイル転送だけが失敗する場合は、[画像転送の権限](permissions.ja.md)を確認します。
4. mpv 0.40.0 の共有メモリ再生でコマ落ちする場合は、`--vo-kitty-use-shm=yes` を外します。[mpv の使い方](#mpv)
