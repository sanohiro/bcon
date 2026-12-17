# bcon

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![CI](https://github.com/sanohiro/bcon/actions/workflows/ci.yml/badge.svg)](https://github.com/sanohiro/bcon/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/sanohiro/bcon)](https://github.com/sanohiro/bcon/releases/latest)

Linux コンソール (TTY) 用 GPU アクセラレーション対応ターミナルエミュレータ — X11/Wayland 不要

**[Quick Start](#quick-start)** · **[インストール](docs/installation.ja.md#対応システム)** · **[設定](docs/configuration.ja.md)** · **[ドキュメント](#ドキュメント)** · **[bcon でできること](#bcon-でできること)** · **[English](README.md)**

- **GPU レンダリング** — DRM/KMS 上の OpenGL ES でシャープ＆スムーズな描画
- **Sixel & Kitty グラフィックス** — ターミナル上で直接画像を表示
- **内蔵ペイン分割 & タブ** — tmux 不要、グラフィックスパススルー問題なし
- **日本語入力** — Linux コンソールで Fcitx5 を利用可能

![bcon — Linux TTY 上で Claude Code、yazi（画像プレビュー付き）、vim を分割ペインで表示](demo/screenshot-split-panes.png)

[開発チェックリスト](docs/roadmap.ja.md) · [性能測定（英語）](docs/performance.md)

<a name="インストール"></a>

## Quick Start

[インストール](docs/installation.ja.md#対応システム)後は、Linux のテキストコンソールで **一般ユーザーとして起動（rootless）** するのがおすすめです。

```bash
bcon
```

終了するには `exit` を入力します。

[日本語入力とキーバインドの設定](docs/configuration.ja.md#設定ファイルの生成---init-config) · [ログイン画面から使う（systemd）](docs/installation.ja.md#systemd)

## なぜ bcon？

AI コーディングツール（Claude Code、Codex、Antigravity CLI など）の登場により、開発ワークフローは大きく変わりました。VSCode を開く機会は減り、ターミナルで過ごす時間が増えています。

ふと気づくと、X11/Wayland 上で動かしているのはターミナルエミュレータだけ — それなら、デスクトップ環境ごと省略できるのでは？

**bcon** はその答えです。Ghostty や Alacritty のようなモダンなターミナル体験を、Linux コンソール上で直接実現します。GPU アクセラレーション、True Color、Sixel/Kitty グラフィックス、日本語入力 — X11 なしで。

### bcon の役割

bcon は**画面分割とタブを内蔵**しています — 基本的なマルチプレクシングに tmux や screen は不要です。ターミナルマルチプレクサは Kitty graphics protocol のパススルーを壊すことが多く、bcon の画像表示機能が活かせなくなるため、内蔵分割が重要です。

**楽しい CLI ライフを。**

| | 実 TTY | GPU アクセラレーション | Kitty graphics | IME | 画面分割 |
|---|:---:|:---:|:---:|:---:|:---:|
| **bcon** | Yes | Yes | Yes | Yes | 内蔵 |
| kitty / alacritty / ghostty | No (X11/Wayland 必須) | Yes | ツールによる | デスクトップ IME | ツールによる |
| tmux / screen | Yes | No | パススルー制約あり | N/A | Yes |

## デモ

### スクリプト & 基本機能

https://github.com/user-attachments/assets/8576c907-1f7b-4582-8eb8-de04a853b604

### 実用例 (yazi, btop, Claude Code など)

https://github.com/user-attachments/assets/ebff498c-25b7-4662-8750-8d6e35661963

[実用例のダイジェストをGIFで見る（約15秒）](https://raw.githubusercontent.com/sanohiro/bcon/main/demo/terminal-trove.gif)

## 機能

### レンダリング
- **GPU レンダリング**で文字をくっきり表示し、滑らかにスクロールできます。
- **True Color**: 24bit フルカラーサポート
- **リガチャ**: フォントリガチャ対応 (リガチャフォントが必要 — [推奨フォント](docs/configuration.ja.md#推奨フォント)参照)
- **絵文字**: カラー絵文字レンダリング (Noto Color Emoji, COLRv1)
- **Powerline**: ピクセル精度の Powerline/Nerd Font グリフ
- **HiDPI スケーリング**: 設定可能な表示倍率 (1.0x - 2.0x)
- **HDR 検出**: EDID から HDR 対応を自動検出

### グラフィックス
- **Sixel グラフィックス**: ターミナル内画像表示
- **[Kitty グラフィックス](docs/kitty-apps.ja.md)** で、ローカルでは共有メモリやファイル、SSH 越しでは直接転送を使って画像を表示できます。
- **[mpv で動画を再生](#mpv-で動画を再生)** できます。ローカルでは共有メモリも利用できます。

### ターミナル
- **スクロールバック**: 設定可能なバッファ (デフォルト: 10,000 行)
- **マウス操作**ではテキストを選択できます。マウス追跡を有効にしたアプリには、サイドボタンと縦・横スクロールも送ります。[マウス操作の詳細](docs/keybinds.ja.md#マウス操作)
- **OSC 52 クリップボード**で、アプリからのコピーと casty での Ctrl+V が設定なしで使えます。
- **ブラケットペースト**: セキュアなペーストモード
- **カラーアンダーライン**: SGR 58/59 対応 — 5 種のスタイル (単線/二重線/波線/点線/破線) + カラー指定
- **同期出力**: Mode 2026 — 高速更新アプリのちらつき防止
- **OSC 4/10/11/12**: パレット、前景色、背景色、カーソル色の動的変更
- **通知**: OSC 9 (iTerm2) / OSC 99 (Kitty) 通知プロトコル — トーストオーバーレイ＋プログレスバー

### 入力
- **キーボード**の配列や Caps Lock などのキーの動作を変更できます。
- **Kitty キーボードプロトコル**: モダンエディタ向けプログレッシブキーボードプロトコル (CSI u)
- **[日本語入力](docs/configuration.ja.md#日本語入力)** に Fcitx5 を使えます。
- **キーリピート**: 設定可能な遅延/レート

### 画面分割 & タブ
- **ペイン分割**の既定キーは、右に分割が `Ctrl+Shift+Enter`、下に分割が `Ctrl+Shift+D` です。
- **ペイン移動**は `Ctrl+Shift+矢印` です。[プリセット別のキー一覧](docs/keybinds.ja.md)
- **ペインリサイズ**: キーボードショートカットで分割比を調整
- **ペインズーム**: アクティブペインをフルスクリーンに拡大/復元
- **タブ**: 複数タブ、タブバー表示
- **自動クローズ**: 終了したペインは自動的に閉じる
- **マウスフォーカス**: クリックでペインフォーカス切替

### UX
- **コピーモード**: Vim ライクなキーボードナビゲーション
- **テキスト検索**: スクロールバック内インクリメンタル検索 (Ctrl+Shift+F)
- **スクリーンショット**: PNG で保存 (PrintScreen または Ctrl+Shift+S)
- **フォント拡大縮小**: 実行時フォントサイズ変更 (Ctrl+Plus/Minus)
- **通知パネル**: 通知履歴の閲覧 (Ctrl+Shift+N)、ミュート切替 (Ctrl+Shift+M)
- **[モニター切替](docs/display-selection.ja.md)** — モニターごとに解像度と向きを指定でき、接続時の自動切替にも対応
- **ビジュアルベル**: ベル文字で画面フラッシュ
- **URL 検出**: Ctrl+クリックで URL をコピー

## ドキュメント

| ドキュメント | 内容 |
|-------------|------|
| **[インストールガイド](docs/installation.ja.md)** | Ubuntu / Debian、Arch Linux、Fedora、openSUSE、ソースビルド |
| **[設定リファレンス](docs/configuration.ja.md)** | 設定ファイル詳細、プリセット、フォント、Nerd Fonts |
| **[ディスプレイ設定](docs/display-selection.ja.md)** | モニター ID、解像度、回転、画面の切替と復旧 |
| **[キーバインド](docs/keybinds.ja.md)** | キーバインド一覧 (Default / Vim / Emacs) + コピーモード |
| **[Kitty Graphics 対応一覧](docs/kitty-compatibility.ja.md)** | 検証バージョン、そのまま使えるアプリ、必要な指定と注意点 |
| **[アプリ別 Kitty Graphics ガイド](docs/kitty-apps.ja.md)** | 画像・動画の表示、エディタの設定、alias、トラブル対処 |

## 動作要件

- DRM/KMS サポートのある Linux (Debian/Ubuntu 推奨)
- OpenGL ES 3.0+ 対応 GPU

## 制限事項

- **マルチシート (DRM リース)**: 非対応。bcon は GPU を排他的に使用します。
- **マルチモニタ**: 現在は1つのモニタにのみ出力。

## bcon でできること

以下はすべて、bcon 上で Kitty Graphics を使って表示した画面です。画像をクリックすると拡大できます。

### bcon で Web を見る

[casty](https://github.com/sanohiro/casty/blob/main/README.ja.md) を使うと、X11 や Wayland を起動せずに、bcon のペインで Web を閲覧できます。ヘッドレス Chrome が JavaScript や CSS を含むページを描画し、bcon が Kitty graphics で表示します。マウスでリンクを開いたり、フォームに入力したりできます。

Node.js と unzip を用意し、一般ユーザーで実行します。初回起動時に Chrome Headless Shell がダウンロードされます。

```sh
npm install -g @sanohiro/casty
casty https://example.com
```

<a href="demo/casty.png"><img src="demo/casty.png" width="400" alt="casty でローカルの bcon デモページを表示"></a>

### terminal-code でコードを編集

[terminal-code](https://terminal-code.com/) は、code-server の編集画面を Kitty Graphics で表示します。
bcon 開発版と terminal-code 0.4.7 で [X サーバーなしで起動する手順](docs/kitty-apps.ja.md#terminal-code) を試せます。Xvfb と xauth があれば、次のコマンドでも起動できます。

```sh
xvfb-run -a tode example.py
```

<a href="demo/terminal-code.png"><img src="demo/terminal-code.png" width="400" alt="bcon 上の terminal-code で Python ファイルを編集"></a>

### Yazi で画像をプレビュー

Yazi 26.9.1 は通常、`yazi ~/Pictures` で Sixel を使います。画面例では、プレビュー欄を広げて Kitty Graphics で表示しています。

```sh
env KITTY_WINDOW_ID=1 yazi ~/Pictures
```

この指定は実験用です。Yazi から起動したアプリにも引き継がれるため、シェル全体には設定しないでください。[端末判定とプレビューの設定](docs/kitty-apps.ja.md#yazi)

<a href="demo/yazi.png"><img src="demo/yazi.png" width="400" alt="Yazi で国際宇宙ステーションから見たオーロラの静止画をプレビュー"></a>

### Chafa で画像を表示

```sh
chafa -f kitty plot.png
```

`-f kitty` で Kitty Graphics を指定します。[ほかのアプリの使い方と alias 例](docs/kitty-apps.ja.md)

<a href="demo/chafa.png"><img src="demo/chafa.png" width="400" alt="Chafa で色分けした立体グラフを表示"></a>

### Fastfetch で好きなロゴを表示

ローカルの PNG 画像をシステム情報の横に表示できます。

```sh
fastfetch --kitty-direct "$PWD/logo.png"
```

<a href="demo/fastfetch.png"><img src="demo/fastfetch.png" width="400" alt="Fastfetch で Debian のシステム情報とカラフルなリングのロゴを表示"></a>

### mpv で動画を再生

systemd のログインコンソールでも bcon の追加設定は不要です。直接転送はローカルでも SSH 先でも使えます。

```bash
mpv --vo=kitty video.mp4
```

同じマシンで一般ユーザーとして再生する場合は、共有メモリで画像を渡すこともできます。

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

mpv 0.40.0 では[共有メモリ名の再利用（英語）](docs/performance.md#who-removes-the-shared-memory-name)でフレームが欠ける場合があります。その場合は直接転送を使ってください。

<a href="demo/mpv.png"><img src="demo/mpv.png" width="400" alt="mpv で国際宇宙ステーションから見たオーロラを再生"></a>

Yazi の静止画と mpv の映像の出典は [NASA · Aurora Australis as seen from ISS](https://svs.gsfc.nasa.gov/31281/) です。

## ライセンス

MIT

## 謝辞

[Geeko Magazine 2026夏号](https://blog.geeko.jp/ftake/3644) に「bcon で端末ベースの Linux デスクトップ」が掲載されました。

インスピレーション:
- [Ghostty](https://github.com/ghostty-org/ghostty)
- [foot](https://codeberg.org/dnkl/foot)
- [yaft](https://github.com/uobikiemukot/yaft)
- [Alacritty](https://github.com/alacritty/alacritty)
