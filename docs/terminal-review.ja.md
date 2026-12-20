# 6 端末のソース再調査と bcon の変更

2026-12-19。基準は bcon `ccb824f`。前回調査時の各リビジョンを固定し、その後の bcon で未解決の差を点検した。本文の外部リンクは確認したコードを指す。前回の測定値は各端末の詳細資料に残した。今回は表示の一致、PTY の状態、変更のないときの描画要求を検証した。既存の速度測定から今回の変更による高速化は推定しない。

| 操作 | 再現した問題 | 修正した範囲 |
|---|---|---|
| Sixel の途中で文字を挿入・削除 | 文字だけが移動し画像が残る | 編集する1行の表示位置と参照する画素範囲 |
| 全角の片側に上書き、挿入、削除 | 空いた隣のセルが既定色に戻る | 消去時の背景色を統一 |
| Kitty アニメーションのフレーム削除 | 指定に関係なく先頭以外が全部消える | フレーム番号、表示位置、時間、メモリ計上、再描画 |
| 旧形式の同期出力 | 開始・終了を無視して途中の状態を表示し得る | DCS の境界認識と既存の同期処理への接続 |
| 複数行貼り付けの確認中に内容が変化 | 一行に変わると再確認を通らず送信する | 確認待ちの間は内容・前景プロセスグループ・送信モードを再照合 |

## 1. Windows Terminal

[前回の全体調査](windows-terminal.ja.md) ・ [VT の比較](windows-terminal-vt.ja.md)

