# Tabby と bcon の比較

2026-12-19 ・ [測定試料とアプリ別の結果](tabby-terminal-measurements.json) ・ [244 項目の端末応答](tabby-terminal-vt.json) ・ [設定方法](configuration.ja.md#貼り付けとスクロールの設定)

[Tabby 1.0.238 の Linux x64 版](https://github.com/Eugeny/tabby/releases/tag/v1.0.238) と同じコミットの実装を調査し、端末エンジンまで [xterm.js 5.5.0](https://github.com/xtermjs/xterm.js/tree/9ba6c00a195c95fcf8292a2b9084d91450e5daae) で追った。bcon は d678874 を基にした実装途中の release ビルド。機能試験と時間測定を分けた。以下は同じ操作に対する各端末の結果で、今回の変更の前後差は測っていない。

## 採用した操作と既定値

| Tabby で参考になった点 | bcon での扱い |
|---|---|
| [検索パネル](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/components/searchPanel.component.ts) の単語照合、検索条件の保持 | 検索中の Ctrl+W で Whole word を切り替え、履歴にも記録。正規表現と併用できる。論理行で照合し、折り返しを境界としない。英数字や下線、隣接した漢字も単語文字として扱う。日本語の形態素解析は行わない。Tabby の 250 ms の待ち時間は導入しない。 |
| [貼り付け](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/api/baseTerminalTab.component.ts#L545) の改行置換、確認 | 個別に使える `paste_single_line` と `terminal.confirm_multiline_paste` を追加。Tabby は代替画面かどうかで確認を分ける。bcon ではアプリが bracketed paste を有効にしているかで分ける。既定で確認はオフ。 |
| [入力追従と中クリック](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/config.ts) の切替 | `terminal.scroll_on_input` と `mouse.paste_on_middle_click` を追加。既定はともにオン。アプリへのマウス報告は維持する。 |
| [作業ディレクトリの取得](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-local/src/session.ts#L231) と [OSC 処理](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/middleware/oscProcessing.ts#L66) | `copy_path` はシェルのディレクトリを優先。取得できない場合は OSC 7 と OSC 1337 CurrentDir の最後の報告を使う。後者は URI デコードせず、等号・セミコロンを保持。制御文字、非 UTF-8、4,096 バイト超を除外し、RIS で消去。受信で再描画しない。新規ペインの起動先にも使わない。 |
| [タブ履歴](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-core/src/services/app.service.ts#L245) | `toggle_last_tab` は直前のタブと往復。クリック、キー、スワイプ、通知からの移動を一元化。閉じたタブの番号が別のタブを指さないよう更新。移動先が変わらない場合は全画面を汚さない。 |

新規の3アクションは全プリセットで未割り当て。検索外の Ctrl+W は維持する。貼り付けの確認は同じペイン、同じ内容、同じ前景プロセスグループの照会結果で5秒間だけ有効。キーの自動反復で確定しない。検索欄はローカル編集として処理する。通常のキーボード貼り付けでは、履歴位置や確認表示など画面に変化がある場合に再描画を要求する。

## PTY から表示まで

| 経路 | Tabby / xterm.js で確認したこと | bcon での判断 |
|---|---|---|
| PTY と IPC | [PTYDataQueue](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/app/lib/pty.ts) は 100 KiB 単位で送り、未確認量がその5倍を超えると読み取りを止める。[UTF8Splitter](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/app/lib/utfSplitter.ts) が分割された文字を保持する。[初期出力](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/session.ts) は 8 MiB を目安に古いチャンクから捨てる。 | 直接 PTY を読む bcon はフォーカス優先で 4 KiB ごとに処理し、他ペインにも順番を回す。約 1 ms で入力に戻る設計を維持。画像デコード単体の上限を意味しない。初期出力の破棄は採用しない。 |
| 書き込み制御 | [FlowControl](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/xtermFrontend.ts#L56) は JS 文字列の長さが累計 128 × 1024 を超えるごとに完了通知を要求。未完了が10超で待ち、5未満で再開。[WriteBuffer](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/src/common/input/WriteBuffer.ts) の処理区切りは 12 ms。 | JS の文字数、PTY のバイト数、画面表示の完了は別々の指標。IPC 向けの閾値を移植しない。 |
| リサイズ | [フロントエンド](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/xtermFrontend.ts#L286) で最下部追従を記録し、描画フレームに合わせて fit を間引く。[PTY への通知](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/api/baseTerminalTab.component.ts#L768) も 100 ms 単位。 | bcon の分割やモード切替はセル数が変わるときに反映。固定の遅延を追加せず、入力時の追従だけ独立して設定可能にした。 |
| グリフと背景 | [WebGL](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/addons/addon-webgl/src/WebglRenderer.ts#L325) は行範囲を受けてモデルを更新し、アトラス再構築時に全体を更新。[GlyphRenderer](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/addons/addon-webgl/src/GlyphRenderer.ts) と矩形を分離。[Canvas](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/addons/addon-canvas/src/CanvasRenderer.ts) はレイヤー別に描画。 | bcon の行単位の変更追跡、保持した描画面、スクロール再利用を維持。モデルの更新範囲だけから GPU 負荷は推定できない。今回の差から SIMD 追加や描画基盤の変更を正当化できない。 |
| GPU 復帰 | [WebGL 判定](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/webglSupport.ts) と [復旧処理](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/xtermFrontend.ts#L825) を分離。フォーカス復帰時に再試行し、復旧回数に上限がある。 | DRM マスター再取得と WebGL コンテキスト喪失は別の事象。実 GPU で喪失・再作成を再現するまで、DOM への切替を前提にした復旧方式は保留。 |
| VT と文字幅 | [InputHandler](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/src/common/InputHandler.ts) が CSI・OSC を処理し、Tabby も一部の OSC を中継時に扱う。[Unicode 11](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/xtermFrontend.ts#L209) を選択。 | bcon は既存のパーサーに CurrentDir を統合。文字幅と端末応答は下記の観測値を踏まえ現状維持。 |

## 観測値

QEMU/KVM、1024 × 768、10 × 20 px セル、bcon は直接 DRM で 100 × 37、Tabby は Weston 上で下部タブバー付き 98 × 35。描画環境は llvmpipe。Tabby はこの環境で既定の WebGL を使えず、`frontend: xterm` で Canvas を指定した。フォントサイズ 16.61、行間 0.5、最小コントラスト比 1 で比較用の文字認識に合わせた。起動の目印を検出後、Tabby にフォーカスを与えた。Electron の子プロセスを含まないメモリ値は比較から除外した。

| 操作 | bcon | Tabby |
|---|---:|---:|
| 初回マーカー表示、各1回 | 478 ms | 3,216 ms |
| 単独キー、中央値 / p95 | 12.23 / 13.51 ms | 24.43 / 33.93 ms |
| 出力中のキー、中央値 / p95 | 13.27 / 19.38 ms | 43.95 / 55.84 ms |
| 出力中のクリック、中央値 / p95 | 13.20 / 14.35 ms | 39.14 / 56.97 ms |
| 二本指 0.4 mm/試料、中央値 / p95 | 61.13 / 61.41 ms | 56.63 / 62.26 ms |
| 二本指 1.2 mm/試料、中央値 / p95 | 24.60 / 24.94 ms | 32.75 / 39.42 ms |
| 1万ファイルのバッファ付き表示、中央値 | 28.69 ms | 71.98 ms |
| 途中状態を観測した回数 | 2/11 | 11/11 |
| 定速スクロールの観測数、最終時刻 | 120/120、2,012 ms | 120/120、2,047 ms |

キーとクリックは各100回、QMP 送信から画面の色変化をキャプチャで検出するまで。出力負荷は約 3,750 行/秒。二本指は uinput による合成入力で、各強度20回、最初の正方向の PTY 報告まで。取りこぼしと逆方向は両者とも0。小さい動きの報告総数は bcon 60、Tabby 259、大きい動きでは 240 と 292。小さい動きの中央値だけを基準に感度を上げるとアプリでの移動量も変わる。二本指は他の回帰試験と一部並行した補足測定で、数 ms の差を重視しない。物理入力から実機モニターまでの遅延やハードウェア WebGL の優劣は未測定。

### 大量出力と同期更新

別の `--bench` 実行では、両者を1台ずつ起動して14種類の検査を通した。全試料は測定 JSON の `bench` に収録した。応答は1万行の後のカーソル位置問い合わせまで、表示はキー送信から1万行の後のマーカーを観測するまで。両者は独立した試験であり、差を描画時間とは解釈できない。

| 1万行の内容 | bcon 応答 / 表示 (ms) | Tabby 応答 / 表示 (ms) |
|---|---:|---:|
| 基本テキスト | 2.76 / 17.93 | 75.25 / 104.60 |
| ANSI 装飾 | 3.55 / 未測定 | 87.60 / 未測定 |
| 日本語 | 3.31 / 19.81 | 98.79 / 123.59 |
| 絵文字 | 3.69 / 23.77 | 93.17 / 125.56 |

Tabby でも日本語と絵文字を目視できたが、後続の Rust の位置やハートの色・幅が異なり、両ケースは表示検査で不一致だった。出力量が同じでも、同一のピクセルを生成した比較にはならない。

1万ファイルの通常の ls では両者とも11回全てで途中の画面を観測した。DEC 2026 で囲むと bcon は0回、Tabby は11回。bcon の表示中央値は 52.85 ms から 56.62 ms になった。途中表示を抑えたいアプリには既存の同期更新が有効で、端末側で常時待ち時間を入れる根拠は得られなかった。出力中のキー入力中央値はこの回も bcon 13.99 ms、Tabby 44.92 ms だった。

## 端末応答とアプリ

サイズと版番号を除く244項目で、86項目が一致し158項目に差があった。画面端の座標、非対応の問い合わせへの無応答、キーの取り込みも差に含む。合否ではない。`foot/` は以前から共用している追加検査の名前。

- 👩‍💻 を第1列に出した後のカーソルは bcon 第3列、Tabby 第5列。👨‍👩‍👧‍👦 では第3列と第9列。bcon の書記素単位の幅を維持した。
- Kitty キーボード問い合わせは bcon が CSI ? 0 u、Tabby は応答なし。Ctrl+Shift+A も Tabby では PTY に届かなかった。bcon は未設定時のアプリへの転送を維持した。
- DEC 2026 の初期照会は bcon がリセット状態、Tabby は未認識。逆に 66 は Tabby がリセット状態、bcon は未認識。実際のテンキー送出に対応しないモードを広告しない。
- 代替画面でマウス通知がない場合、1007 オフのホイール上は bcon で入力なし、Tabby は上矢印6回。オンでは1回と6回。アプリによる明示的な有効化を尊重する。

共通の機能検査33件で bcon は33件、Tabby は22件が既存の期待値と一致した。tmux、Neovim、Emacs、Doom、Sixel、Zellij は両方一致。Zellij は暗い分割線での誤判定を修正し、左右のプロンプトで再確認した。Tabby で差が残ったのは keys、geometry、kitty、rg、ucs、lazyvim、yazi、video、mpv、casty、ime。例えば rg の結果行自体は画面に見えており、色や字形、検査位置の違いも含む。IME の入力結果は bcon が「日本語」、Tabby は「nihongo」。この Wayland 起動設定での観測に限定する。

## 再現

[自動検査の準備](../tests/automation/README.md) 後、測定は他の負荷を止めて順に行う。比較用イメージの作成時に配布物の SHA-256 を確認する。Tabby は明示指定時のみ起動する。

```sh
tests/automation/qemu/compare --term tabby bcon --functional --jobs 2
tests/automation/qemu/compare --term tabby bcon --only latency typing click scroll buffered
tests/automation/qemu/compare --term bcon tabby --bench
tests/automation/qemu/compare --term tabby bcon --only touchpad
python3 tests/automation/qemu/vt_audit.py --reference tabby
tests/automation/qemu/test --only word-search path-paste paste-confirm
```
