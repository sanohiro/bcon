# 入力から表示までの経路の調査

2.x の速度改善は出力の解析と描画が中心で、キー、IME、マウス、表示待ちの経路は
[2f7e3cc](https://github.com/sanohiro/bcon/commit/2f7e3cc) から変えていない。
参考になる OSS を読み、bcon の現状と比べて候補をまとめた。

2026-12-31、[48cd3b1](https://github.com/sanohiro/bcon/commit/48cd3b1) 時点。bcon のコードは変更していない。
実装は [x86-64 と GPU の測定](../HANDOFF.md)が終わってから始める。

## 現状の測定

Apple M1 上の Parallels Ubuntu ARM64、2 vCPU、カーネル 6.8。uinput から 57〜87 ms の不規則な間隔で打鍵し、
`BCON_LATENCY=1` で入力イベントからフリップ完了までを測った。IME は無効。単位は ms。

| 画面 | 条件 | 打鍵 | 中央値 | p95 | p99 |
| --- | --- | ---: | ---: | ---: | ---: |
| virtio | 他の出力なし | 150 | 2.25 | 5.88 | 8.39 |
| virtio | 隣のペインに毎秒 200 行 | 150 | 2.78 | 5.72 | 15.25 |
| virtio | Neovim の挿入モード | 150 | 3.19 | 5.07 | 18.00 |
| vkms 60 Hz | 他の出力なし | 99 | 11.86 | 19.12 | — |
| vkms 60 Hz | 隣のペインに毎秒 20 行 | 100 | 22.81 | 44.59 | — |
| vkms 60 Hz | 隣のペインに毎秒 200 行 | 96 | 49.05 | 66.01 | — |

virtio には実際の表示周期がなく、フリップが約 1 ms で終わる。実機の待ち時間を表すのは vkms の方だが、
vkms はソフトウェア描画なので描画も遅い。毎秒 200 行では描画と swap の中央値が 11.3 ms と 9.8 ms かかった。
各条件 1 回だけの測定で、vkms は件数が少ないため p99 を省いた。

## 優先して試す候補

### 1. CPU が混んでいるときの優先度

bcon はスケジューリングの優先度を設定していない。[sway](https://github.com/swaywm/sway/blob/master/sway/realtime.c) と
[KWin](https://github.com/KDE/kwin/blob/master/src/utils/realtime.cpp) は最低優先度の `SCHED_RR` で動く。
KWin は `SCHED_RESET_ON_FORK`、sway は `pthread_atfork` を使い、子プロセスには引き継がせない。

同じバイナリの優先度を外から変えて効果を見積もった。隣のペインで無限ループを 4 本動かし、
順番を反転して 2 回ずつ、合計 140 打鍵。画面は virtio。

| 優先度 | 中央値 | p95 | p99 |
| --- | ---: | ---: | ---: |
| 現状 | 4.70 | 10.36 | 13.63 |
| `nice -10` | 2.78 | 9.80 | 11.76 |
| `SCHED_RR` 1 | 1.72 | 6.59 | 9.04 |

実装時に確かめること。

- 大量出力の解析もメインスレッドで動く。CPU 1 個の環境で、出力する側のプログラムが遅くならないか。
- シェルと子プロセスに引き継がれないこと。`SCHED_RESET_ON_FORK` では後から作るスレッドも通常優先度に戻るので、
  IME スレッドには別に設定が要る。
- 一般ユーザーで動かすと `RLIMIT_RTPRIO` で拒否されることが多い。失敗しても起動を続ける。
  新しいカーネルでは、権限なしで短いタイムスライスを
  [`sched_setattr` から要求できる](https://github.com/torvalds/linux/blob/master/Documentation/scheduler/sched-eevdf.rst)。範囲は 0.1〜100 ms。
  使える最初の版は未確認で、カーネル 6.8 の VM では試していない。

### 2. 出力が続く間だけ描画を遅らせる

bcon は前のフリップが終わるとすぐに次を描く。直後に届いた打鍵の反映は、その次のフレームまで待つ。
描画が短い 60 Hz の画面では、この待ちが 16.7〜33.3 ms、平均 25 ms になる計算。
次の表示の 3 ms 前まで描画を遅らせると、3〜19.7 ms、平均約 11 ms になる。
[kitty が公開した測定](https://github.com/kovidgoyal/kitty/blob/master/docs/performance.rst)でも、
毎秒 60 回画面を描き直す条件では kitty、foot、Alacritty がそろって中央値 23 ms、p95 32 ms で、この計算に近い。

| 実装 | 方法 |
| --- | --- |
| [Mutter](https://gitlab.gnome.org/GNOME/mutter/-/blob/main/clutter/clutter/clutter-frame-clock.c) | 静止後の最初の更新はすぐ描く。連続する更新だけ、実測した所要時間から逆算して遅らせる |
| [KWin](https://github.com/KDE/kwin/blob/master/src/core/renderjournal.cpp) | 描画時間の平均に、ばらつきの 2 倍を足して見積もる。1 回の記録は最低 2 ms とする |
| [Gamescope](https://github.com/ValveSoftware/gamescope/blob/master/src/vblankmanager.cpp) | 遅いフレームにはすぐ合わせ、速くなったときは見積もりをゆっくり下げる |
| [kitty (macOS)](https://github.com/kovidgoyal/kitty/blob/master/kitty/glfw.c) | 遅らせるのは最大 4 ms かつ周期の半分まで。処理が長引いた後の 20 ms は遅らせない |
| [Weston](https://gitlab.freedesktop.org/wayland/weston/-/blob/main/libweston/compositor.c) | 既定では表示の 7 ms 前に描く |

Mutter の「静止後はすぐ描く」を基本にし、見積もりが周期の半分を超えたら遅らせない形から試す。

[以前の試作](../docs/performance.md#drm-trial-results)では、出力をまとめる既存の待ち時間を予測で縮めたところ、
ソフトウェア描画の p95 が 20.89 → 28.67 ms に悪化した。描画開始そのものを遅らせる今回の案とは異なるが、
描画が遅い環境で悪化しないことを先に確かめる。

`poll` の待ち時間は 1 ms 単位に切り上げているため、この案には `ppoll` か timerfd が要る。

予測が外れて 1 周期遅れるのを避ける別案もある。[KWin の送信スレッド](https://github.com/KDE/kwin/blob/master/src/backends/drm/drm_commit_thread.cpp)は、
描き終えたフレームを締め切り直前まで送らず、後から来た更新とまとめる。Mesa の GBM はバッファを 4 枚持つので
枚数は足りそうだが、差分描画とバッファの再利用が複雑になる。まず描画を遅らせる方を試す。

### 3. 変換中の文字と候補を同じフレームに出す

[fcitx5](https://github.com/fcitx/fcitx5/blob/master/src/lib/fcitx/instance.cpp) は 1 打鍵に対し、変換中の文字、候補一覧、
キーへの返答の順に送る。bcon の IME スレッドは返答を受けてから両方を転送するが、
[`EventSender::send`](../src/input/ime.rs) は最初の 1 件でメインスレッドを起こす。
メインスレッドが先に動くと、変換中の文字だけを描き、候補は次の表示周期になる。

返答までの分をまとめて積み、最後に 1 回だけ起こせば防げる。変更は小さい。
実際にどのくらい起きているかは未確認なので、変換中の 1 打鍵あたりのフレーム数を先に数える。

## 実機の画面が必要な候補

### 4. 小さな変更は表示周期を待たずに切り替える

`DRM_MODE_PAGE_FLIP_ASYNC` を使うと、走査の途中でも画面を切り替えられる。打鍵で変わるのは数セルなので、
画面のずれが見えるとしても、その行の 1 周期分に限られるはず。計算上の短縮は画面の下ほど大きく、
60 Hz の最下行で最大約 16 ms、最上行ではほぼ 0。

調べた範囲では、変更の大きさで切り替えを選ぶ実装は見つからなかった。wlroots は呼び出し側が指定したときだけ使う。

- [Intel](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/i915/display/intel_plane.c) の第 9 世代以降では、最初の 1 回は通常の切り替えになる。
- [AMD](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/amd/display/amdgpu_dm/amdgpu_dm.c) では画面の自己リフレッシュを止めるため、消費電力も測る。
- vkms のソースには対応を示すコードがなく、仮想環境では確かめられない見込み。

### 5. 可変リフレッシュレート

静止後の打鍵を次の周期まで待たせずに表示できる。[既存の課題](../docs/performance.md#drm-scheduling-and-plane-experiments)と同じく、
対応モニターでのちらつきと消費電力の確認が残る。

## 効果が限られる候補

| 候補 | 根拠と見込み |
| --- | --- |
| GPU の優先度を上げる | [wlroots](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/master/render/egl.c) と [KWin](https://github.com/KDE/kwin/blob/master/src/opengl/eglcontext.cpp) は `EGL_IMG_context_priority` で高優先度を求める。bcon は未使用。同じ GPU で計算や動画処理が動くときに効く可能性がある |
| CPU が混んでいるときの IME | 1 打鍵で dbus-daemon と fcitx5 を往復するため、候補 1 だけでは速くならない。負荷中の往復時間を測ってから決める |
| IME を許可するか調べる処理 | キーごとに `/proc` の全プロセスを調べる。同じ走査を C で再現すると、141 プロセスで平均 0.09〜0.10 ms、541 プロセスで 0.23〜0.25 ms。変換中は返答を受けたときにも走る |
| 描画スレッドの分離 | [Ghostty](https://github.com/ghostty-org/ghostty/blob/main/src/renderer/Thread.zig) の構成。virtio では描画と swap が合計 1 ms 未満で効果は小さい。vkms の毎秒 200 行ではキーの処理開始まで中央値 5.6 ms 待っており、ソフトウェア描画なら効く可能性がある。変更は大きい |

## 見送るもの

| 方法 | 理由 |
| --- | --- |
| 出力を少し待ってから描く ([foot](https://codeberg.org/dnkl/foot/src/branch/master/terminal.c)、WezTerm、st) | 打鍵の反映も遅れる。bcon は単発の出力をすぐ描き、連続スクロールだけまとめている。kitty は同じ目的の `input_delay` を廃止した |
| `ProcessKeyEventBatch` への移行 | 候補一覧は返答に含まれず別に届くため、候補 3 の解決にならない。確定した文字と変換中の文字の順序は現状でも保たれる |
| 英数字を fcitx5 に送らない | 切り替えキーや補助機能が働かなくなる。GTK 用のクライアントもすべてのキーを送っている |
| マウスカーソルの描画 | ハードウェアカーソルは、すでにフレームを描かずに動かしている |
| GPU に表示の締め切りを伝える | [カーネルの共通処理](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/drm_atomic_helper.c)が、フリップ時に次の表示時刻を設定する |
| ボタンのチャタリング除去とタップ判定の時間 | libinput 内部の固定値 |
| ssh 先の返事を待たずに文字を仮表示する | 遅れの原因は通信で、bcon の速度とは別の話。[mosh](https://github.com/mobile-shell/mosh/blob/master/src/frontend/terminaloverlay.cc)、[VS Code](https://github.com/microsoft/vscode/blob/main/src/vs/workbench/contrib/terminalContrib/typeAhead/browser/terminalTypeAheadAddon.ts)、[WezTerm](https://github.com/wezterm/wezterm/blob/main/wezterm-client/src/pane/renderable.rs) にはあるが、WezTerm では自身がリモートに接続した画面だけで働く。kitty、Alacritty、Ghostty、kmscon では見つからなかった。foot は一部のソースしか確認できていない |

## 進める順番

1. 優先度。CPU 負荷中の打鍵に加え、大量出力の所要時間と CPU 1 個の環境を比べる。
2. IME のフレーム数を数え、2 回描いていれば起こし方を直す。
3. 待ち時間の精度を上げてから、描画を遅らせる案を試す。vkms の 60 Hz で、描画が軽い条件と重い条件の両方を見る。
4. GPU の優先度と、負荷中の IME を測る。
5. 即時の切り替えと可変リフレッシュレートは、実機の画面で確かめる。

3 の最終判断にも実機が要る。virtio には表示周期がなく、vkms はソフトウェア描画になるため、
GPU で速く描いて一定の周期で表示する条件は、どちらの環境でも再現できていない。
