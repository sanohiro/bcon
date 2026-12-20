# Mutter と bcon の入力配送・画像縮小・フレーム管理

2026-12-20 に [GNOME Mutter 4187592](https://github.com/GNOME/mutter/tree/41875922dabba1b03afd2edf3a5b5da8ad02ef9a) と bcon `a149a59` を比較した。Mutter の Clutter、Wayland、ネイティブバックエンドを読み、bcon で入力先や表示結果が変わる箇所を QEMU で調べた。

## ドラッグ中にボタンを追加した場合

Mutter は [最初のボタン押下で対象を記録し、最後の解放で解除する](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/wayland/meta-wayland-pointer.c#L721-L733)。[別のウィンドウに移動しても元の対象を参照する](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/wayland/meta-wayland-pointer.c#L1640-L1652)。

bcon ではドラッグ中の移動と解放は元のペインへ送るが、追加のボタン押下とホイールは位置で再判定していた。右ペインで左ボタンを押し、左ペインで右ボタンを押して左だけを離し、ホイールを上に回してから右も離す。修正前は左ペインにイベントが届いた。修正後の `console-recovery routing` では、右ペインが順に右押下、左解放、ホイール、右解放を受け取った。左ペインへの報告はなく、次のキーも右ペインに届いた。タブバーや分割線を通過しても同じ規則を使う。

## クリックとドラッグの区別

Clutter の [連続押下の判定と移動による取り消し](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-press-gesture.c#L215-L291)、[テキスト選択の分岐](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/pango/clutter-text.c#L4331-L4349) を参照した。bcon は同じデバイス、同じセル、300 ms 未満という既存の判定を保った。

- 同じセルで左、右、左と押すと、以前はダブルクリックとして単語を選択した。別ボタンやアプリが処理した押下を挟むと連続クリックを終了する。ドラッグでセルを離れて元に戻った場合も取り消す。
- 以前は3回目以降の全押下が行選択になった。bcon では単語、行と進んだ後の4回目を新しい単押しとして扱うことにした。
- `console-recovery pointer` で通常のダブルクリックによる単語選択を確認した。別ボタンを挟んだ場合と4回連続して押した場合は、解放後の文字領域が選択前と全画素一致した。

## 縮小時の模様の消失

Mutter は [変換と縮小率に応じて補間を切り替える](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-shaped-texture.c#L773-L801)。両軸とも元の半分未満になったときに、条件を満たせば [縮小用テクスチャ](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-texture-mipmap.c#L231-L282) を使う。

bcon の GLES 画像描画には、同じテクスチャを切り抜いた配置、仮想プレースホルダー、動画の部分更新がある。縮小用テクスチャを追加せず、UV の画面上の変化量から1画素が覆う範囲を求めた。縦横とも2テクセルを超えると、中心から最大1テクセルずらした4か所を線形補間する。各位置を切り抜き範囲に収め、各サンプルをアルファで重み付けしてから合成する。等倍と拡大は従来どおり1回のサンプリングを使う。

QEMU の `kitty` で 240×80 を 60×20 に縮小し、全1,200画素を検査した。

| 元の模様 | 変更前 | 変更後の通常描画 | 変更後の VirGL |
|---|---|---|---|
| 4×4 の中央2×2だけ白、周囲は黒 | 白 255 | 灰 64 | 灰 64 |
| 不透明な赤と透明な青を2列ずつ交互に配置、背景は黒 | 未計測 | RGB (128, 0, 0) | RGB (127, 0, 0) |

既存の Kitty 表示17枚は通常と VirGL のそれぞれで変更前と RGB 全画素が一致した。4倍を超える縮小で全領域を平均する処理は行わないため、細かな周期模様にはまだ折り返しが残り得る。GPU の読み出し回数が増える画質改善で、物理 GPU の負荷と表示遅延は未計測。KMS が直接表示する画像は対象外。

## 追加変更を見送った箇所

| 調査対象 | bcon での判断 |
|---|---|
| [Frame Clock のバッファ数と予測](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-frame-clock.c#L1037-L1094)、[更新停止中の再予約](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-frame-clock.c#L1373-L1434) | Mutter は直前のゼロコピー表示や描画時間の実測を考慮する。bcon はページフリップ待ちでも入力と PTY を処理し、更新を次の描画にまとめる。実機で表示遅延とフレーム落ちを測れるまでキューを深くしない。 |
| [KMS の提出期限](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/native/meta-kms-impl-device.c#L2270-L2309) | 出力ごとの送信待ちとフリップ待ちを管理する。bcon の単一出力では既存の完了イベント、タイムアウトと再試行を維持する。 |
| [バッファ履歴](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-damage-history.c#L53-L76) | Mutter では当該フレーム以外に N−1 回分の差分を使う。bcon は再利用するバッファ自体の古いカーソル位置も必要なので、`BlitHistory` の参照を1回分減らせない。 |
| [矩形の分割上限](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-shaped-texture.c#L802-L836) | bcon も転送範囲の分断が多い場合は全面転送に戻る。半透明の画像やセル外の字形を隠すおそれがあるので、配置全体を不透明とはみなさない。 |
| [キーリピート前のイベント回収](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/native/meta-seat-impl.c#L383-L404)、[スクロール終了](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/native/meta-seat-impl.c#L1285-L1303) | bcon も libinput の解放を処理した後でリピートを生成し、指を離した軸だけスクロールの端数を消す。 |
| [ClutterText のレイアウト再利用](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/pango/clutter-text.c#L1050-L1158) | bcon のタブバーはタイトル、選択、画面幅、セル幅から表示文字とクリック範囲を再利用する。端末本文はセルとグリフアトラスで管理するため、汎用テキストレイアウトのキャッシュを重ねない。 |

## 初回の確認範囲

Rust の単体498件と統合1件が成功し、20件は既定の除外対象。Python 49件、QEMU 60件、VirGL の `kitty`、`mouse`、`planes`、`split-drag`、`row-damage` が成功した。入力の変更ごとにリリースビルドで `console-recovery pointer` と `console-recovery routing` を実行した。通常描画、VirGL とも QEMU 上での確認。

## 再調査で取り込んだ変更

前節は初回の `9dc0789` までの記録。再調査では同じ Mutter の版を参照し、画像の縮小条件、描画が不要なときのタイマー、DRM の再検出を調べた。

### 透明な画素の色が隣に混ざる場合

Cogl は [アルファ乗算済みの色を既定にする](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/cogl/cogl/cogl-texture.c#L156-L176)。[変換の実装](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/cogl/cogl/cogl-bitmap-conversion.c#L235-L262) も確認した。bcon は Kitty のフレーム差し替え、部分編集、KMS 転送で元データを共有する。そこで元の RGBA とアップロード形式を維持し、GLES の補間時に各テクセルを透明度で重み付けした。通常の線形補間でアルファが0または1になる場所は追加の読み出しを省く。

初回のテストは赤と透明な青を2列ずつ置いていた。各サンプルの中では同じ色だけを読んでいたため、透明な色が混ざる不具合を検出できなかった。右半分だけ1列ごとに色を変えると、黒背景に縮小した右半分で RGB (64, 0, 64) が出た。修正後は画像全体で赤が127か128、緑と青が0になった。通常描画と VirGL で確認した。

### 縦横の縮小率が違う場合と高倍率の縮小

[Mutter の縮小率判定](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-shaped-texture.c#L773-L801) と [縮小用バッファの生成](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-texture-mipmap.c#L174-L208) を再確認した。初回の bcon は両軸が2倍を超えるときに限り4か所を読んだ。例えば横幅だけを4分の1にする場合、白と黒が半分ずつでも全1,200画素が白になった。

bcon は Kitty で縦横を別々に指定できるので、各軸の縮小率から独立に1〜4か所を選ぶ。片軸だけ4分の1にするときは2か所、縦横とも8分の1なら16か所になる。各サンプルは元の切り抜き範囲に制限する。テストでは3種類の出力色を変え、前のフレームで次の検査が通らないようにした。

| 元画像と表示 | 通常描画の全画素 | VirGL の全画素 |
|---|---|---|
| 白の縦縞 240×20 → 60×20 | (128, 128, 128) | (127, 127, 127) |
| 緑の横縞 60×80 → 60×20 | (0, 128, 0) | (0, 127, 0) |
| 青の市松 480×160 → 60×20 | (0, 0, 128) | (0, 0, 127) |

上限は8×8テクセル相当。任意の比率で厳密な面積平均を求めるものではなく、特に8倍を超える縮小では周期模様が残り得る。半透明の境界では1か所につき追加で最大4テクセル読む。縮小画像の品質を優先した変更で、実機 GPU 上の時間は未計測。

### 画面外のアニメーション

[表示先ごとの可視性](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/compositor/meta-surface-actor-wayland.c#L102-L140) と [描画領域があるときの更新](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-stage-view.c#L1034-L1050) を参照した。bcon は従来、通常の画像配置の上下だけを判定した。8列のペインで親の5列右にある子画像が列番号11（0始まり）にあっても更新期限を予約していた。

画像が右端を完全に越え、同じ画像に別の可視配置もない場合は、期限を設定せずフレームを進めない。親の移動で子が列番号5に戻ると、経過時間が長くても1フレームだけ進める。末尾の余白に部分表示できる列番号8は対象に残す。仮想配置は既存のプレースホルダーの可視性判定を使う。

### DRM の接続変更

Mutter は [udev の通知](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/meta-udev.c#L365-L384) から [対象デバイスとコネクターを絞り込む](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/native/meta-kms.c#L185-L217)。bcon は開いている DRM デバイスの番号と通知の番号が両方判明し、異なる場合だけその通知を除外する。番号が分からない通知や HOTPLUG 属性のない change も処理する。

bcon は対象カードの全コネクターを一度に調べる。既に届いた通知を1回に最大64件まで読み、対象があればまとめて再検出を要求する。追加の待ち時間は設けない。単体テストでは他のカード、不明な通知元、65件の連続通知を確認した。QEMU の `burst_hotplug` では VT を切り替えている間に33回の変更通知を送り、復帰後の出力とマウス座標を確認した。物理 GPU 複数台での着脱は未確認。

### 今回見送ったもの

- [Clutter の連続移動の統合](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/clutter/clutter/clutter-stage.c#L812-L842) を PTY 報告にも広げると、同じセル内で別のピクセルを通過した記録が消える。bcon はカーソル表示の移動だけをまとめる。
- [KMS 更新の統合](https://github.com/GNOME/mutter/blob/41875922dabba1b03afd2edf3a5b5da8ad02ef9a/src/backends/native/meta-kms-update.c#L1158-L1175) は各プレーンと完了通知を管理する。bcon は単一出力でフリップの完了を確認してから次の提出に進む。未完了の提出を増やす案は、物理出力での入力遅延を確認できるまで保留する。

### 再調査の確認範囲

Rust の単体500件と統合1件が成功し、20件は既定の除外対象。Python 49件、QEMU 60件、VirGL の `kitty`、`sixel`、`planes`、`split-drag`、`row-damage`、`video`、表示復旧5件が成功した。変更前と同じ入力を使った Kitty の18画面は、通常描画と VirGL の各環境で以前の RGB 全画素と一致した。
