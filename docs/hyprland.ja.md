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
