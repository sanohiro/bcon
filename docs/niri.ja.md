# niri から取り入れた操作と描画の検討

[niri 5e10102](https://github.com/niri-wm/niri/tree/5e10102d8fb6c0273ac4993cf025c094972d601e) を対象に、入力の単位、フォーカスの決め方、再描画の条件を bcon と照合した。

## ペインを往復する

niri の [FocusWindowPrevious](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/mod.rs#L1292-L1325) は現在のウィンドウを除外し、指定範囲で最後にフォーカスされたウィンドウを選ぶ。

bcon の `toggle_last_pane` は範囲を現在のタブに限定する。分割位置や番号を別に記録せず、方向移動やペインを閉じるときにも使う各ペインの `last_focus` を参照する。ペインを交換しても同じ端末に戻り、閉じたペインは候補から外れる。拡大中は移動先を拡大する。キーの自動反復では切り替えない。

全プリセットで既定は未割り当て。例えば次の設定で有効になる。

```toml
[keybinds]
toggle_last_pane = "ctrl+shift+r"
```

## タブバーのスクロール

[スクロール開始時の軸選択](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/scroll_swipe_gesture.rs#L28-L40) と [方向転換時の端数処理](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/scroll_tracker.rs#L15-L37) を参照した。

- タブバー上で最初に動いた軸を採用する。同時なら縦が先になる。指を離すか、ホイール入力が 500 ms を超えて途切れるか、デバイスや入力先が変わると選び直す。斜めに動かしても両軸で二重に切り替わらない。
- タブの切り替えで入力先の端末は変わっても、スクロール中のタブバーは同じなので端数を保持する。方向反転では従来のメニューと同様に端数を破棄する。アプリが受ける縦横のスクロール量は従来通り。
- [速度から停止位置を予測する処理](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/swipe_tracker.rs#L29-L77) は見送った。タブ移動に慣性を付けると、指を離した後にキー入力先が変わり得る。

## 描画と入力で維持した処理

| niri の参照箇所 | bcon での判断 |
|---|---|
| [タブの描画](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/layout/tab_indicator.rs#L157-L195) と [クリック判定](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/layout/tab_indicator.rs#L271-L290) | bcon も同じ矩形を描画と判定で共有している。タブ数が多いときも表示中の範囲とクリック位置が一致する。 |
| [キー入力時のポインター非表示](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/mod.rs#L865-L885) と [ドラッグ中の入力先](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/input/click_grab.rs#L33-L73) | 非表示中は再度隠す処理を省いている。アプリが受け取った押下は最後のボタンを離すまで元のペインが所有する。 |
| [文字を含むオーバーレイ](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/ui/hotkey_overlay.rs#L87-L119) | 出力ごとに静的な案内を画像化して再利用する。端末本文では文字やカーソルの一部だけが頻繁に変わるため、既存のグリフアトラスと行単位の更新を維持する。 |
| [オフスクリーン描画](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/render_helpers/offscreen.rs#L96-L190) | テクスチャのサイズ、参照、描画コンテキストを確認し、差分を外側に伝える。bcon には端末用の描画バッファと差分転送がある。画像やペインごとに追加のバッファを常駐させる根拠は得られなかった。 |
| [フレーム送信の失敗](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/backend/tty.rs#L2019-L2034) | bcon も描画履歴を取り出し、送信に成功した場合にだけ次の履歴を保存する。失敗後は再描画する。 |
| [表示時刻の予測と VRR](https://github.com/niri-wm/niri/blob/5e10102d8fb6c0273ac4993cf025c094972d601e/src/frame_clock.rs#L47-L96) | QEMU で実機の表示遅延や可変リフレッシュレートの効果は判断できない。入力後の描画を予測時刻まで遅らせる変更は見送った。 |

## 検証

- QEMU の `console-recovery routing` で、未分割時に Ctrl+Shift+R がアプリに 0x12 として届くこと、分割時に同じキーを2回押すと次の文字を受け取る PTY が右から左、左から右へ変わることを確認した。
- `console-recovery tabs` で、横ホイールの −180 と −60 の高解像度報告で計2タブ戻り、縦ホイールで1タブずつ進むことを確認した。スクロールはアプリに届かなかった。
- 変更前後でタブの先頭と末尾、行更新、分割ペインの左側、IME 未確定文字、検索、復元の計7画面が全画素一致した。仮想 GPU の virgl でも `split-drag`、`row-damage`、`kitty` を確認した。
