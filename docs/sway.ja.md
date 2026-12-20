# Sway と bcon のフォーカス、タブ表示、入力

2026-12-19 に bcon `a8f06b5` と [Sway ad35f34](https://github.com/swaywm/sway/tree/ad35f34e2fafd4792440ae8851fd949d1b03af7e) を比較した。以下の変更は bcon の分割ツリー、固定幅セル、PTY への入力経路に合わせた。

## ペインを閉じた後の入力先

[Sway のフォーカス履歴](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seat.c#L220-L306) は、閉じた場所に近い親から、最後に使った子を探す。

左に1ペイン、右に上下2ペインを置き、右下から左へ移って左を閉じると、従来の bcon は右上を選んだ。今は閉じた領域に広がる分割の中で最後に使った右下に戻る。キーボード、マウス、通知からの移動を同じ履歴に反映し、位置交換後もペインごとに履歴を保持する。非アクティブなペインが終了しても入力先は動かさない。

## タブの幅と再描画

[Sway のタブ配置](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/desktop/transaction.c#L308-L344) と [テキストの変更判定](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/sway_text_node.c#L269-L300) を参照した。

- 収まる場合は従来の上限200 pxを保ち、日本語などの全角文字は2セルで数える。あふれた場合は区切りを含む各境界の絶対座標を丸め、端数が右端に累積するのを防ぐ。
- 番号と余白も収まらない場合は選択中のタブを含む範囲を表示する。表示範囲の外へは従来のタブ移動キーかタブバー上の縦スクロールで移れる。
- `src/pane/tab_bar.rs` が描画とクリック判定に同じ矩形を渡す。タイトル、個数、選択、画面幅、セル幅が同じならラベルの整形と切り詰めを省く。OSC 0/2 で切り詰めた後ろだけが変わり、表示内容と矩形が変わらない場合はタブバーから再描画を要求しない。

## タブバーとアプリの境界

[Sway のスクロール先](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seatop_default.c#L710-L804) と [ボタン押下中の配送](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seatop_down.c#L148-L168) を参照した。

上で前、下で次のタブに移り、両端で止まる。基準は現在のタブ。通知パネル、タブバー、各ペイン、入力デバイスの間でホイールの端数を持ち越さない。バー上で始まるクリックやスクロール、通常のポインター移動はアプリに届かない。アプリ内で始まったドラッグはバーに入っても移動と解放を元のアプリに渡す。

## 変更を見送った処理

- [描画時刻、フィルター、ティアリング](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/desktop/output.c#L150-L366) を確認した。bcon は画像縮小に既に線形補間を使い、LCD グリフは隣の色成分を混ぜないよう最近傍で読む。リフレッシュ直前まで描画を遅らせる設定や非同期フリップは、実機で表示遅延とフレーム落ちを比較できるまで保留した。
- [複数出力でのサブピクセル処理](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/sway_text_node.c#L153-L185) は異なる倍率や画素配列をまたぐ同一ラベルに有効。bcon の単一出力で自動的にグレースケールに切り替える理由は見つからなかった。
- [画面更新を待つ間のバッファ保存](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/desktop/transaction.c#L874-L901) は Wayland クライアントの応答待ちに使われる。PTY には同じ応答がなく、同期更新と既存のフレーム保持を維持した。
- [キー解放とリピート](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/keyboard.c#L464-L554) を確認した。bcon のアプリ向けキー報告にコンポジッタ用の解放時バインドを加える必要はなく、既存のキー操作を保った。

## 再現と検査

`cargo test --locked` の `pane::` と `input::pointer::` で履歴、位置交換、全角幅、表示外の変更、狭い画面、ホイールの端数を検査する。

`tests/automation/qemu/test console-recovery tabs` は1280×800のゲストで長いタイトルを8枚並べる。変更前は8枚目の位置をクリックしても入力先が8番目にならなかった。先頭と末尾の PTY と選択線の両方を確認する。配置だけを直した段階では上スクロールで7番目に移る検査が失敗した。入力処理の検査ではアプリへの誤送信とバー上でのドラッグ解放も確認する。

修正後は通常の QEMU 60件、virgl の `row-damage`、`split-drag`、`kitty`、実ゲストの `console-recovery tabs` と `console-recovery pointer` が通った。先頭と末尾の選択表示、ペイン交換前後の画像も確認した。物理モニターでの遅延やフレーム時間の短縮量は測定していない。

## 追加調査 2026-12-20

前回の `7688803` と同じ Sway のリビジョンを比較した。

### ポインターとキーボードの入力先

[Sway の通常移動](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seatop_default.c#L606-L631) では座標から対象を決め、キーボードのフォーカス移動は別に判断する。左右の端末で DEC 1003 を有効にして右側にフォーカスした状態で、左側を移動しても左の PTY に報告が届かなかった。修正後は左のペインを原点にした列と行で左側に届き、キーは引き続き右側に届く。境界線とその余白ではクリックや通常の移動をどちらにも渡さない。アプリに押下を送った後は、別のペインに入っても解放まで開始側が受け取る。

[Sway の軸イベント](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/cursor.c#L381-L391) と [ポインター再表示](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/cursor.c#L252-L261) を確認した。`mouse.hide_when_typing` の有効時に、座標の変化を伴わないホイールでポインターが消えたままになる問題を修正した。指を離したときや機器取り外し時の移動量ゼロの停止通知は除く。

`tests/automation/qemu/test console-recovery routing` はマウス移動を混ぜずにホイール入力を送り、PTY が受信したこととポインターが画面に戻ったことを別々に検査する。変更前は表示待ちで失敗した。表示検査を外した旧版でも左側の移動報告は空だった。

### 等分したペインへの往復

[Sway の方向移動](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/commands/focus.c#L160-L207) は移動先の分割で以前使った子を選ぶ。bcon では隣接する辺が長いペインを優先し、同じ長さの候補間で履歴を使う。等分で生じる1ピクセルの差を吸収し、右下から左へ移って右に戻ると右下に戻れるようにした。交換も同じ判定を使う。高さ600と601の両方、ズーム中の移動、意図的に異なる分割比を検査した。

### 配置の確定と描画

[Sway の配置確定](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/desktop/transaction.c#L775-L790) と [サイズ変更の判定](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/desktop/transaction.c#L805-L837) を参照した。

- 各タブが分割ツリー順に矩形と境界線を保持する。フレームごとの分割線の再計算とペインIDのソートを省いた。移動先の判定にも同じ矩形を使う。
- 分割前のサイズ確認は対象の矩形を二分するだけで済む。リサイズでは変更後の配置を一度計算し、すべての子の最小サイズを確認してから反映する。拒否時に境界線は動かない。
- ズーム中にリサイズすると、ズーム解除後に初めて変更が見えていた。ズーム中とピクセル位置が変わらない場合は変更を見送る。ズーム中の新規分割は元のタイルを基準にする。
- 通常の QEMU で前回と今回の `split-*` 12枚と `swap-*` 5枚の RGB 全画素が一致した。処理時間の差は測定していない。

### 再調査して追加しなかった処理

- [配置変更後のポインター再通知](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seatop_default.c#L1109-L1126) は Wayland のポインター進入イベントを伴う。端末に同じ通知はなく、タブ切り替えだけでマウス移動のバイト列を送る副作用があるため保留した。
- [ジェスチャーのキャンセル](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/seatop_default.c#L1019-L1094) と [キー解放の配送](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/sway/input/keyboard.c#L556-L588) に相当する処理は bcon にある。タッチパッドを外した場合や VT 切り替え、複数機器の中断は `console-recovery pointer` で検査する。
- [swaybar のフレーム待ち](https://github.com/swaywm/sway/blob/ad35f34e2fafd4792440ae8851fd949d1b03af7e/swaybar/bar.c#L64-L70) は表示待ち中の更新をまとめる。bcon も既存の表示待ちと再描画フラグで処理できる。別の待ち行列は追加しなかった。
