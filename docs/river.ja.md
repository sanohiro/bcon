# river と river-classic の表示・入力を bcon と比較する

2026-12-19。bcon の比較開始点は `0fa1be8`。[現行の river](https://isaacfreund.com/software/river/) はウィンドウ管理の方針を別プロセスに委ねる。実際のキー割り当てやタイル配置を見るため、旧構成の river-classic も調べた。対象は [river 2ea74a2](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river) と [river-classic bcfea48](https://codeberg.org/river/river-classic/src/commit/bcfea48a88440a6881449935990752d4283a8303/river)。以下の測定対象は bcon。

## 採用した変更

### 長押しで繰り返す操作を区別する

[KeyboardGroup.zig](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/KeyboardGroup.zig#L275-L354) は押下時に入力の送り先を決め、解放時にその決定を参照する。[classic の Seat.zig](https://codeberg.org/river/river-classic/src/commit/bcfea48a88440a6881449935990752d4283a8303/river/Seat.zig#L384-L444) は繰り返しを指定した割り当てだけタイマーを開始する。

bcon は IME とペインへのキー解放を既に押下先に対応させていた。一方、XKB がリピート可能とした物理キーだけで単発操作も繰り返していた。QEMU で Ctrl+Shift+M を750 ms押すと400 ms後にリピートが始まり、計13回ミュートが切り替わった。

[キー処理](../src/main.rs)でスクリーンショット、モードリセット、ミュート、ズーム、コピー、URL 選択、直前の出力のコピー、コピーモードと検索の開始に対するリピートを消費する。アプリへの通常のリピート、スクロール、フォントの拡大縮小、ペインの移動やサイズ調整は維持する。キー割り当てと設定書式は共通のまま。

[events テスト](../tests/automation/qemu/run.py)では最初のミュートを観測してから700 ms押し続け、一度離して再度押す。修正前は13件の切り替えを検出して失敗し、修正後はミュートと解除が各1件になった。別途1.1秒の長押しで画面保存が1ファイル、リセットがログ1件、ズーム後の再押下で元の分割画面と全画素一致を確認した。

### 画面外の座標を次の移動に持ち越さない

[Cursor.zig](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Cursor.zig#L354-L465) と [classic の Cursor.zig](https://codeberg.org/river/river-classic/src/commit/bcfea48a88440a6881449935990752d4283a8303/river/Cursor.zig#L746-L779) は絶対座標を現在位置との差に直して相対移動と同じ処理に通す。

bcon は表示用に回転するときだけ絶対座標を画面内に制限していた。高さ600の画面で y=630 を受け取ると、表示は599でも次のマウス移動は630から始まる。[evdev.rs](../src/input/evdev.rs) で両方式とも物理座標を保存する時点で制限し、相対移動だけに速度設定を適用する。上下左右の端を越える入力と0.5画素の移動を4方向の回転で単体検査した。画面外を報告する物理タブレットは未検証。

### 結果が変わらなかったペイン操作

[WindowManager.zig](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/WindowManager.zig#L262-L324) は管理と描画の更新を区別し、同時に複数の処理を予約しない。[Output.zig](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Output.zig#L491-L525) は scene にフレームが必要なときだけ出力状態を組み立てる。

bcon では移動とリサイズの成否が呼び出し側で捨てられていた。[分割比](../src/pane/split_tree.rs) が上下限で変化しない場合と[単一ペインのズーム](../src/pane/tab.rs)も変更なしとして扱う。操作自体は消費してアプリに漏らさず、既に予約された他の再描画は維持する。

QEMU の待機画面で `BCON_FRAME_TIMING=1` を設定し、各操作後の `BCON_FRAME_US` を数えた。単一ペインで左移動、右への拡大、ズーム、左右分割の右端でさらに右移動の4操作が各1回から0回になった。分割、左への移動、分割比変更、ズームと解除も含む9画面は変更前後で全画素が一致した。点滅や別の出力があれば、その分のフレームは発生する。

## 今回見送ったものと理由

| 調べた処理 | bcon での判断 |
|---|---|
| [Scene.zig のツリーと描画内容の保持](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Scene.zig#L98-L195)、[Window.zig のクリップと枠線](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Window.zig#L967-L1138) | river はクライアントが描いた面を wlroots で合成する。字形のラスタライズ、絵文字、Kitty、Sixel の復号や VT 解析に相当する処理はこの経路にない。bcon で全ペインの画像を別途保持すると、既存の文字描画キャッシュと重複する。 |
| [classic のレイアウト確定](https://codeberg.org/river/river-classic/src/commit/bcfea48a88440a6881449935990752d4283a8303/river/Root.zig#L573-L622)、現行の WindowManager.zig の configure 待ち | 両者とも応答待ちに100 msの上限を持つ。PTY のサイズ変更には描画完了の応答がない。シェルが何も出力しないときまで待つ方式は採らず、アプリが指定する同期更新を尊重する。 |
| [Server.zig の DMA-BUF、同期、GPU リセット復旧](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Server.zig#L207-L222)、[OutputManager.zig の出力設定復旧](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/OutputManager.zig#L320-L438) | river は描画側と出力側の機能を確認して同期を有効化し、出力設定の失敗時は以前の状態に戻す。bcon には KMS フェンスの機能判定、表示設定の復旧、EGL 再構築と再試行間隔の制御がある。外部バッファの所有権を扱う Wayland の仕組みは追加しない。 |
| [Seat.zig のイベント処理](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Seat.zig#L482-L535)、[InputRelay.zig のフォーカス変更](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/InputRelay.zig#L218-L254) | フォーカスの決定前に次の入力を渡さない点は bcon のペイン切り替えと同じ。river のキュー満杯時の破棄を持ち込むとキー解放まで落とし得る。bcon の IME 応答はペインと検索の世代を照合している。 |
| [Cursor.zig のボタンと軸](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/river/Cursor.zig#L467-L582)、LibinputDevice.zig、TouchGesture.zig | bcon は同じ座席の最初の押下と最後の解放を処理する。ドラッグ中断、入力元の切り替え時のスクロール端数の破棄、ジェスチャーのキャンセルを維持する。スクロールの集約でアプリ向けのボタン順序や座標を変えない。 |
| [classic の出力更新](https://codeberg.org/river/river-classic/src/commit/bcfea48a88440a6881449935990752d4283a8303/river/Output.zig#L547-L570) と現行の tearing 指定 | 非同期フリップを試し、使えないときは通常表示に戻す。物理モニター上の文字のずれと応答の差を今回の仮想出力から評価できないため採用しなかった。 |

## 通常操作の確認

リリース版で `tests/automation/qemu/compare --term bcon --only latency typing click scroll flood mixed` を実行。比較元は変更前の実行ファイルと SHA-256 が一致した直前の結果を使用。QEMU の各条件1回で、単位は ms。

| 操作 | 変更前 p50 / p95 | 変更後 p50 / p95 |
|---|---|---|
| キー入力 | 12.30 / 13.46 | 12.08 / 12.82 |
| 負荷中の打鍵 | 13.61 / 19.58 | 13.37 / 14.06 |
| クリック | 13.59 / 14.13 | 13.47 / 14.42 |

両方とも120更新後のスクロール結果は全面再描画と一致し、全6条件の終了画面が変更前後で一致した。大量出力の解析は2.55 → 2.81 ms、混合負荷後の RSS は150,960 → 151,032 KiB。通常操作の高速化や低速化を断定できる試行数ではない。
