# WezTerm、iTerm2、VTE のソース調査

2026-12-19。bcon `3293ae3` を基準に [6 端末の調査](terminal-review.ja.md) を補完した。対象は WezTerm `e832d45`、iTerm2 `c60cd01`、GNOME VTE `5b91fc0`。以下のリンクは調査したリビジョンに固定した。再現と変更後の画面検査は bcon で行った。

## 1. WezTerm

### 書記素が占める範囲と画像

[印字処理](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/term/src/terminalstate/performer.rs#L135) は書記素ごとに表示幅を決め、その幅に基づいて挿入とセルの更新を行う。[画像配置](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/term/src/terminalstate/image.rs#L65) は表示領域をセル単位に分解する。Kitty では画像を追加し、Sixel ではセルの画像を置き換える。[セル側の処理](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/wezterm-cell/src/lib.rs#L371) も分かれている。

bcon は画像をセルと分離し、元画像のどの画素をどこに表示するかを記録する。この設計で、テキストと画像の更新範囲が異なる場合を調べた。特に U+2764（❤）を表示した後、別の PTY 読み取りで U+FE0F が届くと、既に表示済みの文字が2セル幅の ❤️ になる。

- **Sixel**。30 × 20 画素の画像を10 × 20 画素のセルで覆うテストでは、幅変更後も画像の x=10 以降が残った。修正後は x=20 以降の10画素だけ残る。通常行、セルの展開後、右端から次行に移る場合を検査。元画像を再デコードせず、既存の配置の切り出し処理を使った。
- **挿入モード**。行頭の「界abc」の前に ❤️ を挿入すると、以前は追加の1列を確保せず「界」を消していた。幅が増えた時点で1列挿入し、右端から折り返して移動した場合は移動先で2列確保する。出力順が変わっても後続の全角文字と半角文字が残る。

### 描画、履歴、ペイン

[HarfBuzz とフォント切替](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/wezterm-font/src/shaper/harfbuzz.rs#L205)、[行とクラスタの整形結果](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/wezterm-gui/src/termwindow/render/screen_line.rs#L740)、[アトラス再構築時のキャッシュ消去](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/wezterm-gui/src/termwindow/render/paint.rs#L97)、[画像キャッシュ](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/wezterm-gui/src/glyphcache.rs#L899) を確認した。bcon も [行・区間の整形](../src/font/shaper.rs) と [グリフの転送](../src/font/lcd_atlas.rs) を分けている。今回再現した問題は字形の生成前に起きていた。フォント、アトラス容量、SIMD の処理は変えていない。

[ペインの論理行](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/mux/src/pane.rs)、[分割の削除とズーム解除](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/mux/src/tab.rs#L1604)、[タブ削除後のフォーカス](https://github.com/wezterm/wezterm/blob/e832d45d26b047f17f607a567294bc98e1cbcf2e/mux/src/window.rs#L138) は履歴や操作対象の寿命を確認する手掛かりになる。bcon の [タブ管理](../src/pane/tab.rs) は閉じたペインのズームを解除し、非アクティブなタブを閉じたときは番号を補正する。別プロセスのマルチプレクサや外部ウィンドウの管理は今回の対象に加えなかった。

## 2. iTerm2

### 履歴の目印

[OSC 1337 の振り分け](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/VT100/VT100Terminal.m#L4549)、[位置保存の種類](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/VT100Screen/VT100ScreenMutableState+TerminalDelegate.m#L2103)、[行とマークの関連付け](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/VT100Screen/VT100ScreenMutableState.m#L3663) を確認した。iTerm2 はカーソル行の保存と画面全体のスクロール位置の保存を区別する。

bcon は `OSC 1337;SetMark`、空の値、`SetMark=saveCursorLine` でカーソル行に目印を付ける。受信した時点では画面更新を要求しない。履歴に入った後、[既存の操作](configuration.ja.md#履歴に目印を付ける) で移動できる。OSC 133 のプロンプトとは独立して保持するため、目印でコマンドの出力範囲が変わらない。折り返した行の途中に付けた目印は、リサイズ前の行頭のセル位置から移動先を求める。同じ行に重なる目印は1つになる。履歴の消去と行の再利用で消える。

代替画面のマークと `SetMark=saveScrollPosition` は扱わない。後者の画面位置を正確に復元するには、保存時の表示領域やリサイズも扱う必要がある。端末出力でフォーカスやプロファイルを変更する機能も追加していない。

### 描画と分割操作

[Metal の描画待ちと描画先の取得](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/MetalRenderer/iTermMetalDriver.m#L1138)、[グリフサイズとテクスチャページ](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/MetalRenderer/Renderers/iTermTextRenderer.mm#L249)、[インライン画像](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/InlineImages/VT100InlineImageHelper.m#L52)、[分割境界の選択](https://github.com/gnachman/iTerm2/blob/c60cd016feb1ad1a676f6fa9305d8440358e6920/sources/TerminalView/PTYSplitView.m#L149) を確認した。bcon では DRM の画面切替待ち、保持した描画面、ペインの座標判定を使う。Metal 固有の描画先取得や AppKit の分割処理は移植していない。OSC 1337 のファイル転送と画像表示にも対応範囲を広げていない。

## 3. GNOME VTE

### 制御命令

- [CTC](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vteseq.cc#L2810) の水平タブ設定を追加した。`CSI W` または `CSI 0 W` で現在列に設定、`CSI 2 W` で現在列の設定を解除、`CSI 4 W` と `CSI 5 W` で水平タブを消去する。行方向のタブは対象外。
- [DECST8C](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vteseq.cc#L6034) の `CSI ? 5 W` で初期状態と同じ9列目、17列目、25列目……に戻す。設定だけでカーソルは動かず、再描画もしない。[前後移動](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vteseq.cc#L1406) も確認し、bcon では画面端に到達した時点で反復を打ち切る。最大 65,535 回の指定で両端を検査した。
- [REP](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vteseq.cc#L8273) が直前の印字文字の有無を区別する点を確認。bcon では初期値が空白だったため、起動時や RIS 直後に `CSI 3 b` だけでカーソルが3列進んだ。未印字状態を区別し、画面も更新しないようにした。実際に印字した空白は引き続き反復できる。

### Unicode、画像、履歴管理

[表示範囲外の段落も取り込む RingView](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/ringview.cc#L197)、[双方向テキスト処理](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/bidi.cc#L333)、[行と周囲の再描画](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vte.cc#L422) を確認。双方向テキストを全面的に導入する場合は、カーソル・範囲選択・コピー・検索・リンクのヒット判定を含めて論理位置と表示位置を対応付ける必要がある。描画順だけを変更すると操作対象がずれるため保留した。

[履歴行の退避](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/ring.cc#L412)、[リフロー](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/ring.cc#L1386)、[画像の再配置](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/ring.cc#L291)、[Sixel 受信](https://github.com/GNOME/vte/blob/5b91fc06c3a8f9b729619cbc2e12d3c41f78b6f2/src/vte.cc#L4485) を比較した。VTE は端末ウィジェットで、ウィンドウやタブの方針はホストアプリが担う。bcon はメモリ上の履歴行を再配置し、今回のマークも同じ寿命で管理する。履歴の永続化や描画基盤の入れ替えは行っていない。

## 再現

[自動検査の準備](../tests/automation/README.md) 後に実行する。

```sh
cargo test --locked
tests/automation/qemu/test
tests/automation/qemu/test --only wide-cursor sixel history
```

`wide-cursor` は「❤️界after」の後続文字の列と、タブ位置を初期化した後の文字列の列を検査する。`sixel` は最初の画面を取得してから VS16 を送り、赤い帯の残る位置を検査する。`history` は12,000行の出力から行ラベル 11920 のマークに移動し、最新表示に戻す。いずれも bcon のゲスト画面で確認した。Rust テストは 466 件と統合テスト 1 件が成功し、20 件は既定で実行対象外。QEMU の標準 60 件が成功し、画面判定を追加した上記3件も再実行して通過した。Unicode 18.0.0 の幅検査は 1,529 件で差がなかった。3端末の実機速度、macOS の Metal、物理ディスプレイの画質は比較していない。
