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

## 確認範囲

Rust の単体498件と統合1件が成功し、20件は既定の除外対象。Python 49件、QEMU 60件、VirGL の `kitty`、`mouse`、`planes`、`split-drag`、`row-damage` が成功した。入力の変更ごとにリリースビルドで `console-recovery pointer` と `console-recovery routing` を実行した。通常描画、VirGL とも QEMU 上での確認。
