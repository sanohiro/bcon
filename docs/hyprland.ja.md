# Hyprland と bcon の入力・ペイン操作・描画

2026-12-19。bcon `7ed5edd` を基準に、[Hyprland e4783b1](https://github.com/hyprwm/Hyprland/tree/e4783b188d2108892337a4c858d3430001c06e73) の実装と比較した。測定と回帰試験の対象は bcon。Hyprland や Wayland への依存は増やしていない。

## 高精度ホイールの操作の区切り

[InputManager.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/input/InputManager.cpp#L1098-L1128) の離散スクロール変換は方向・軸・時間の変化を調べる。bcon では同じマウスの端数が時間無制限に持ち越されていた。QEMU の uinput マウスで、120単位が1目盛りのホイールを60単位ずつ750 ms離して回すと、修正前はアプリに余分なスクロールが届いた。

`src/input/evdev.rs` でホイールイベント間隔が500 msを超えたら新しい操作として扱う。libinput のイベント時刻を使うため、読み出しが遅れても区切りが残り、タイマーによる起床は増えない。Hyprland の初回即時送信は採用しなかった。短時間の逆方向入力による相殺と縦横独立の端数を保ち、指の停止イベントにも変更を加えていない。

`tests/automation/qemu/test console-recovery pointer` で修正後に余分な報告が消え、同一マウスで連続する60単位×2と20単位×6はそれぞれ1回だけ報告された。マウスを交換したときも端数を引き継がない。

## ペイン移動と位置交換

[方向ごとの隣接判定](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/helpers/math/Direction.cpp#L35-L59)と[共有する辺の長さによる選択](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/desktop/state/WindowQuery.cpp#L109-L146)を照合した。左を全高、右を上下2枚に分けると、左から上を押したとき、旧実装は中心点の位置から右上を選んでいた。Rust のタブ試験で修正前の誤移動を確認した。

`src/pane/split_tree.rs` では向かい合う辺の間隔が小さい順に選ぶ。直交する軸で重なりがない候補を除外し、同じ間隔なら共有部分が長い順、中心が近い順、分割木の順で決める。移動と交換には同じ判定を使い、外周を越える操作では何も動かない。キー割り当ては維持した。

## LCD 文字描画

[Shader.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/render/Shader.cpp#L349-L396) を参考に、リンク済みのプログラムごとに最後の表示設定を保持する。画面寸法、回転、ガンマ、線の太さ、コントラスト、色にじみ補正、RGB/BGR 順が同じなら投影行列の再計算と最大7件の uniform 設定を省く。映像用の一時フラグは描画後に戻す。プログラムを作り直すと保持値も初期化される。

`bench_gpu_text` でガンマ変更、同一設定の再描画、元の値への復帰を256段階の濃度で検査した。D3D12（RTX 4070 Ti）と llvmpipe のそれぞれで、12・16・20 px の日本語と英数字、明暗4背景の720×360画像は変更前後で全画素一致した。削減したのは API 呼び出しで、フレーム時間や物理画面での応答の短縮量は未測定。

## 今回は採用しなかった処理

- [描画パスの省略](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/render/pass/Pass.cpp#L42-L100) と [小数座標の変更領域](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/render/SurfaceDamage.cpp) を確認した。bcon は既にクリップ範囲を外側に丸め、画面外の画像を除く。半透明の Kitty 画像や文字のはみ出しまで矩形単位で除外すると下の層を欠く場合がある。
- [表示要求の失敗処理](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/OutputCommitCoordinator.cpp#L223-L246) と [変更履歴](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/DamageRing.cpp#L21-L56) を比較した。bcon は表示要求成功時に履歴を確定し、通常の失敗時は全行を再描画する。
- [フレームの先行描画](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/MonitorFrameScheduler.cpp#L20-L83) と [直接表示](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/Monitor.cpp#L1986-L2058) を確認した。bcon は映像や端末の再利用を既に判定する。描画待ちをもう1枚増やす判断には実機の表示遅延と負荷の測定が必要になる。
- [作業バッファの再利用](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/WorkBufferPool.cpp#L52-L129) は多サイズの中間画像向け。bcon はスクロール用の予備を1枚に制限し、30秒使わないとアイドル時に解放する。プールを増やす理由は見つからなかった。

## 回帰検査

Rust 通常480件と統合1件、Python 49件、標準 QEMU 60件、virgl の kitty・planes・video・row-damage が通過した。ペインの非対称な分割は Rust で、キーによる交換とフォーカス移動は QEMU の split-drag で確認した。入力の専用試験はホイール修正後に実行し、ペイン移動変更前のリリース版を使用した。

## 追加調査（bcon 6c25cae 以降）

### 画像の入れ替え

[WorkBufferPool.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/WorkBufferPool.cpp#L85-L144) は使われていない同サイズの領域を優先し、予算が足りない場合に解放する。スクロール用の予備 FBO は従来どおり1枚に保ち、この方針を Kitty・Sixel の GL テクスチャに適用した。

以前は画像 ID を同時に複数解放しても、再利用候補はハッシュ表から最初に取り出した1枚だけだった。現在は同じフレーム内で縦横とバイト数が合う候補を探す。再利用時は旧画像の更新履歴を破棄して全画素を書き換える。候補も使用中の分と合わせて128枚・512 MiBの上限に含め、上限に達したら候補から先に解放する。残りはフレームの最後に解放する。

`bench_gpu_text` で高さ64、幅64・128・192・256の4枚を毎回別 ID にし、サイズの並びを反転しながら8フレーム描画した。変更前の D3D12 での新規確保は29回（候補の順で変動）。変更後は D3D12、llvmpipe とも初回の4回のみ。描画先の256×64画素を毎回検査した。ピクセルの転送量やフレーム時間の削減を示す測定ではない。

### マウス報告の単位

[InputManager.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/input/InputManager.cpp#L278-L290) は整数座標が変わらない移動を判定する。bcon はドラッグや端の自動スクロールに生の位置を使うため、アプリ宛の報告だけに適用した。通常はセル、SGR-Pixels（1016）は画素で判定し、同じ位置でもボタンや修飾キーの変更は通す。追跡の停止・再開やエンコーディング変更時は履歴をリセットする。以前は再開時に最初の報告が抜けることを Rust で再現した。

QEMU で同一画素内の3点と隣の1点をボタンを押したまま通過させ、アプリの受信記録で連続する2画素を確認。既存の32地点のドラッグと最後のボタン解放も検査した。

### 修飾キーとリピート

[Bind.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/keybinds/Bind.cpp#L224-L237) の修飾キー照合と [Manager.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/keybinds/Manager.cpp#L87-L120) のリピート対象の確認を参考にした。変更前の QEMU で Super+Ctrl+0 を送ると、Ctrl+0 のフォントリセットがキーを消費し、Kitty の報告から数字の押下・解放が両方抜けていた。変更後は両方が届く。設定可能なキーの表記は変えていない。アプリ向けの長押しは現在の XKB 状態に従い、設定したショートカットのリピートには元の押下と同じキーシンボルと修飾キーを要求する。

### 背景の部分クリア

[OpenGL.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/render/OpenGL.cpp#L1163-L1195) の状態設定の省略を調べた。bcon では複数の描画器が GL 状態を変更するため、1ペインの背景消去中だけシザー設定の有効化と解除、消去色の設定を共通化した。離れた N 区間を消す GL 呼び出しは 5N 回から 2N+3 回になり、区間の間の行には触れない。virgl の行更新、画像の重ね合わせと削除、映像プレーンの5画面を前回と比較し、全画素一致を確認した。

### 変化がない操作の描画要求

[Monitor.cpp](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/output/Monitor.cpp#L1054-L1075) は変更領域の登録結果を見てフレームを要求する。bcon ではスクロール位置が変わっていなくてもキーボード操作が描画を要求していた。スクロール、選択、コピーモードの操作前後で表示に関係する状態が変わった場合に描画する。クリップボードへのコピーだけでは描画を要求しない。カーソルの再表示やアプリの出力による要求は独立に残る。

`BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only keys probe scroll` で確認した。エコーを止めてカーソルを隠し、履歴の末尾で Shift+PageDown を3回送ると、変更前の3フレームが変更後は0になった。既存の12種類の PTY 検査でも不要なフレームは0。120回スクロール後の画面は全面再描画と一致した。

併せて、コピーモードの半ページ移動で1行ずつ選択範囲を再計算するループを除いた。画面内で進める距離と履歴を動かす距離を分け、最後に1回だけ選択範囲を求める。選択中に上下端を越えるまで往復し、1行ずつ動かした場合と表示位置・カーソル・選択範囲が一致することを確認した。

### 追加調査の区切り

- [ジェスチャー判定](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/input/trackpad/TrackpadGestures.cpp#L115-L186) は早い段階で方向を決める。bcon のタブ切替は指を離したときの合計移動量で判定し、中断時に取り消せる。途中の方向だけで切り替える変更は見送った。
- [イベントループのタイマー](https://github.com/hyprwm/Hyprland/blob/e4783b188d2108892337a4c858d3430001c06e73/src/eventLoop/EventLoopManager.cpp#L205-L235) を比較した。bcon も期限とファイル記述子をまとめて待つ。点滅しない画面にも残る周期的な起床は、PTY 切断後の再確認や各種リトライの遅延を計測してから見直す余地がある。今回の0フレームはプロセスが一度も起床しないという意味ではない。
- 不透明領域による描画省略、先行フレーム追加、物理画面の同期方式の変更については、前回の判断を変える根拠は得られなかった。特定の GPU に限定した分岐は増やしていない。

追加変更後の Rust 通常482件と統合1件、Python 49件、標準 QEMU 60件、virgl の kitty・planes・video・row-damage、専用のポインター試験8項目が通過した。物理ディスプレイでの遅延、消費電力は未測定。
