# 入力の速さと操作感の調査

2.x の速度改善は出力の解析と描画が中心で、キー、IME、マウス、表示待ちの経路は
[2f7e3cc](https://github.com/sanohiro/bcon/commit/2f7e3cc) から変えていない。
参考になる OSS を読み、bcon の現状と比べて候補をまとめた。
表示までの速さに加え、スクロール、ジェスチャー、クリック、キーリピートの操作感も対象にする。

候補の説明と行番号は 2026-12-31 の [48cd3b1](https://github.com/sanohiro/bcon/commit/48cd3b1) 時点のもの。
[x86-64 と GPU の測定](x86-2x.ja.md)の後に実装を始めた。

候補 1〜11 と `natural_scroll` の修正をすべて実装して試すと決めた。遅くなるもの、使いにくくなるものは外す。
「効果が限られる候補」は、先に測ってから決める。操作感は研究と実測で調整してから、最後にユーザーが触って決める。

## 実装した結果

2026-12-31、Parallels の Ubuntu ARM64、2 vCPU、カーネル 6.8。時間は中央値 / p95 / p99。

| 候補 | 結果 |
| --- | --- |
| 1 優先度 | 採用。`SCHED_RR` 1。無限ループ 4 本の横での打鍵 1.05 / 2.81 / 3.84 → 0.73 / 1.26 / 1.65 ms。出力が流れ続ける横では 5.66 / 12.88 / 18.84 → 3.11 / 8.12 / 15.27 ms。大量出力の時間は CPU 1 個でも増えない |
| 2 描画を更新の直前まで遅らせる | 採用。出力が続く間だけ働く。vkms の 60 Hz で、書き換えが続く横での打鍵 25.6 / 33.0 / 34.0 → 13.9 / 26.9 / 32.7 ms。実機の GPU では未確認 |
| 3 IME を 1 フレームに | 採用。実物の fcitx5-mozc で 57 打鍵中 1〜2 回あった 2 フレームの描画が 0 回になった |
| 6 キーを離したら止まる | 形を変えて採用。負荷中の Vim の画面送りは、離した後に 577〜2253 ms 動き続けたのが約 430 ms になった |
| 7 慣性スクロール | 採用。強さは実機のタッチパッドで決める |
| 8 タブのスワイプ | 採用。約 10 mm の素早いスワイプで切り替わる。いちばん遠い位置から 3 割以上戻して離すと取り消す |
| 9 ダブルクリック | 採用。3 px ずれても、330 ms 空いても単語を選ぶ。450 ms 空くか 30 px 離れると別のクリックになる |
| 10 高分解能ホイール | 採用。画素単位で動き、300 ms 止まると進んだ向きの行に揃う |
| 11 半画面の移動 | 採用。150 ms で移動先まで動く。押し続けても、押した回数分の位置で止まる |
| `natural_scroll` | タッチパッドだけに効くようにした。ホイール用に `wheel_natural_scroll` を追加した |

候補 1 の測定では、Mac 側の別のビルドで値が大きく揺れた。アプリ自身が設定した場合と `chrt` で外から設定した場合を
交互に 6 回ずつ比べ、中央値はどちらも 0.79 ms だった。

負荷中の日本語入力も測った。無限ループ 4 本の横で fcitx5-mozc に入力し、打鍵からその打鍵による最後の描画までは、
通常優先度の 3.9 / 23.4 ms（中央値 / p95）が `SCHED_RR` で 2.1 / 14.7 ms になった。
次の打鍵までに何も描かれなかったのは 76 打鍵中 8 回と 4 回。残る遅れは fcitx5 と mozc_server が CPU を待つ時間を含む。
これらはユーザーのプロセスなので、bcon からは優先度を変えない。

### 描画を遅らせる条件

前のフレームが表示された直後に描くと、描き終えてから次の更新まで約 15 ms 待つ。その間に届いた入力は、さらに次のフレームになる。
そこで 3 フレーム続けて 1 周期ずつ表示できたら、最近の最も遅いフレームに 1.5 ms の余裕を足した時間だけ手前から描き始める。

- 単発の変化はすぐ描く。1 フレームに周期の半分以上かかるときと、virtio のように更新周期を待たない画面でも待たない。
- 間に合わなければ余裕を 2 倍にし、30 フレームは待たない。余裕は 1 フレームに 1 µs ずつ戻す。
- スクロール、画像、動画では使わない。描く時刻が周期の中で動くと、慣性スクロールの 1 フレーム分の移動量が乱れる。
- 最初の試作は描画時間の平均を基準にし、指のスクロールで 25 ms を超える間隔が増えた。最も遅いフレームを基準にして解消した。
- vkms のソフトウェア描画では、全画面の書き換えに 8 ms 以上かかり、隣のペインに出力が流れる条件では働かなかった。virtio でも差はない。

### キーリピートの抑え方

最初は、未読が 1 バイトでもあればリピートを送らなかった。レビューで、100 ms ごとに入力をまとめて読むアプリでは
50 回中 16 回しか届かないと分かった。かといって、まとめて読むアプリを無制限にすると、Vim が読んだ分を 1 つずつ描いて約 1 秒動き続けた。
今は 100 ms 分までためてよいとし、1 つずつ読む様子が見えたら 1 つに絞る。まとめて読むアプリにも 50 回すべて届く。
この比較は、無限ループ 4 本の横で動かした実際のアプリの PTY に、同じ規則のスクリプトから 30 ms ごとにキーを書いて測った。
bcon 本体では規則の単体テストだけを通している。
行単位で読むモードは対象外なので、`tail -f` の途中で Enter を押し続けて空行を入れる使い方は変わらない。

### 履歴を画素単位で動かすときの描画

動くたびに全面を描き直していた。前の画面をずらして写し、現れた帯と隣の 1 行分だけを描くようにした。
llvmpipe、1024x768、指を 50 mm/s で往復。4 回ずつ交互に測った中央値。

| 内容 | 1 フレームの CPU 時間 | フレーム間隔 |
| --- | ---: | ---: |
| 英数字の短い行 | 22.1 → 15.9 ms | 17.6 → 16.7 ms |
| 日本語、絵文字、色、装飾の混在 | 55.5 → 14.5 ms | 36.9 → 16.8 ms |

- 写した画面と同じ位置の全面描画を画素ごとに比べた。1 画面、左右分割、上下分割の計 291 回で、差は最大 24 画素、256 段階の 1。
- 画面外の行からはみ出すインクは端の行に描かれない。その欠けを写さないよう、以前の端も描き直す。
- 選択、検索、画像の表示中、回転した画面、200 万画素を超える画面では全面を描く。
- 塗りの時間はソフトウェア描画のもの。実機の GPU での効果は測っていない。

### 慣性スクロールの動き

uinput の仮想タッチパッドで、指を 8 ms 間隔で動かして確かめた。画面は 37 行、virtio。

| 指の速さ | 離す前の速さ | 離した後 |
| ---: | ---: | --- |
| 20 mm/s | 14 行/秒 | 1.4 行、0.20 秒 |
| 80 mm/s | 58 行/秒 | 9.7 行、0.44 秒 |
| 200 mm/s | 140 行/秒 | 29.2 行、0.67 秒 |
| 350 mm/s | 236 行/秒 | 56.1 行、0.80 秒 |

- 離した直後の速さは指の速さとほぼ同じ。逆戻りはなく、行の境目で終わる。
- 動いている間に触れると約 30 ms で止まる。40 ms は libinput が指を置いたと判断する時間。
- 指を止めて 80 ms 後に離すと、慣性は付かず近い行に揃う。
- 続けてはじくと、触れた時点の速さが加わる。逆向きにはじくと加わらない。

### 見つけて直した不具合

**タブのスワイプの取り消し。** 最初の実装は、直近 150 ms の平均の速さだけで取り消しを判断した。
29 mm 動かして 96 ms で 19 mm 戻しても切り替わり、元の位置まで素早く戻すと逆隣のタブへ切り替わった。戻した割合でも判断するように直した。

**同期更新中の履歴スクロール。** 出力するプログラムが同期更新（DEC 2026）を使うと、更新が始まるたびに画素単位の位置を行に丸めていた。
12 ms ごとに更新を開始、終了する出力の横で指をゆっくり動かすと、表示が動いた 29 回のうち 9 回は逆向きだった。
慣性スクロールも、離した瞬間が更新中だと 4 回中 2 回始まらなかった。描画は更新の終わりまで待つので、位置は丸めずに進めてよい。
直した後は逆向きの動きが 0 回になり、慣性も 4 回とも続いた。

**コンソールの切り替え。** コンソールに戻った直後に別のコンソールへ移ると、bcon が DRM マスターを手放す前に切り替わり、移動先のプログラムが起動に失敗することがあった。
復帰の最後に送っていた `VT_ACKACQ` を、
[カーネルは待っている切り替えへの許可として扱う](https://github.com/torvalds/linux/blob/v6.8/drivers/tty/vt/vt_ioctl.c)。
待っている切り替えがなければ何も起きないので、送るのをやめた。
0〜300 ms 後に離れる 14 回のうち 12 回で起きていたのが 0 回になった。

### x86-64 KVM での入力とコンソールの確認

WSL2 の Ryzen 9 5950X、ゲスト Debian 13、llvmpipe (LLVM 19.1.7, 256 bits)。
`0eae2ec` の本体で次の 8 ケースが成功した。通常試験は result.json の kvm が true、
復旧試験は起動ごとに QMP で KVM が有効なことを確認した。

```sh
tests/automation/qemu/test --only wheel touchpad mouse history vt
tests/automation/qemu/test console-recovery pointer
tests/automation/qemu/test console-recovery tabs
tests/automation/qemu/test console-recovery routing
```

通常試験ではホイール、タッチパッド、マウス選択、履歴、VT 復帰を確認した。
復旧試験ではジェスチャー中断、連続クリック、タブ移動、ペインのサイズ変更、入力先などを確認した。
PNG でも行途中のスクロール、全角文字と単語の選択、タブの強調、分割線、ログイン画面を確認した。

最初の `pointer` の VT 検査は、tty2 で一般ユーザーの libseat セッションを使いながら、
起動していない bcon@tty2 の journal を調べていた。この条件では本体を修正しても失敗する。
同じゲストの tty4 に bcon@tty4 を起動し、VT を直接管理する経路の解放応答を検査するように直した。
tty2 では連続切り替え後も選択タブと文字サイズが保たれることを確認する。

tty4 から tty3 への初回の移動と、tty4 に戻って 0、50、100、200 ms の待ちを指定して再び離れる
4 回の計 5 回を調べた。同じ試験で `6cf73d2` の親 `625a6ae` は 5 回中 2 回、
`VT_RELDISP(1)` が EINVAL で失敗し、`0eae2ec` は 5 回とも解放に成功した。
慣性の強さやスワイプの操作感は実機のタッチパッドが必要なため未実施。

**`7917356` での再確認。** スワイプ、履歴の画素単位スクロール、描画タイミングの変更後に、
同じ x86-64 KVM 環境で上記の 8 ケースを再実行し、すべて成功した。
通常試験の result.json で対象コミット、dirty が false、kvm が true であることを確認した。
復旧試験も各起動時に QMP で KVM を確認した。

| 試験 | 結果 | 確認した内容 |
|---|---|---|
| wheel、touchpad、mouse、history、vt | 5 件成功 | 行途中のスクロール、全角文字の選択、履歴移動、VT 復帰 |
| pointer | 12 項目成功 | スワイプとピンチの中断、連続クリック、VT 連続切り替え後のタブと文字サイズ |
| tabs | 6 項目成功 | 並べ替え、横スクロール、タブを閉じた後の選択 |
| routing | 13 項目成功 | ペイン間の入力先、ドラッグ、分割線の移動、ポインターの再接続 |

tty4 のサービスログで解放成功 5 回、応答失敗 0 回を確認した。
PNG でもスクロール途中の行、文字と単語の選択、ログイン画面、タブの強調、分割線を確認した。
この再試験は機能確認で、物理ディスプレイの表示遅延や実機タッチパッドの操作感は未実施。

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

## 操作感の候補

コンポジター、端末、libinput、GTK のほか、[casty](https://github.com/sanohiro/casty/blob/main/docs/oss-references.md) と
[tonari](https://github.com/sanohiro/tonari-shell/blob/main/src/editor/input.rs) の入力処理、クラウドゲームのクライアントを読んだ。

### 6. キーを離したらすぐ止まる

bcon は一定の間隔でキーリピートを送る。アプリの処理が追いつかないと未処理の入力がたまり、
キーを離した後もカーソルが動き続ける。

Linux では、bcon が開いた PTY の反対側に `FIONREAD` を使うと、アプリがまだ読んでいないバイト数が分かる。
未読があるときだけリピートを送らない処理を Python で模擬した。30 ms 間隔で 1.5 秒押し続け、
1 文字の処理時間を変えて離した後の動きを数えた。前述の VM で各 1 回。

| 1 文字の処理 | すべて送る | 未読があれば送らない |
| --- | ---: | ---: |
| 10 ms | 0 文字 | 0 文字 |
| 40 ms | 14 文字、567 ms | 1 文字、21 ms |
| 60 ms | 26 文字、1565 ms | 1 文字、47 ms |

見送るのはリピートだけで、最初の押下と解放は必ず送る。
[Moonlight Web](https://github.com/linckosz/moonlight-web/blob/bc508449abdbcc1ae1a7d3fbf3339443d7328939/backend/native-host/src/core/InputAdmit.h#L32-L68) も押し始めとリピートを区別し、
[Moonlight](https://github.com/moonlight-stream/moonlight-common-c/blob/master/src/InputStream.c) は連続する移動をまとめても、押下と解放はまとめない。
casty は、処理が詰まって古くなったホイール入力を捨てる。bcon のホイール報告にも同じ判定を使える。

- 効くのは、アプリが 1 文字ずつ読む場合。先に全部読んで内部にためるアプリでは未読が 0 になる。
  Vim、Neovim、less、tmux の中で実際にどうなるかを先に測る。
- 行単位で読むモードでは、改行まで未読が 0 と報告される。
- 反対側は [`TIOCGPTPEER`](https://man7.org/linux/man-pages/man2/TIOCGPTPEER.2const.html) で開ける。開いたままにすると、アプリ側がすべて閉じたことを検出できなくなる。確認のたびに閉じる。

### 7. 指を離した後の慣性スクロール

bcon の履歴は 2 本指の動きに画素単位で追従するが、指を離すと最寄りの行に揃えて止まる。
libinput は慣性を付けず、[受け取る側での実装を求めている](https://wayland.freedesktop.org/libinput/doc/latest/scrolling.html)。

| 実装 | 方法 |
| --- | --- |
| [kitty](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/glfw/momentum-scroll.c#L129) | 直近 150 ms の移動を、新しいものほど重くして平均する。8 ms ごとに 0.96 倍に減速する |
| [GTK](https://gitlab.gnome.org/GNOME/gtk/-/blob/main/gtk/gtkkineticscrolling.c) | 直近 150 ms の速度から、経過時間の指数関数で位置を求める。惰性中にもう一度はじくと加速する |
| [Ghostty (Linux)](https://github.com/ghostty-org/ghostty/blob/4ec11bdae3f03915107a4903ec0b3ad8e9725e1f/src/apprt/gtk/class/surface_scrolled_window.zig#L72) | GTK の慣性を無効にしている |
| [Chromium](https://github.com/chromium/chromium/blob/main/ui/events/gestures/fling_curve.cc) | 指数関数の減速に一定の減速を足し、決まった時間で止める。[quill](https://github.com/shinycake/quill/pull/1668) も同じ曲線を使う |

描画が遅れても進む距離が変わらないよう、経過時間から位置を求める。
止まる位置を先に行の境界に合わせれば、最後に行へ揃えるときの小さな跳ねもなくせる。

指を離したときの速さごとに、進む行数と止まるまでの時間を計算した。1 行は 15 単位で、各実装の定数をそのまま当てはめた。
kitty は 8 ms ごとに移動が届く場合の近似。

| 離したときの速さ | GTK | kitty | Chromium |
| --- | ---: | ---: | ---: |
| 毎秒 20 行 | 5.0 行、2.00 秒 | 3.0 行、0.31 秒 | 2.3 行、0.27 秒 |
| 毎秒 60 行 | 15.0 行、2.28 秒 | 10.7 行、0.53 秒 | 10.5 行、0.49 秒 |
| 毎秒 150 行 | 37.5 行、2.51 秒 | 28.0 行、0.70 秒 | 32.3 行、0.71 秒 |

GTK の曲線は最後の 1 行に約 1.6 秒かけ、行が半端な位置にとどまる時間が長い。1 秒以内に止まる Chromium の曲線から始める。

動き方と同じくらい、止まり方が大切になる。

- 指を置いたら止める。kitty は[静止を表すジェスチャー](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/glfw/wl_init.c#L782)を使う。libinput の
  [hold](https://wayland.freedesktop.org/libinput/doc/latest/gestures.html) は bcon では未処理。
- キー、クリック、ペインやタブの切り替え、履歴の端で止める。キーを押したときは、止めてから文字を送る。
- 別のペインや代替画面には続きを送らない。kitty は[開始時の対象と照合する](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/kitty/mouse.c#L2675)。
- 指を止めてから離したときは始めない。quill は 50 ms 以上の静止で慣性を付けない。
- 短い移動では始めない。kitty は[合計 10 を超える移動](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/glfw/momentum-scroll.c#L212)が条件。

まず履歴だけで試す。Vim などのアプリに慣性を送ると、処理が遅いときに行き過ぎるため、候補 6 の判定が前提になる。

### 8. 3 本指のタブ切り替えを速さでも判定する

bcon は横に 50 を超えて動いたかどうかだけを、指を離した時点で判定する。素早く短くはじいても切り替わらず、
途中で止めて考え直しても、50 を超えていれば切り替わる。

[niri](https://github.com/niri-wm/niri/blob/3f60840880056a66f33aba950c3b2d46b3351ded/src/input/swipe_tracker.rs#L69) と [GNOME Shell](https://gitlab.gnome.org/GNOME/gnome-shell/-/blob/main/js/ui/swipeTracker.js) は直近 150 ms の速度も使う。
niri は減速して止まる位置を予測し、[離す直前に止まっていた時間](https://github.com/niri-wm/niri/blob/3f60840880056a66f33aba950c3b2d46b3351ded/src/layout/monitor.rs#L2060)も速度に含める。変更は小さい。
指に合わせてタブを横に動かす表示は、2 つのタブを同時に描く必要があるので別に考える。

### 9. ダブルクリックの条件を緩める

bcon は 300 ms 以内で、同じセルの中に限る。セルの境目では、1 画素ずれただけでダブルクリックにならない。

| 実装 | 間隔 | 許すずれ |
| --- | --- | --- |
| bcon | 300 ms | 同じセルの中 |
| [kitty](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/kitty/mouse.c#L789) | システムの設定。なければ 500 ms | セルの高さの半分 |
| [Alacritty](https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/alacritty/src/input/mod.rs#L71) | 400 ms | 未確認 |

[高齢者と若者のダブルクリックを比べた研究](https://centaur.reading.ac.uk/1118/)では、失敗のうち 2 回の間に動いたものが
若者で 81%、高齢者で 68% を占め、時間切れは少なかった。著者は許容するずれを 5 画素から 15 画素に広げる案を挙げている。
成功したときの間隔は平均で 152 ms と 234 ms だった。

直す効果が大きいのは間隔よりずれの方。セルの高さの半分まで許し、間隔は 400 ms にする。選択する単語は最初に押したセルで決める。
間隔を延ばしすぎると、別々のつもりの 2 回のクリックが 1 組に数えられやすくなる。

### 10. 高分解能ホイールで画素単位に動かす

1 段を細かく分けて報告するマウスでも、bcon の履歴は 1 行ずつ動く。
kitty は[ホイールの端数も画素単位で反映する](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/kitty/mouse.c#L2664)。2 本指スクロールの描画を使えるが、
ホイールには終わりの通知がないため、止まったと見なして行に揃える時間を決める必要がある。

### 11. 半画面ずつの移動をなめらかにする

`Shift+PageUp` などで履歴を半画面動かすと、bcon は一瞬で切り替える。どの行がどこへ動いたかを目で追えない。

[20 人で 0、100、300、500 ms のアニメーションを比べた研究](https://www.cs.umd.edu/hcil/trs/2004-14/2004-14.html)では、
音読の誤りが最大 54% 減り、時間も 300 ms で 3.1% 縮んだ。目印の少ない文書ほど効果が大きく、端末のログに近い。
20 人中 18 人が、普段のアプリでも有効にすると答えた。矢印キーで動かす実験なので、半画面の移動でも同じとは限らない。

最初のフレームから動かし、100〜300 ms で比べる。押し続けたときや次のキーが来たときは、すぐ目的の位置へ進める。

### 研究から決めた調整の方針

| 分かっていること | bcon での扱い |
| --- | --- |
| 慣性は止めやすさで評価が変わる。[減速する慣性](https://users.aalto.fi/~luceroa1/publications/2008/aliakseyeu08_flick.pdf)はペン操作の比較で最も好まれず、[自分で減速を調整できる方式](https://hal-imt.archives-ouvertes.fr/hal-00705430)は通常のフリックより好まれた | 指を置いた次のフレームで止める。滑る距離より先に、止まり方を仕上げる |
| 長い文書では、何度もはじく操作が負担になる。[文書の長さに応じて移動量を増やす方式](https://doi.org/10.1145/2207676.2207714)は速く、好まれた | 同じ方向に続けてはじいたら速度を足す。履歴の長さに応じた増量は、それで足りないときに試す |
| [間接的なタッチ操作で気づく遅れ](https://bibtex.github.io/CHI-2015-DeberJFW.html)の平均は、ドラッグで 55 ms、タップで 96 ms。すでに遅れがある状態でも、8.3 ms の短縮に気づくことがある | 2 本指スクロールは 55 ms を十分に下回ることを目標にし、1 フレームの短縮にも意味があると考える |
| [遅れが ±50 ms ばらつく](https://epub.uni-regensburg.de/78952/)と、静止した的を選ぶ時間がわずかに延びる | 中央値だけでなく p95 と、フレームごとの移動量の揃い方も見る |
| [打鍵の長さ](https://era.ed.ac.uk/bitstreams/fd373214-6613-4dde-abeb-cb96ffb8d110/download)は、障害のない比較グループで平均約 83 ms、最長でも約 167 ms。リピート開始を 200 ms にすると 10 人中 4 人に誤ったリピートが出た | 今の 400 ms には余裕がある。変えない |

ペンやタッチ画面、古い機器の実験も含むため、数値はそのまま正解とはせず、出発点にする。
2 本指スクロールの減速の強さと心地よさを直接比べた研究は見つからなかった。

試作は仮想タッチパッドで同じ動きを繰り返し、次の項目を確かめてから渡す。

- 指を置いてから止まるまでのフレーム数と、その間に動いた量
- 減速中に速さが増えたり、最後に跳ねたりしないか
- ゆっくり動かしたときや、止めてから離したときに滑らないか
- 続けてはじいたときの加速と、逆向きに動かしたときの切り替え

その後、減速の強さを変えた 2〜3 種類を実機のタッチパッドで比べてもらう。慣性は設定で無効にもできるようにする。

### すでに対応しているもの

| 項目 | bcon の動作 |
| --- | --- |
| 最初の反応 | アプリへの 2 本指スクロールは、半行分の移動で最初の 1 回を送る |
| 斜めの揺れ | libinput の補正に加え、縦より小さい横の動きを除く。casty の `WheelAxis` も同じ問題を扱う |
| 端数の持ち越し | 機器、操作、ペインが変わると捨て、別の相手に混ざらない |
| キーリピート | 400 ms 後に 30 ms 間隔。niri の既定は 600 ms 後に毎秒 25 回。遅れたときも周期を保ち、まとめて送らない |

### 設定の確認が必要なもの

`natural_scroll` はコード上の説明ではタッチパッド用だが、対応するすべての機器に適用している。
libinput は[通常のマウスにもこの設定を用意する](https://gitlab.freedesktop.org/libinput/libinput/-/blob/030755f59ad359c99d9b664f861026b572544232/src/evdev-fallback.c#L1878)ので、マウスのホイールも逆になるはず。niri は機器の種類ごとに設定を分けている。
実機で確かめて直す。マウスを対象から外すか設定を分けるかは、そのときに決める。

### クラウドゲームと Gamescope

速さに効く考え方は候補 1 と 2 に重なる。[Moonlight Qt](https://github.com/moonlight-stream/moonlight-qt/blob/master/app/streaming/video/ffmpeg-renderers/pacer/pacer.cpp) は表示待ちと描画のスレッドの優先度を上げ、
描画できる状態になってから使うフレームを選ぶ。Gamescope の表示時刻の予測は候補 2 の表に入れた。
Gamescope が libinput を直接読む処理は値を渡すだけで、操作感の調整はなかった。[以前の調査](../docs/gamescope.ja.md)も参照。

## 効果が限られる候補

| 候補 | 根拠と見込み |
| --- | --- |
| GPU の優先度を上げる（実機待ち） | [wlroots](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/master/render/egl.c) と [KWin](https://github.com/KDE/kwin/blob/master/src/opengl/eglcontext.cpp) は `EGL_IMG_context_priority` で高優先度を求める。bcon は未使用。同じ GPU で計算や動画処理が動くときに効く可能性がある |
| CPU が混んでいるときの IME | 1 打鍵で dbus-daemon と fcitx5 を往復するため、候補 1 だけでは速くならない。負荷中の往復時間を測ってから決める |
| IME を許可するか調べる処理（見送り） | キーごとに `/proc` の全プロセスを調べる。同じ走査を C で再現すると、141 プロセスで平均 0.09〜0.10 ms、541 プロセスで 0.23〜0.25 ms。変換中は返答を受けたときにも走る |
| 押した時刻からリピートを数える（見送り） | bcon は処理した時刻から数えるので、描画で待たされた分だけ始まりが遅れる。libinput の時刻を使えば揃う |
| アプリの画素単位スクロール | kitty の開発版に、[細かいスクロール量の報告](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/docs/misc-protocol.rst)と[領域をずらす命令](https://github.com/kovidgoyal/kitty/blob/7181daf8633faf1ea088cc0fd5dd576e8df8c176/docs/smooth-scrolling-protocol.rst)がある。アプリ側の対応が要るので、普及を待つ |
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
| 描画の直前に入力をもう一度読む | [以前の試作](../docs/performance.md#what-changed-1)で、スクロール中の打鍵が 24.5〜24.9 ms に延びたため外した。tonari は重い補完を始める前に未処理の入力を確認する。考え方は近いが、bcon では効果が出なかった |
| ポインターの動きの予測 | [Android](https://android.googlesource.com/platform/frameworks/native/+/android-14.0.0_r1/libs/input/InputTransport.cpp#1153) は移動を補正するために 5 ms 遅らせる。bcon のカーソルはフレームを待たずに動く |

## 進める順番

1. 優先度。CPU 負荷中の打鍵に加え、大量出力の所要時間と CPU 1 個の環境を比べる。
2. キーを離した後の行き過ぎ。実際のアプリで未読が残るかを測り、残るならリピートとホイールに判定を入れる。
3. IME のフレーム数を数え、2 回描いていれば起こし方を直す。
4. タブ切り替えの速さの判定、ダブルクリックの条件、`natural_scroll` の対象。どれも変更が小さい。
5. 待ち時間の精度を上げてから、描画を遅らせる案を試す。vkms の 60 Hz で、描画が軽い条件と重い条件の両方を見る。
6. 履歴の慣性スクロール。続けて高分解能ホイールと半画面の移動。描画の間隔が揃っているほど滑らかに見えるので、5 の後にする。
7. GPU の優先度と、負荷中の IME を測る。
8. 即時の切り替えと可変リフレッシュレートは、実機の画面で確かめる。

5 の最終判断にも実機が要る。virtio には表示周期がなく、vkms はソフトウェア描画になるため、
GPU で速く描いて一定の周期で表示する条件は、どちらの環境でも再現できていない。
