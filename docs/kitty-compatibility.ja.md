# Kitty Graphics 対応一覧

[English](kitty-compatibility.md) · [アプリ別の使い方・設定例](kitty-apps.ja.md) · [README](../README.ja.md)

**そのまま Kitty** は、アプリのインストール後、画像方式の指定なしで Kitty Graphics が使えます。
**そのまま Sixel** も通常起動で画像が表示されます。Kitty を選びたい場合だけ「Kitty で使うには」を参照してください。

## アプリ

| アプリ | 用途 | 検証版 | bcon での動作 | Kitty で使うには | コメント |
| --- | --- | --- | --- | --- | --- |
| casty | Web ブラウザー | 1.5.0 | そのまま Kitty | `casty https://example.com` | 自動で Kitty を使用。 |
| kitten icat | 画像ビューア | 0.41.1 | そのまま Kitty | `kitten icat --transfer-mode=memory photo.png` | ローカルの共有メモリを指定。省略時は自動判定。 |
| presenterm | スライド表示 | 0.16.1 | そのまま Kitty | `presenterm slides.md` | 明示する場合は `presenterm --image-protocol kitty-local slides.md`。 |
| rmpc | 音楽プレーヤー | 0.12.0 | そのまま Kitty | `rmpc` | MPD とジャケット画像が必要。 |
| fzf | ファイル検索 | 0.76.0 | 引数指定 | [画像プレビューのコマンド](kitty-apps.ja.md#fzf) | kitten icat 0.41.1 と併用。 |
| terminal-code | コードエディタ | 0.4.7 | 要準備 | `xvfb-run -a tode example.py` | [X サーバーなしの起動は実験中](kitty-apps.ja.md#terminal-code)。bcon 開発版で確認。 |
| Chafa | 画像変換・表示 | 1.14.5 | 引数指定 | `chafa -f kitty photo.png` | Sixel は `-f sixels`。 |
| timg | 画像ビューア | 1.6.0 | 引数指定 | `timg -p kitty photo.jpg` | 文字ブロック表示になる場合もこの指定を使用。 |
| mpv | 動画プレーヤー | 0.40.0 | 引数指定 | `mpv --vo=kitty video.mp4` | 共有メモリ指定でコマ落ちするため直接転送を推奨。 |
| Fastfetch | システム情報 | 2.40.4 | 引数指定 | `fastfetch --kitty-direct "$PWD/logo.png"` | ローカル PNG 用。`--kitty` では文字ロゴになった。 |
| Neofetch | システム情報 | 7.1.0 (`ccd5d9f`) | 引数指定 | `neofetch --kitty "$PWD/logo.png" --config none` | kitty のツールが必要。 |
| Überzug++ | 画像表示補助 | `13c8618` | 引数指定 | `ueberzug layer -o kitty` | 呼び出し側から画像追加命令を送る。 |
| ranger | ファイラー | 1.9.4 (Debian 1.9.4-2) | 非対応 | 開発版の行を参照 | 正式版は `TERM` に kitty がないと表示を拒否。 |
| ranger | ファイラー | [4bd20bb](https://github.com/ranger/ranger/tree/4bd20bb) | 設定が必要 | `ranger --cmd='set preview_images true' --cmd='set preview_images_method kitty' ~/Pictures` | **未リリース**。要 Pillow。 |
| Yazi | ファイラー | 26.9.1 | そのまま Sixel | `env KITTY_WINDOW_ID=1 yazi ~/Pictures` | [実験中](kitty-apps.ja.md#yazi)。子プロセスにも影響。常時設定しない。 |
| Viu | 画像ビューア | 1.7.0 (`3a1be37`) | そのまま Sixel | `viu photo.png` は Sixel。Kitty 指定なし。 | **検証用ビルドのみ**。viuer 0.12.0 の `use_sixel` を無効にして確認。 |
| ratatui-image CLI | 画像ビューア | 13.0.0-rc.2 (`c3d6142`) | そのまま Kitty | `ratatui-image photo.png` | **リリース候補版**。共有メモリを選択。利用アプリの実装による。 |

## 追加の動作検証

| アプリ | 用途 | 検証版 | bcon での動作 | Kitty で使うには | コメント |
| --- | --- | --- | --- | --- | --- |
| tdf | PDF ビューア | 0.5.0 | そのまま Kitty | `tdf demo.pdf` | 共有メモリで表示。`j` で次ページを確認。 |
| mddog | Markdown ビューア | 1.16.0 | そのまま Kitty | `mdd demo.md` | 文書内の相対パスの PNG を表示。 |
| desktui | VNC クライアント | 0.4.0 | そのまま Kitty | `desktui --transfer shm --password-file .vpass 127.0.0.1:4` | ゲスト内の VNC サーバーに接続し、表示とキー入力を確認。 |
| Chawan | Web ブラウザー | 0.5.4 | 画像の読み込みを有効化 | `cha -o buffer.images=true URL` | Kitty を自動選択。`-o display.image-mode=kitty` でも確認。 |
| gnuplot | グラフ描画 | 6.0.2 | 引数指定 | `gnuplot -e "set term kittycairo size 600,360; plot sin(x)"` | `kittygd` でも確認。 |
| Broot | ファイラー | 1.63.0 | そのまま Sixel | `broot --conf kitty.toml photos` | `kitty.toml` に `kitty_graphics_display = "direct"` と記入。画像を選んで Ctrl+→。環境変数 `BROOT_GRAPHICS_PROTOCOL=kitty` だけでは文字ブロックになった。 |
| Pi | コーディング支援 | 1.10.0 | 環境変数 | `PI_IMAGE_PROTOCOL=kitty pi` | 保存済みセッション内の画像を確認。既定では画像なし。 |
| Neovim | エディタ | 0.13.0 | 標準 Lua API | 下記のコマンド | **実験的 API**。プラグインなしで PNG の表示と削除を確認。 |
| Codex CLI | コーディング支援 | 0.178.0 | 既定では画像なし | 通常の指定方法は未確認 | Ctrl+T の履歴では画像のパスのみ。診断用に端末判定を変えた場合に限り Kitty 描画を確認。 |

Neovim で PNG を表示する例です。

```sh
nvim --clean -c "lua vim.ui.img.set(vim.fn.readblob('photo.png'),{row=3,col=4,width=32,height=9,zindex=50})"
```

Pi はローカルのテスト用セッション、Codex CLI は `--no-daemon` とローカルの模擬 API で `view_image` の結果を確認しました。外部サービスへの接続は検証対象外です。

## Neovim プラグイン

| アプリ | 用途 | 検証版 | bcon での動作 | Kitty で使うには | コメント |
| --- | --- | --- | --- | --- | --- |
| image.nvim | Neovim 画像表示 | `365e2ac` | 設定が必要 | `backend = "kitty", processor = "magick_cli"` | Kitty は既定。ImageMagick とプラグイン API で PNG を確認。 |
| snacks.nvim | Neovim 画像プレビュー | `c3c86b1` | 設定が必要 | `image = { enabled = true, force = true }` → `nvim photo.png` | 端末名の判定を上書きして PNG を確認。 |

## ライブラリ

| アプリ | 用途 | 検証版 | bcon での動作 | Kitty で使うには | コメント |
| --- | --- | --- | --- | --- | --- |
| ratatui-image | Rust 画像表示 | 13.0.0-rc.2 (`c3d6142`) | 自動判定 | [Rust での使い方](kitty-apps.ja.md#ratatui-image) | 表示方式は呼び出し側の実装による。 |
| textual-image | Python 画像表示 | 0.14.4 | そのまま Sixel | `python3 -c 'from textual_image.renderable.tgp import Image; from rich import print; print(Image("photo.png"))'` | Python で Kitty を明示。通常の `Image` は Sixel 優先。 |
| term-image | Python 画像表示 | 0.7.2 | 強制指定 | `python3 -c 'from term_image.image import KittyImage; KittyImage.forced_support=True; KittyImage.from_file("photo.png").draw()'` | **実験中**。対応確認を省略するため bcon 内に限定。 |

## 検証条件

2026年12月17日、Debian の QEMU/KVM ゲストで、bcon の開発ビルド（`89facd2` に画像とキー入力の修正を追加）を使用しました。
bcon のペインでデコードログと画面を確認しました。短い英数字は検証した Git コミットです。Neovim は 0.13.0 を使用しました。
公開済みの bcon 1.9.1 や SSH、tmux、Zellij 経由では結果が異なる場合があります。