- **文字と GPU**。[行単位のフォント選択と整形](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L820) はフォントが変わる位置で区切り、DirectWrite から字形と配置を得る。[更新矩形](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L240) には以前のインクの上下端も含める。[D3D 側](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L812) はアトラスを消すときに対応するキャッシュも消す。bcon は文字の前に背景を描き、部分更新で上下の隣接行を保護している。履歴と通常行で共有する [整形結果](../src/font/shaper.rs) や [LCD アトラス](../src/font/lcd_atlas.rs) の寿命を短くする理由は見つからなかった。
- **画像と VT**。[印字可能な区間の処理](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/parser/stateMachine.cpp#L1983) から、文字の移動を伴う [横スクロール処理](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/adapter/adaptDispatch.cpp#L620) と [画像断片のコピー](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/ImageSlice.cpp#L99) を追った。bcon で ECH と EL は画像を消去できていたが、ICH と DCH ではセルだけが回転していた。
- **採用**。[Grid::splice_sixel_row](../src/terminal/grid.rs) は上・下・左を維持し、右を移動する。編集行の移動元と移動先を分け、右端ではみ出す部分を切る。元画像の一部しかない最終セルも画素単位で切り出す。GPU 上の同じ画像を使い、重なり順と既存の配置数上限を維持する。挿入モードからの印字も対象。画面固定 Sixel と Kitty 配置は対象外。
- **ペイン**。[隣接探索](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/Pane.cpp#L347) と [交換](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/Pane.cpp#L589) を照合した。bcon はツリー上の葉だけを交換し、PTY、選択、入力状態はペイン ID に残す。交換時に端末オブジェクトを再生成する必要はない。

## 2. Alacritty

[前回の全体調査](alacritty.ja.md) ・ [端末の記録を使った検証](alacritty-probes.ja.md)

- **文字と描画範囲**。[欠字を共有するキャッシュ](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/glyph_cache.rs#L200)、[アトラスへの追加](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/atlas.rs#L251)、[重なる矩形の統合](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/damage.rs#L280) を確認。bcon でも欠字は代替グリフを共有し、アトラスの拡張時以外は変更部分を転送する。画像が挟まった非連続行まで描き直す矩形統合は保留した。
- **入力と管理**。[PTY の読み出し](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L104) は読み取り領域とロックを手放す処理量を別に設定する。[隠れたウィンドウ](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/window_context.rs#L369) は描画を抑える。bcon は [前景優先と巡回](../src/pane/tab.rs) で 4 KiB ごとに処理し、約 1 ms で入力に戻る。非表示のペインも読み進める。1 MiB の読み取り領域を全 PTY に固定確保する変更は見送った。
- **色**。[ICH](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L1187) と [DCH](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L1538) が空けたセルに現在の背景色を使う点から、bcon の通常の空白と全角の境界処理を比較した。青地の「a界b字」で「界」の先頭だけを削除すると、左へ移った後半セルが既定色になった。次の Ghostty の処理も照合して修正した。

## 3. Ghostty

[前回の全体調査](ghostty.ja.md) ・ [内部処理](ghostty-internals.ja.md)

- **採用**。[全角の境界処理](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L4104) は挿入位置の後半セルと、右端で切られる文字を処理する。[clearCells](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Screen.zig#L1924) では空白の生成を共通化している。bcon も全角を分断する上書き、ICH、DCH で既存の `blank_cell` を使う。背景だけを引き継ぎ、元の文字、リンク、下線は残さない。通常の消去と選択消去の区別は維持する。
- **整形と GPU**。[HarfBuzz 整形](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/font/shaper/harfbuzz.zig#L128)、[白黒とカラーの更新世代](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/renderer/generic.zig#L1891)、[アトラスの同期](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/renderer/generic.zig#L3677) を確認。bcon はマスクと絵文字を別々に管理し、通常のグリフ追加では矩形単位で転送できる。毎回の全面転送への変更は不要。
- **管理**。[分割・除去・均等化](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/datastruct/split_tree.zig#L522) と [GTK のタブ](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/apprt/gtk/class/tab.zig#L39) を確認。操作対象と現在のフォーカスが異なり得る点は、bcon のペインごとの入力先と確認待ちの処理にも関係する。既定キーは増やしていない。[画像管理のフレーム削除](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/kitty/graphics_storage.zig#L1688) は次の Kitty との相互確認に使った。

## 4. Kitty

[前回の全体調査](kitty-terminal.ja.md) ・ [画像プロトコル対応表](kitty-graphics-status.ja.md)

- **VT と画像**。[APC を含む状態機械](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/vt-parser.c#L206)、[削除の振り分け](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/graphics.c#L3343)、[フレーム削除本体](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/graphics.c#L2578) を確認。Kitty は参照元フレームを消す前に依存する画像を保持する。bcon の [画像レジストリ](../src/terminal/mod.rs) は合成済みの RGBA を各フレームに保存するため再合成が要らない。
- **採用**。`a=d,d=f` と `a=d,d=F` は `i` または `I` で対象を決め、`r` の1枚だけを削除する。未指定・0 は先頭、範囲を超える番号は末尾。先頭を消したときは次のキャンバスと表示時間を昇格する。手前のフレームを削除しても表示中の内容は維持する。最後の1枚は小文字で保持、大文字で配置と画像を解放する。削除した容量を計上から引き、表示中の絵が変わるときだけ [画像更新](../src/gpu/image_renderer.rs) に伝える。
- **テキストとタブ**。[字形のキャッシュキー](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/fonts.c#L468) は合字内の位置やセル数を含む。[GPU データの更新条件](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/shaders.c#L1379) はスクロールや選択変更も見る。bcon のカーソル・選択境界での整形分割を維持した。[ウィンドウの除去](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/window_list.py#L1068) はグループの履歴も扱う。bcon はペインを閉じたとき同じ分割の残った側を優先する。動作の変更を求める再現例はなかった。

## 5. foot

[前回の全体調査](foot-terminal.ja.md) ・ [内部処理](foot-terminal-internals.ja.md)

- **文字と画像**。[書記素のラスタライズ](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L949)、[右から左への行描画](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L1208)、[不透明画像下のセル](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L1636)、[Sixel の矩形差分](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/sixel.c#L661) を確認。bcon は背景を先に描くため、同じ順序で1セルずつ描き直す必要はない。透明部分や負の z 順の画像では下の文字も必要。全画像を対象にした文字描画省略は見送った。
- **同期描画**。[DCS の処理](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/dcs.c#L484) は旧形式の開始・終了を文字列の終了時に適用する。[タイムアウト](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L612) も備える。bcon は DEC 2026 を扱えたが、旧形式では同期状態に入らなかった。
- **採用**。空の `DCS = 1 s ST` と `DCS = 2 s ST` を既存の DEC 2026 と同じ状態に接続した。ST は ESC とバックスラッシュの組、または 0x9C。途中の CAN、SUB、別の ESC、余分なデータでは切り替えない。開始だけで止まっても既存の 500 ms の期限が働く。空の同期区間は画面更新を要求しない。

## 6. Tabby と xterm.js

[前回の全体調査と測定](tabby-terminal.ja.md)

- **表示**。[フォント・サイズ・スクロール追従](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/frontends/xtermFrontend.ts#L284)、[再描画の集約](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/src/browser/services/RenderService.ts#L135)、[WebGL の行更新](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/addons/addon-webgl/src/WebglRenderer.ts#L325)、[画像の追い出し](https://github.com/xtermjs/xterm.js/blob/9ba6c00a195c95fcf8292a2b9084d91450e5daae/addons/addon-image/src/ImageStorage.ts#L240) を追った。bcon には保持した描画面、非表示アニメーションの停止、画像と GPU テクスチャの個別の容量管理がある。ブラウザー向けの待ち時間は追加していない。
- **タブと入力**。[タブ履歴](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-core/src/services/app.service.ts#L173) は閉じた対象を履歴から除き、巡回と確定を分ける。bcon は直前のタブだけを記録し、閉じた対象の番号は別タブに引き継がない。[貼り付け](https://github.com/Eugeny/tabby/blob/54869e108aaa336fdd01bc4de5b160fd8feccf7b/tabby-terminal/src/api/baseTerminalTab.component.ts#L545) では確認対象を読み込んでからユーザーの判断を待つ。bcon は2回目の操作でもクリップボードを読むため、送信直前の再照合が必要になる。
- **採用**。初回に複数行の確認が出た後で内容が一行に変わった場合や、アプリが bracketed paste を切り替えた場合にもそのまま送らない。前景プロセスグループの照会結果も含めて変化を検出し、再確認する。本文を通知に表示しない。確認設定は既定でオフ。

## 検証と限界

5件とも修正前の Rust テストで意図した差を確認し、同じ条件で修正後を検証した。Alacritty と Ghostty の全角処理は1件として数えた。Rust は 460 件と統合テスト 1 件が成功し、20 件は既定で実行対象外。QEMU では標準 60 件と追加の貼り付け確認が成功した。画像検査には次を追加した。

| ケース | 画面の判定 |
|---|---|
| `sixel` | 赤・緑・青の順から2列目に空白を挿入して赤・黒・緑・青、同じ位置から2文字削除して赤・青・黒・黒 |
| `wide-cursor` | 全角の途中に空白を挿入した3セルと先頭を削除した1セルが指定の青で埋まる。カーソル移動後も維持 |
| `kitty` | 赤の一部を緑で更新し、緑と青のフレームを追加。中間と先頭を削除した後、60 × 40 画素すべてが青 |

```sh
cargo test --locked
tests/automation/qemu/test
tests/automation/qemu/test --only wide-cursor sixel kitty paste-confirm
```

[自動試験の準備](../tests/automation/README.md)。QEMU での表示検証は bcon が対象。実機での色の見え方、物理 GPU の転送時間、6端末間の速度順位は今回の試験の対象外。新規の SIMD 分岐やフォント設定は増やしていない。
