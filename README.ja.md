# bcon

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![CI](https://github.com/sanohiro/bcon/actions/workflows/ci.yml/badge.svg)](https://github.com/sanohiro/bcon/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/sanohiro/bcon)](https://github.com/sanohiro/bcon/releases/latest)

Linux コンソール (TTY) 用 GPU アクセラレーション対応ターミナルエミュレータ — X11/Wayland 不要

**[ドキュメント](docs/)** · **[インストール](docs/installation.md)** · **[設定](docs/configuration.md)** · **[English](README.md)**

- **GPU レンダリング** — DRM/KMS 上の OpenGL ES でシャープ＆スムーズな描画
- **Sixel & Kitty グラフィックス** — ターミナル上で直接画像を表示
- **内蔵ペイン分割 & タブ** — tmux 不要、グラフィックスパススルー問題なし
- **日本語入力** — D-Bus 経由の fcitx5 統合、ベアコンソールで動作

![bcon — Linux TTY 上で Claude Code、yazi（画像プレビュー付き）、vim を分割ペインで表示](demo/screenshot-split-panes.png)

[開発チェックリスト](docs/roadmap.ja.md) · [性能測定](docs/performance.md)

## なぜ bcon？

AI コーディングツール（Claude Code、Codex、Gemini CLI など）の登場により、開発ワークフローは大きく変わりました。VSCode を開く機会は減り、ターミナルで過ごす時間が増えています。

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
- **GPU レンダリング**: DRM/KMS + EGL + GBM 経由の OpenGL ES
- **シャープなテキスト**: ピクセルアライン済みグリフレンダリング
- **True Color**: 24bit フルカラーサポート
- **リガチャ**: フォントリガチャ対応 (リガチャフォントが必要 — [推奨フォント](docs/configuration.md#recommended-fonts)参照)
- **絵文字**: カラー絵文字レンダリング (Noto Color Emoji, COLRv1)
- **Powerline**: ピクセル精度の Powerline/Nerd Font グリフ
- **HiDPI スケーリング**: 設定可能な表示倍率 (1.0x - 2.0x)
- **HDR 検出**: EDID から HDR 対応を自動検出

### グラフィックス
- **Sixel グラフィックス**: ターミナル内画像表示
- **Kitty グラフィックスプロトコル**で、ログインコンソールではローカルファイル経由、SSH 越しでは直接転送で画像を表示できます。[画像転送の設定](docs/configuration.ja.md#クリップボードと画像転送の権限)
- **[mpv で動画を再生](#mpv-で動画を再生)** できます。ローカルでは共有メモリも利用できます。

### ターミナル
- **スクロールバック**: 設定可能なバッファ (デフォルト: 10,000 行)
- **マウス操作**ではテキストを選択できます。マウス追跡を有効にしたアプリには、サイドボタンと縦・横スクロールも送ります。[マウス操作の詳細](docs/keybinds.ja.md#マウス操作)
- **OSC 52 クリップボード**: アプリからテキストをコピーできます。内容の読み取りは `security.allow_clipboard_read = true` で有効になります。
- **ブラケットペースト**: セキュアなペーストモード
- **カラーアンダーライン**: SGR 58/59 対応 — 5 種のスタイル (単線/二重線/波線/点線/破線) + カラー指定
- **同期出力**: Mode 2026 — 高速更新アプリのちらつき防止
- **大量のファイルを一括表示**するには [scripts/bdir](scripts/bdir) を使えます。`scripts/bdir -1` は GNU ls の出力をまとめて画面を更新します。先頭のファイルもスクロール履歴から確認できます。
- **OSC 4/10/11/12**: パレット、前景色、背景色、カーソル色の動的変更
- **通知**: OSC 9 (iTerm2) / OSC 99 (Kitty) 通知プロトコル — トーストオーバーレイ＋プログレスバー

### 入力
- **キーボード**: evdev + xkbcommon による完全キーボードサポート
- **Kitty キーボードプロトコル**: モダンエディタ向けプログレッシブキーボードプロトコル (CSI u)
- **日本語入力**: D-Bus 経由の fcitx5 統合
- **IME 自動無効化**: vim/emacs などで自動的に IME を無効化
- **キーリピート**: 設定可能な遅延/レート

### 画面分割 & タブ
- **ペイン分割**: 二分木レイアウトによる水平・垂直分割
- **ペインナビゲーション**: 矢印キーまたは hjkl (vim プリセット) でフォーカス移動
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
- **モニターホットプラグ**: モニター接続/切断を自動検知・切替
- **外部モニター優先**: HDMI/DP 接続時に自動切り替え (ラップトップ向け)
- **ビジュアルベル**: ベル文字で画面フラッシュ
- **URL 検出**: Ctrl+クリックで URL をコピー

## クイックスタート

[インストールガイド](docs/installation.ja.md) で Ubuntu/Debian・Arch Linux・Fedora・openSUSE の手順を選べます。ログイン時の自動起動、カラー絵文字、Nerd Font、CJK フォント、日本語入力の設定も掲載しています。

<details>
<summary><strong>Ubuntu / Debian</strong></summary>

```bash
curl -fsSL https://sanohiro.github.io/bcon/install.sh | sudo sh
sudo apt install bcon fonts-noto-color-emoji
bcon --init-config=user
bcon
```

</details>

## bcon で Web を見る

[casty](https://github.com/sanohiro/casty/blob/main/README.ja.md) を使うと、X11 や Wayland を起動せずに、bcon のペインで Web を閲覧できます。ヘッドレス Chrome が JavaScript や CSS を含むページを描画し、bcon が Kitty graphics で表示します。マウスでリンクを開いたり、フォームに入力したりできます。

Node.js と unzip を用意し、一般ユーザーで実行します。初回起動時に Chrome Headless Shell がダウンロードされます。

```sh
npm install -g @sanohiro/casty
casty https://example.com
```

## mpv で動画を再生

**ローカルで再生性能を重視するなら、Kitty グラフィックスと共有メモリの併用がおすすめです。** 映像データが PTY を通らないため、[初回の QEMU での再生比較](docs/performance.md#shared-memory-with-stock-mpv)では最も多くのフレームを表示できました。ただし、mpv 0.40.0 では[共有メモリ名の再利用](docs/performance.md#who-removes-the-shared-memory-name)により、30 fps でもフレームが欠けることがあります。

mpv は bcon と同じマシンで実行します。ログインコンソールでは `/etc/bcon/config.toml`、
一般ユーザーで起動した場合は `~/.config/bcon/config.toml` の `[security]` に
`allow_kitty_remote = true` を設定します。端末出力からログインユーザーの共有メモリの
読み取りと削除を要求できます。一般ユーザーで bcon を起動した場合は、ほかのローカルファイルの
読み取りも許可するため、[信頼できる環境](docs/configuration.ja.md#クリップボードと画像転送の権限)でのみ有効にしてください。

```bash
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

よく動画を見る場合は、次のエイリアスを `~/.bashrc` または `~/.zshrc` に追加しておくと便利です。
新しいシェルで `mpv-bcon video.mp4` と入力すれば、普段の `mpv` の動作を変えずに共有メモリで再生できます。

```bash
alias mpv-bcon='mpv --vo=kitty --vo-kitty-use-shm=yes'
```

**追加設定なしで再生する場合**は、Kitty の直接転送を使えます。共有メモリもエイリアスも不要です。
上の手順で有効にした systemd サービスや SSH 接続先でも使えます。共有メモリでフレームが欠ける場合もこちらを試してください。

```bash
mpv --vo=kitty video.mp4
```

## ドキュメント

| ドキュメント | 内容 |
|-------------|------|
| **[インストールガイド](docs/installation.ja.md)** | apt、日本語環境、ログインセッション、ソースビルド、rootless |
| **[設定リファレンス](docs/configuration.ja.md)** | 設定ファイル詳細、プリセット、フォント、Nerd Fonts |
| **[キーバインド](docs/keybinds.ja.md)** | キーバインド一覧 (Default / Vim / Emacs) + コピーモード |

## 動作要件

- DRM/KMS サポートのある Linux (Debian/Ubuntu 推奨)
- OpenGL ES 3.0+ 対応 GPU

## 制限事項

- **マルチシート (DRM リース)**: 非対応。bcon は GPU を排他的に使用します。
- **マルチモニタ**: 現在は1つのモニタにのみ出力。

## ライセンス

MIT

## 謝辞

[Geeko Magazine 2026夏号](https://blog.geeko.jp/ftake/3644) に「bcon で端末ベースの Linux デスクトップ」が掲載されました。

インスピレーション:
- [Ghostty](https://github.com/ghostty-org/ghostty)
- [foot](https://codeberg.org/dnkl/foot)
- [yaft](https://github.com/uobikiemukot/yaft)
- [Alacritty](https://github.com/alacritty/alacritty)
