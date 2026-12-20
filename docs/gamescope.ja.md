# gamescope の表示と入力を bcon に照らして調べた結果

2026-12-19。対象は [ValveSoftware/gamescope の 87b52b0](https://github.com/ValveSoftware/gamescope/tree/87b52b06af91aaf5339264a437ea97f070793c7e)。bcon の比較開始点は `9c645bc`。Linux の直接出力を中心に、ネストした Wayland、SDL、仮想入力との差も確認した。gamescope はクライアントが描いた面を受け取る。bcon は文字や画像を生成するところから担当する。共通するのは座標、合成、表示完了、操作の対象を決める処理である。

## 1. サンプリングから画面端まで

- [bind_all_layers](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/rendervulkan.cpp#L4214) は等倍を含む条件でサンプラーを選び、[sampleLayerEx](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/shaders/composite.h#L182) は変換した座標とテクスチャの範囲を調べる。bcon の Kitty ではテクスチャの内側にも切り出し境界がある。GL の CLAMP_TO_EDGE だけではそこを越えて隣の色が入る。
- [画像シェーダー](../src/gpu/image_renderer.rs) で補間の中心を指定領域の最初と最後の画素中心に制限した。画面に見えている断片で制限すると、スクロールや Unicode プレースホルダーのセル境界に継ぎ目ができる。元の切り出し領域でまとめ、タイルは画像全体を参照する。テクスチャを切り出して複製する必要はない。
- [文字](../src/gpu/shader.rs) と同様、絵文字、画像、角丸 UI の座標も highp に統一した。半精度では 2048 を越えると隣り合う整数をすべて表せない。llvmpipe で実機の精度差は判定できない。
- [描画順と画面外判定](../src/main.rs) を再確認すると、既存の可視判定がオフセットを考慮していても、文字の前後で別々に行う描画が残りの数画素を捨てていた。上下の描画で同じ処理を使い、[履歴からの破棄](../src/terminal/grid.rs) とも covered_rows を揃えた。文字の前後関係と同じ z の順序は維持した。
- [FSR、NIS、SGSR、ぼかしの各パス](https://github.com/ValveSoftware/gamescope/tree/87b52b06af91aaf5339264a437ea97f070793c7e/src/shaders) は低解像度の面を拡大する用途が中心。bcon はフォントを出力サイズで描ける。全画面の鮮鋭化を加えると細線や LCD の色にまで作用するため採用しない。通常画像の縮小や動画の補間方式にも一律の変更を加えない。

## 2. 透明度、文字、色

[BlendLayer](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/shaders/alphamode.h) は乗算済みの色とストレートカラーを区別している。これを手掛かりに [絵文字の入力](../src/font/emoji.rs) から [GPU の合成](../src/gpu/emoji_renderer.rs) まで追跡した。

| 入力 | 変更前の問題 | 変更後 |
|---|---|---|
| PNG | 透明画素の RGB も Lanczos の計算に参加する | 透明度を RGB に掛けてからサイズを変える |
| COLR v0 | 合成済みの縁に GPU で再度透明度が掛かる | サイズ変更後にストレートカラーへ戻す |
| COLR v1 | サイズ変更前に乗算を解除していた | 他の入力と同じ段階で解除する |

アトラスに格納する時点の形式を揃えた。既存の sRGB テクスチャ、絵文字の彩度、文字のヒンティング、フォント選択は維持した。通常の Kitty 動画を毎フレーム CPU で同様に変換すると全画素の処理が増える。ここでの変更は絵文字の登録時だけに限定した。

[色変換](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/color_helpers.cpp)、[出力 LUT の選択](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L4276)、[スクリーンショット](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L3847)、[PipeWire](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/pipewire.cpp) も確認した。HDR や 10 bit への変更にはパネル、KMS、画面取得までの色の一致を確認する必要がある。bcon の通常の SDR パレットを変える根拠は得られなかった。[画面取得](../src/screenshot.rs) は利用者の要求時だけ行うので、常時の録画用バッファも追加しない。

## 3. 入力とフォーカス

- [wlserver](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/wlserver.cpp#L374) のキーボードグループ、[フォーカス移動時のキーと修飾状態](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/wlserver.cpp#L3282)、[IME](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/ime.cpp) を追った。bcon は [libinput と XKB](../src/input/evdev.rs) を使い、複数キーボードの最初の押下と最後の解放を処理する。押したキーの所有者、リピート、IME の送り先はペイン切り替えをまたぐ。フォーカスを得たアプリへキーを再送すると二重入力になり得るため、既存の所有者管理を保つ。
- キーとマウスの境界に欠落があった。bcon は Ctrl と Shift をローカル操作に使い、[アプリ向けの報告](../src/terminal/mod.rs) に反映していなかった。[xterm のマウス仕様](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h2-Mouse-Tracking) に合わせて Shift 4、Alt 8、Ctrl 16 を加える。マウス移動の重複判定にも含める。Ctrl＋左クリックはリンクを優先し、リンク外では追跡中のアプリへ送る。Shift による選択と中ボタンの貼り付けは維持した。
- [直接入力の補助経路](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/LibInputHandler.cpp)、[Wayland の軸イベント](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/WaylandBackend.cpp#L3265)、[SDL](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/SDLBackend.cpp#L737)、[仮想入力](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/InputEmulation.cpp) を比較した。高精度ホイールは v120 単位で蓄積できる。bcon にはすでに軸、デバイス、ペイン別の端数管理がある。まとめて送り直すと途中の修飾キーやクリックとの順序が変わる。指の停止、部分行の履歴、スワイプとピンチのキャンセルを保持する。
- [入力先と表示対象の選択](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L5112)、[ウィンドウの位置](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/focus_placement.h)、[ポインター制約](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/wlserver.cpp#L3582) を [タブとペイン](../src/pane/tab.rs) と照合した。通知、ズーム、ドラッグ中の解放、カーソル形状、非表示タブの画像更新を確認した。bcon は分割矩形を管理でき、ゲーム用の相対ポインター固定や自動ワープを追加する必要はない。

## 4. 表示のタイミングと GPU

[DRM の完了処理](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L937) は vblank の連番と時刻を別々に読む。更新を送らなかった周期も連番に含まれる。bcon の [計測](../src/latency.rs) にも両方が残るので、[スクロールの集計](../tests/automation/qemu/compare.py) に以下を追加した。通常起動時の計測処理は増えない。

- `scroll_flip_p95_ms` は隣接する KMS 時刻の差の95パーセンタイル。時刻がゼロや逆行の場合は出さない。
- `scroll_scanout_hz` は同一出力で 500 ms 以上観測できたときの連番の増分を経過秒で割った値。32 bit の一周を扱い、カウンター停止や通常のリセットを除外する。出力変更をまたぐログは対象外。ゲスト側のイベント処理時刻と KMS 時刻は引き算しない。

| 調査した経路 | bcon での判断 |
|---|---|
| [固定リフレッシュと VRR の起床予測](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/vblankmanager.cpp#L139)、[FIFO と表示待ち](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L8845)、[表示時刻の通知](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/WaylandServer/SwapchainTiming.h) | 描画時間の急増には速く、減少にはゆっくり追従する設計は連続描画向き。単発のキー入力を次回の予測時刻まで寝かせる理由はない。現状は連続した複数行出力だけを期限付きで束ね、入力で待機を抜ける。 |
| [直接表示、部分合成、全面合成](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L5161) | [動画の候補判定](../src/drm/video.rs) は等倍、画面内、不透明、回転なし等を限定し、前面、背面、直接表示を選ぶ。切り出しや透過を無条件で KMS に渡すと GL と表示が変わる。 |
| [失敗した面配置の記録](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L3720) | [atomic](../src/drm/atomic.rs) は TEST_ONLY のレイアウト失敗だけを最大8件記録する。[scanout](../src/drm/scanout.rs) は一時的な失敗の再試行を分けている。重複したキャッシュは不要。 |
| [バッファの所有権](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/BufferMemo.cpp)、[フェンス](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/commit.cpp)、[同期点](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Timeline.cpp) | bcon は GBM バッファを表示完了まで保持し、解放フェンスやタイムアウト時の復帰経路を持つ。GPU 処理が終わる前の再利用は避ける。外部 Wayland クライアント用の同期プロトコルは不要。 |
| [パイプライン生成](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/rendervulkan.cpp#L1239)、[合成バッファの再利用](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L5275) | bcon は GLES プログラム、字形アトラス、行単位の差分、退避 FBO、置換画像の先行アップロードを持つ。Vulkan への移行や全組合せの事前コンパイルを支持する計測結果はない。 |
| [カーソルの再描画](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L11756)、[入力の待機](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/waitable.h)、[スリープ復帰](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/logind_sleep.cpp) | [ハードウェアカーソル](../src/drm/cursor.rs) は連続移動の最後の位置だけを表示し、失敗時にはソフトウェアに戻る。アプリへの移動報告は別管理。VT の所有権を持たない間まで画面を制御する機能や専用の常駐入力スレッドは加えない。 |

## 検証と再調査の条件

1. [ゲストの画面検査](../tests/automation/qemu/run.py) で、3×3 の中央の緑だけを 60×40 に拡大。旧版では183色になり左上が RGB(189,66,0)、修正後は2,400画素とも RGB(0,255,0)。別のケースでは1行高の画像を7画素下げ、1行スクロールした後の上端を検査。消えていた60×7の赤い帯が残った。
2. マウス追跡中のアプリが受け取る SGR 値は、Ctrl＋左が欠落から16、Alt＋右が2から10、Ctrl＋ホイール上が64から80になった。押下と解放、通常クリック、リンク、ペイン切り替え、タッチパッドも確認した。
3. 半透明の赤のアトラス値は (128,0,0,128) から (255,0,0,128) になった。透明な青の隣で赤を拡大しても青が混ざらないことも検査した。Rust の通常テストは468件と統合1件。別途 Noto COLRv1 と Mesa のオフスクリーン描画、QEMU 用 Python 49件が成功した。
4. QEMU/KVM と llvmpipe で標準60件が成功。Unicode 18 の幅は1,529件で差なし。その後の絵文字変更については unicode、wide-cursor、sixel、ime、sized-text を再実行し成功。日本語、旗、ハート、結合絵文字の比較で位置ずれは見られなかった。
5. `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only scroll` で部分描画と全面再描画が一致した。今回の118件では間隔の p95 は20.277 ms、連番はすべてゼロなので Hz は出していない。これは診断機能の動作確認であり、改善率や入力遅延を示す測定ではない。

調査範囲は両者に共通する表示・入力経路。gamescope の実行速度、物理パネルの色や残像、VRR、実機のキー押下から発光までの時間は測っていない。今後は実機で特定の周期に生じる遅れ、特定 GPU の面配置失敗、色の相違などの再現例が出たときに該当箇所を再調査する。

## 最適化の再調査

gamescope の変更履歴も追い、前回の描画結果を使える条件、入力が来ても表示が変わらない場合、処理完了を待つ場所を見直した。以下の数値は bcon の QEMU/KVM ゲストでの記録で、各行の測定区間は異なる。

### 取り入れた変更

- [背景の再利用](https://github.com/ValveSoftware/gamescope/commit/897a9e6bece18738cfa17ca7ba37c814ddc411b7)と[画面サイズ変更時の補正](https://github.com/ValveSoftware/gamescope/commit/38a80b466dcbdd811997838d5370c2dc171668d1)を参考に、[KMS の画像準備](../src/drm/scanout.rs)で、表示を終えたバッファの領域、画像の世代、コマが一致すれば再転送を省く。追加の画像バッファは確保しない。非表示コマの編集やコマ削除を追跡し、転送途中で透過を検出した場合は書きかけの内容を再利用しない。同じ透過画像の再試行も抑え、8回中1回だけ転送を試みることを確認した。
- [カーソルの更新頻度](https://github.com/ValveSoftware/gamescope/commit/c8fecc6cbeb626a0a1a7b8c1e3a227efded696bc)を検討し、[入力処理](../src/main.rs)で同じ画素に留まる移動を表示処理から除外した。アプリへの報告、選択、非表示からの復帰は個別に処理する。右端で外側への移動250回に対するカーソル移動要求は250回から0回になり、逆向きでは100回の更新を確認した。負荷試験は各区間で同じ位置に戻るよう往復数を修正した。
- [非同期の待機](https://github.com/ValveSoftware/gamescope/commit/e0ad8beda8e5a726ffe8f36e7e80399bc0961078)を手がかりに、Kitty の通常ファイルと一時ファイルを読み終えた時点でイベントループを起こすようにした。ペインごとの順序と5秒の期限を維持し、通知用ソケットを確保できない場合は従来の4 ms 間隔で確認する。

### 再現方法と範囲

- `tests/automation/qemu/test kms --vkms <vkms.ko>` で1024×768の画面に960×704の2コマを交互に表示。強制転送と再利用を各16回測った。準備時間の中央値は前面で339.95 → 0.11 µs、背面で266.44 → 0.17 µs。表示待ちは含まない。毎回違う映像には同じ効果を期待できない。字幕の追加と消去、GL との画素一致も確認した。
- `tests/automation/qemu/test pointer-latency` で移動要求を集計。`console-recovery pointer` と `console-recovery cursor` でドラッグ順序、タッチパッド、ホイール、ソフトウェアカーソルへの切り替えを確認した。
- `tests/automation/qemu/test --only kitty-shm` のうち、1×1 RGB の通常ファイルを32回送り、ゲスト内で返信までを測定。デバッグビルドの中央値は4.64 → 0.27 ms、p95 は4.95 → 0.59 ms。変更後の標準テスト実行時は中央値0.76 ms、p95 は1.19 ms。ホスト負荷は一定でなく、共有メモリ転送や画面の表示完了は測っていない。

通常の操作も `tests/automation/qemu/compare --term bcon --only latency typing click scroll flood mixed` で前後各1回比較した。単位は ms。

| 操作 | 中央値 変更前 → 後 | p95 変更前 → 後 |
| --- | --- | --- |
| キー入力 | 11.57 → 12.54 | 13.31 → 13.83 |
| 負荷中の打鍵 | 13.01 → 13.52 | 19.20 → 14.65 |
| クリック | 13.02 → 13.66 | 14.22 → 14.46 |

中央値は3項目ともわずかに増え、p95 の傾向は分かれた。各1回のため一般的な入力応答への影響は判断できない。両方ともスクロールは120更新で全面再描画と画素が一致した。QEMU 標準60件、Unicode 幅1,529件、Rust 通常470件と統合1件、Python 49件も成功した。

### 今回見送った変更

VKMS の単独プローブで、コピーを PRIME 共有に変えると48回の送信時間中央値が761 → 443.5 µs になった。完了までは16.627 → 16.628 ms。送信元からバッファと同期情報を受け取れる経路が必要で、mpv の通常の端末出力には適用していない。

[固定周期での早期起床](https://github.com/ValveSoftware/gamescope/commit/055902caf13dd24cc2719882bd63244152cada0b)は、物理 CPU の省電力状態からの復帰遅延が問題になる場合に検討する。今回の仮想出力は VRR 非対応。[以前の起床予測実験](performance.md#drm-trial-results)では負荷中の打鍵の p95 が20.89 → 28.67 ms に悪化しており、キー入力を待たせる制御やアイドル中の追加起床は導入しなかった。

## 画像の一部を繰り返し更新する場合

[gamescope の Xwayland 部分描画対応](https://github.com/ValveSoftware/gamescope/commit/0e590c755e79c23607378495d10ceb4308b01a59)では、合成できなかった変更領域を次回に持ち越す。[合成処理](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L9257-L9330)はベース画像を全面コピーしてから、[変更領域をまとめて転送する](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/rendervulkan.cpp#L1889-L1901)。

bcon は完成した Kitty 画像を CPU 側に持っている。例えば A → B → C と編集して B を表示中に A のバッファが戻ってきたら、A → B と B → C の両方の編集を含む矩形を C から一度だけ書き込める。B → C の部分しか書かないと最初の編集が消える。

- [画像の履歴](../src/terminal/mod.rs)には直近2件の編集前後の世代、コマ番号、矩形だけを保持する。編集が途切れた場合や矩形が全面を覆うときは全面転送する。GL でも同じ判定を使い、同期更新中の2回の編集をまとめる。
- [KMS の準備](../src/drm/scanout.rs)では同じ配置で表示を終えたバッファだけを対象とする。[画素の変換](../src/drm/video.rs)では転送元と転送先の行間隔を別々に扱う。転送中に透過を検出すると再利用の対象から外し、GL に戻す。
- 960×704の全面なら2,703,360バイト、64×40の矩形なら10,240バイトを変換する。カーネルへの dirty 通知は従来通り全面で、ドライバー内部の転送量やパネルの更新領域は測っていない。

`tests/automation/qemu/test kms --vkms <vkms.ko>` で同じ表示済みバッファに全面と部分を交互に各16回書いた。各条件を8回ずつ ABBA 順に実行。DMA 同期と dirty 通知を含み、ページフリップや表示待ちは含まない。数値は中央値で単位は µs。

| 配置 | 1回目 全面 → 部分 | 2回目 全面 → 部分 | 3回目 全面 → 部分 |
| --- | --- | --- | --- |
| 画像が前面 | 109.45 → 2.11 | 83.34 → 1.50 | 81.84 → 1.59 |
| 画像が背面 | 57.48 → 1.47 | 89.15 → 1.54 | 97.04 → 1.52 |

別に[実際の bcon を操作](../tests/automation/qemu/kms.py)し、1000×500の画像上で離れた3か所を順次編集した。画像用の2枚のバッファが交互に表示され、文字用の面は固定された。右下の18×7画素を透明にすると GL 合成になり、不透明に戻すと2面に復帰した。各段階で全50万画素が期待値に一致した。GL の同期更新では離れた2か所の編集と既存の矩形の重なりを検査した。

前後各1回の通常操作の比較では、中央値と p95 がキー入力で12.36 / 13.30 → 12.23 / 13.76 ms、負荷中の打鍵で13.63 / 19.40 → 13.73 / 19.73 ms、クリックで13.65 / 14.33 → 13.64 / 14.30 ms。大量出力の解析は2.35 → 2.50 ms、混合負荷後の RSS は155,592 → 151,308 KiB。両方ともスクロール120更新で全面再描画と画素が一致した。この比較から入力応答やメモリ消費の改善は判断できない。

## 表示が変わらないときの処理

gamescope の[表示する面ごとの更新判定](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L8889-L8936)と[同じ内容の再送を省く処理](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L3191)を手がかりに、端末内部の状態変化だけでフレームを送っていた箇所を調べた。

`BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe` で各100回の応答と、その後100 ms の表示完了を記録した。変更前の bcon でも同じ追加シナリオを実行した。回数はゲストの負荷とまとめて処理される入力の数で変わる。

| 操作 | 変更前 | 変更後 |
| --- | ---: | ---: |
| 隠した文字カーソルを移動。改行、逆方向の移動と同期更新を含む | 66 | 0 |
| 表示時間ゼロの先頭コマと表示時間10 ms の1コマを無限ループ | 10 | 0 |

- [制御列](../src/terminal/parser.rs)は文字カーソルを隠していても位置を更新する。スクロール領域の端で実際に行が動いた場合や、IME の変換中の文字や候補の位置が変わった場合は描画する。
- [画像タイマー](../src/terminal/mod.rs)は無限ループで別のコマを表示できるまで休止する。コマや表示時間の変更で再開する。有限ループは回数を進め、読み込み中は最後のコマへ進める。表示停止中の端末ではアニメーションの期限を設定しない。
- 非表示のペインでも検索は完了まで進める。結果と再描画に必要な情報を保持し、表示中の別ペインのためにフレームを送らない。
- [メインループ](../src/main.rs)は、唯一表示されているペインが同期更新中なら、描画の要求を終了時または期限まで保留する。分割中の他のペインは引き続き更新できる。

さらに、カーソルを隠し、エコーを無効にして点滅周期をまたぐキー入力を試した。2回目の入力で点滅をリセットしただけで1回描画していた。点滅のタイマーと打鍵時に同じ可視条件を使うよう修正した。`BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only keys probe` でこの区間と上記を含む全12種類のプローブがそれぞれ0回となり、通常のキー列とマウス座標も一致した。

### マウスポインターと同期処理

[gamescope のカーソル画像更新](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/steamcompmgr.cpp#L2208-L2246)は出力と画像の世代を確認する。bcon の [OSC 22 のポインター](../src/drm/cursor.rs)は絵柄が5種類に限られる。出力の初期化時には十字だけを作り、残りは初めて要求されたときに作る。切り替えは同じ位置でバッファを差し替える。カーソルの破棄時にまとめて解放する。

VKMS で5種類を2周させると、起動時を含めた確保は11回から5回に減った。2周目の追加確保はゼロ。10枚とも変更前と全画素が一致し、位置も文字面と画像面の ID も変わらなかった。全種類が使われた場合、以前より4枚多く保持する。ARGB の画素データで64×64なら計64 KiB 増、今回の256×256なら計1 MiB 増となる。

[gamescope での IN_FENCE_FD の扱い](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/Backends/DRMBackend.cpp#L3972-L3994)を調べ、[bcon の atomic 提出](../src/drm/atomic.rs)では実際に使う面のプロパティと TEST_ONLY の結果が判明してから GPU の同期用ファイルを作るようにした。VKMS で入力プロパティがない場合を模擬し、拒否される領域も試した。両方とも生成関数を呼ばず、対応する面の通常の更新では同期用の記述子を提出完了まで保持する。ドライバー固有の権限エラーで同期を省く再試行は加えていない。

### 通常操作への影響

`tests/automation/qemu/compare --term bcon --only latency typing click scroll flood mixed` の前回の最終結果と今回の結果を比較した。数値は中央値 / p95 で単位は ms。

| 操作 | 変更前 | 変更後、ビルドと別ゲストも実行中 | 変更後、単独実行 |
| --- | --- | --- | --- |
| キー入力 | 12.23 / 13.76 | 13.74 / 14.75 | 12.21 / 12.87 |
| 負荷中の打鍵 | 13.73 / 19.73 | 14.78 / 21.69 | 13.74 / 19.90 |
| クリック | 13.64 / 14.30 | 14.89 / 21.59 | 13.71 / 14.18 |

いずれも120更新でスクロール結果と全面再描画が一致した。大量出力の解析は順に2.50、2.51、2.65 ms、混合負荷後の RSS は151,308、160,380、151,224 KiB。各条件1回で、通常操作の高速化や低速化を断定できない。Rust 通常474件、統合1件、QEMU 用 Python 49件、QEMU 標準60件、VKMS、カーソルのソフトウェア描画への復帰、表示復旧5ケースを確認。Unicode 18 の幅は1,529件で差なし。

### 今回の再調査の区切り

- [Vulkan のディスクリプタ管理](https://github.com/ValveSoftware/gamescope/blob/87b52b06af91aaf5339264a437ea97f070793c7e/src/rendervulkan.cpp#L1388-L1406)は GPU が参照中の資源の上書きを避けるための仕組み。bcon の GLES では文字の表示結果を保持し、字形と絵文字のアトラスには変更領域を転送している。[既存の比較](performance.md#eight-gles-rendering-experiments)も踏まえ、文字の描画命令を別途保存する仕組みは追加しなかった。
- キー入力の直前再確認や同じシェーダー設定の省略は[以前の試行](performance.md#other-short-trials)で応答改善を確認できていない。ポインターの表示をまとめても、アプリに渡すピクセル単位の移動やボタンの順序は維持する。
- 次に判断材料が必要なのは実機での VRR、深い省電力状態からの復帰、動画送信元と共有できる DMA-BUF の寿命。ゲストで測った描画回数から実機の入力遅延や消費電力の変化は推定しない。

## 離れた2か所の画像更新

先の GL 転送では、同期更新の中で左上と右下を少しずつ書き換えると、その間の変化していない画素まで毎回送っていた。1024×768 の RGBA 画像の両隅を各64×40画素だけ更新すると、外接矩形は3 MiB、2か所の合計は20 KiB になる。

[描画側](../src/gpu/image_renderer.rs)は OpenGL ES 3 以上で、直近2件の編集が転送済みの世代から連続し、分けると512 KiB 以上節約できる場合に限り、2回の `glTexSubImage2D` で送る。どちらも最新の画素を読み、行の長さはまとめて設定して転送後に戻す。予備測定では外接矩形が132×40や256×128のときに分割の効果が安定しなかったため、小さな差では従来通りまとめる。GPU 名やメーカーは判定に使わない。この段階では KMS の直接表示も従来通り。後に [wlroots の調査](wlroots.ja.md)で KMS の変換にも分割を適用した。

[オフスクリーン測定](../tests/automation/README.md#offscreen-gpu-timing)では同じ内容を外接矩形1件で通知した場合と、2件で通知して実装に判断させた場合を比較した。画像全体の描画と `glFinish` を含み、CPU 上の編集と検証は除外した。各条件56サンプル、リリースビルド3回の各百分位の中央値を µs で示す。

| 描画環境 | 外接矩形 | 1件 p50 / p95 | 2件 p50 / p95 | 実際の転送回数（2件） |
|---|---|---|---|---|
| WSL2 D3D12、RTX 4070 Ti | 132×40 | 386 / 454 | 373 / 436 | 1 |
| 同上 | 256×128 | 400 / 503 | 387 / 457 | 1 |
| 同上 | 512×384 | 504 / 1459 | 390 / 440 | 2 |
| 同上 | 1024×768 | 1090 / 1210 | 407 / 456 | 2 |
| llvmpipe | 132×40 | 1275 / 1639 | 1272 / 1520 | 1 |
| 同上 | 256×128 | 1258 / 1461 | 1282 / 1491 | 1 |
| 同上 | 512×384 | 1307 / 1465 | 1274 / 1513 | 2 |
| 同上 | 1024×768 | 1678 / 1935 | 1271 / 1443 | 2 |

全条件で描画後の全画素が CPU 上の画像と一致し、行の長さも既定値に戻った。対角の更新は両環境で短縮した。512×384 では llvmpipe の p95 が48 µs 伸びた。しきい値は各ドライバーの最適値を示すものではない。実機の走査や入力から表示までの時間はこの測定に含まない。

QEMU の通常操作も変更前後で各1回測った。キー入力の p50 / p95 は11.70 / 13.71 → 12.30 / 13.46 ms、負荷中の打鍵は12.96 / 18.78 → 13.61 / 19.58 ms、クリックは12.99 / 19.04 → 13.59 / 14.13 ms。どちらもスクロール120更新後に全面再描画と一致した。大量出力の解析は2.43 → 2.55 ms、混合負荷後の RSS は156,092 → 150,960 KiB。通常操作への影響を判断するには測定回数が足りない。

QEMU では600×300の画像を表示してから同期更新で左上と右下の20×20画素を変更した。llvmpipe と virgl（D3D12）の両方で18万画素が完全に一致した。どちらか一方を元の色に戻した画像は検査で弾かれた。

最初に試した600×400の画像は1024×768画面の4分の1を超え、KMS の直接表示の候補になる。virgl のキャプチャでは部分更新前に上端が y=8 から y=360 に移っていた。SDL の既定フレームバッファを読む試行は初期画面も取得できず、表示とキャプチャのどちらで上下が変わったかは未確定。GLES の回帰テストには直接表示の対象外になる600×300を使った。

追記：[wlroots 調査時の再検証](wlroots.ja.md)で、600×400 の上下反転はテスト側の読み出し順序に起因すると確認し、修正した。

## 2026-12-20 再調査 — 待機中の通知と入力の順序

[87b52b0 から f4e3e13 までの4コミット](https://github.com/ValveSoftware/gamescope/compare/87b52b06af91aaf5339264a437ea97f070793c7e...f4e3e13c24109a44177348c9c5db33ab89535168)では、gamescope が Wayland サーバーを専用スレッドに移した。[Lilypad のキュー](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Lilypad/Utils/CommandQueue.h#L50-L92)は処理を登録してから待機側に通知し、受信側がキューを交換してロックの外で順に実行する。通知と処理内容を分ける点を bcon に取り入れた。

- [バックグラウンド処理](../src/utils/background.rs)の結果をチャネルに渡してからソケットを閉じる。待機登録の直前に完了しても poll で検出できる。画像読み込みで使っていた方式を IME 接続とスクリーンショット保存にも適用し、この2件のために8 msごとに起きる必要をなくした。ソケットを確保できないときは従来のタイマーを使う。画像の期限と送信待ち入力の再試行間隔は維持した。
- [IME](../src/input/ime.rs)では各ペインに未読の通知がなければソケットを読まない。最初の1件で通知し、受信側がその1バイトを読んだ後、イベントを取り出す前に次の通知を許可する。これにより通知を書き込む直前に受信側が動いても再通知できる。確定文字や未処理のキーは全件を順に渡し、まとめるための待ち時間は設けない。
- [libinput](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/LibInputHandler.cpp)と SDL、Wayland の入力転送も専用スレッドを経由するようになった。bcon の通常のキーやマウスにはこの受け渡しが不要なため、直接処理を維持した。
- [垂直同期ごとに複数ウィンドウの通知をまとめる処理](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/steamcompmgr.cpp#L11634)を確認した。bcon はペインごとに表示完了を待たず、画面単位で合成する。Vulkan と DRM の変更も主に別スレッドのクライアントバッファの参照管理で、文字や画像のサンプリングを変更する理由はなかった。

### 測定と回帰確認

bcon の `b9411bd` と `8a457c8` から送信と受信の処理を抜き出し、同一スレッドで整数を送って全件を取り出した。rustc -O で実行順を交互に変え、各9回の平均処理時間の中央値を比較した。

| 1回の件数 | 反復回数 | 変更前 | 変更後 |
| ---: | ---: | ---: | ---: |
| 0 | 100,000 | 328 ns | 3.1 ns |
| 1 | 20,000 | 1.80 µs | 1.76 µs |
| 64 | 1,000 | 76.89 µs | 2.40 µs |

単発では差が小さい。空読みと連続時の書き込みを省く効果を測ったもので、実際の IME 変換、スレッド切り替え、画面表示までの遅延は含まない。

Rust は単体523件と統合1件が成功し、20件は既定の除外対象。Python 49件、QEMU 通常61件と virgl の split-drag、row-damage、kitty が成功した。直前の Weston 調査後の結果と、保存したスクリーンショット、分割中の変換文字列、絵文字、画像の切り出しと重ね合わせなど18枚の RGB 画素が一致した。

リリース版で `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe` を実行し、端末への問い合わせや表示に影響しない画像編集など全15種類で追加描画が0フレームであることを確認した。

## 2026-12-20 全体の再点検

対象は [gamescope f4e3e13](https://github.com/ValveSoftware/gamescope/tree/f4e3e13c24109a44177348c9c5db33ab89535168) のソースとテスト。bcon の比較開始点は `af7a9ea`。今回は履歴の差分に限定せず、入力から表示までの経路に加え、設定ファイル、画面の識別、子プロセス、スリープ、録画、拡張機能も調べた。

### 取り込んだ変更

1. **設定保存の途中で既定値に戻る問題**　[gamescope の設定監視](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/steamcompmgr.cpp#L10709-L10748)を参考にした。Linux で通常のファイルを上書きすると、書き込みの途中にも変更通知が届く。`[display]` だけでも正しい TOML として読めるため、構文検査だけでは途中の内容が反映される。[ConfigWatcher](../src/config/mod.rs) は書き込み用のファイルを閉じたときに反映し、名前変更、削除、リンク作成、親ディレクトリの作成も検出する。イベントがあふれた場合はパスがなくても読み直す。同時に複数の書き手が開くファイルの一貫性までは保証しない。
2. **画像の再生間隔**　[固定周期の時刻計算](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Utils/VBlankSchedule.h#L49-L70)と[遅延を含むテスト](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/tests/test_utils_vblank_schedule.cpp#L73-L100)を参考にした。[Kitty 画像](../src/terminal/mod.rs)では次のコマの表示時間の半分未満の遅れを予定時刻から吸収する。これは bcon で選んだ境界。長い中断後は現在時刻に合わせ、コマ飛ばしやループ回数の消費を避ける。20 ms、間隔ゼロ、30 ms の並びで毎回2 ms遅れても100周の予定時刻がずれないこと、30秒の中断後に次のコマが10 ms表示されることを仮想時刻で検証した。
3. **点滅の待機**　[待機ループ](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/waitable.h)から bcon のタイマーを再点検した。打鍵はカーソルの位相だけを変えるため、文字とカーソルの点滅時刻が別々になり得る。[メインループ](../src/main.rs)では、点滅文字がないことを確認した表示範囲や点滅しないカーソルのために待機を打ち切らない。内容やスクロール位置が変わると再確認する。終了要求などの確認用に従来の最大530 msの待機上限を残した。
4. **HDR 能力の診断**　[gamescope の EDID 処理](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/edid.cpp#L85-L109)と[Linux DRM の CTA 解析](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/drm_edid.c)を参照。[bcon の診断](../src/drm/hdr.rs)で拡張タグとリビジョンを区別し、データブロックの末尾が詳細タイミング領域に食い込んだ拡張は除外する。別の正常な拡張の PQ・HLG 対応情報は残す。最低輝度は同じ記述子の最大輝度から復号する。最大800 nit、最小の符号値51なら0.32 nit。符号値ゼロは未指定とする。出力モードやトーンマッピングは変更していない。

### ほかに確認した経路

以下のパスは gamescope の上記リビジョンを指す。

| 分野 | 照合した実装 | 判断 |
| --- | --- | --- |
| 文字・画像・色 | `src/shaders/composite.h`、`colorimetry.h`、FSR・NIS・SGSR、`color_helpers.cpp` | 合成済みの画面に拡大や鮮鋭化を施すと、実寸の字形や画像の切り出し境界にも作用する。bcon では文字を表示寸法で描き、画像ごとに補間範囲を制限する。 |
| GPU 資源と完了順序 | `BufferMemo.cpp`、`Timeline.cpp`、`Utils/CommitQueue.h`、`layer/present_timing.hpp` | 複数クライアントが渡すバッファの所有権と提示順序を管理する仕組み。bcon は表示中と切り替え待ちのバッファを保持し、出力切り替え時に古い完了イベントを破棄している。 |
| 画面・復帰 | `Backends/DRMBackend.cpp`、`logind_sleep.cpp`、`refresh_rate.h`、`mode_list_file.cpp` | bcon は seat と VT の所有状態を確認し再検出する。実機での VRR や休止復帰の比較が必要な変更は保留。通常の描画を常時垂直同期タイマーで起こす理由もない。 |
| 入力とフォーカス | `LibInputHandler.cpp`、`InputEmulation.cpp`、`ime.cpp`、`focus_placement.h`、`x11cursor.cpp` | 位置と入力先を分離する考え方は既存のペイン操作で使っている。ドラッグ中の所有権、タブレット再接続、ホイール操作、左右ペインの配送を QEMU で再確認した。 |
| 子プロセスと一時ファイル | `Apps/gamescopereaper.cpp`、`Utils/Process.cpp`、`Utils/TempFiles.cpp` | PTY の終了待ち、シグナル復元、一時ファイルからの保存は実装済み。ゲーム終了時の子孫一括終了をペインの終了に適用すると、独立して動くセッションに影響する。 |
| 録画と拡張 | `pipewire.cpp`、`Script/Script.cpp`、`scripts/`、`protocol/`、`layer/` | 録画バッファの再交渉、Lua フック、Wayland プロトコル、Vulkan の提示時刻通知は対応する利用側が必要。今回の変更に常駐処理や依存を追加していない。 |

### 検証

- Rust 単体530件と統合1件、Python 49件、QEMU 通常61件、virgl 3件が成功した。Rust で既定の除外20件のうち、LCD 描画、和文太字、字形キャッシュ、履歴表示など8件を別途実行して成功した。
- `console-recovery routing` で同じ書き込み用ファイルを開いたまま、設定を二分して0.5秒間隔で保存した。書き込み途中は再読込がなく、完了後はドラッグ中のポインターが残り、ボタンを離した後に隠れた。ホイールで再表示され、一括置換でタイマーを解除すると表示に戻った。
- 変更前後18枚の RGB 画素が一致し、リリース版の `probe` は全15種類で追加描画が0フレームだった。

`tests/automation/qemu/compare --term bcon --only idle latency typing click scroll burst mixed` を前後各1回、別々のゲストで順に実行した。両方ともスクロール120更新を観測し、最終画面は全面再描画と一致した。負荷中の打鍵画面は背景の出力カウンターが1つずれており、差分はその桁の範囲内だった。

| 項目 | 変更前 | 変更後 |
| --- | ---: | ---: |
| 起動から PTY ワーカーまで | 83.67 ms | 159.04 ms |
| 打鍵 p50 / p95 / p99 | 12.14 / 13.55 / 16.61 ms | 12.29 / 13.21 / 23.08 ms |
| 負荷中の打鍵 p50 / p95 | 13.59 / 19.46 ms | 13.75 / 19.42 ms |
| クリック p50 / p95 | 13.64 / 14.39 ms | 13.63 / 14.12 ms |
| 1万行の表示マーカーまで | 17.72 ms | 17.95 ms |
| ANSI / CJK / 絵文字各1万行の解析 | 3.64 / 3.24 / 3.63 ms | 3.56 / 3.32 / 3.57 ms |
| 混合出力後の RSS | 166,140 KiB | 161,804 KiB |
| アイドル CPU | 0.0% | 0.0% |

通常の応答の中央値は近く、アイドル CPU の計測値では起床回数の差を判別できなかった。実機の消費電力、HDR パネルの発光、入力から発光までの時間は未測定。

初回の起動時間と打鍵 p99 の増加を確認するため、`--only latency` で新版、旧版の順に再測定した。旧版 → 新版で起動は92.20 → 99.96 ms、打鍵 p50 / p95 / p99 は12.25 / 13.30 / 14.01 → 12.18 / 12.94 / 13.10 ms。初回の打鍵 p99 の悪化は再現しなかった。起動は2回とも新版が遅く、差は75.37 msから7.76 msに縮まった。測定数が少なく、変更による差かは判断できない。

追加した `routing` の設定保存テストを旧版でも実行した。書き込みを止めた0.5秒間に2回の再読み込みを検出して意図どおり失敗した。

## 2026-12-20 表示切り替えと復旧の再点検

[gamescope f4e3e13](https://github.com/ValveSoftware/gamescope/tree/f4e3e13c24109a44177348c9c5db33ab89535168) と bcon `3839220` を比較した。表示先の決定、試用後の復元、描画バッファの確保、失敗時の次候補の順で、前の変更を入れた状態から次の経路を調べた。

### 1. モニターの有無を調べる段階

[DRMBackend の端子列挙](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Backends/DRMBackend.cpp#L1035-L1096)と[端子情報の更新](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Backends/DRMBackend.cpp#L3221-L3298)を照合した。bcon は複数の DRM デバイスから選ぶときと、ログインサービスで画面がつながるのを待つときにも全端子のスナップショットを作っていた。

[事前確認](../src/drm/device.rs)では現在の接続と利用可能なモードを調べ、条件を満たした時点で止める。安全起動では使用中の画面を優先し、該当する画面がない場合の候補も残す。出力先の順位を付けるだけの段階で空き CRTC を探さない。実際の表示設定では、従来どおり新しいスナップショットと EDID で判定する。単一 GPU の手動起動は元々この事前確認を省略する。

### 2. プレビューから戻る画面

[接続先変更後に古いモードへ戻さない処理](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Backends/DRMBackend.cpp#L1606-L1608)を参考にした。bcon では同じ識別番号のモニターを追加すると、従来からのモニターも端子別設定に戻る。プレビュー中の復元先だけは、抜線やモード一覧の変更がない限り、以前の解像度と回転を保持していた。[復元先](../src/drm/output.rs)でも[プロファイル](../src/drm/profiles.rs)が無効化した情報を捨てる。端子は引き続き復元先になる。識別番号が異なる場合も含めたテストは変更前に失敗し、修正後に成功した。

### 3. 描画バッファの再利用

[gamescope の出力画像の確保](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/rendervulkan.cpp#L3520-L3547)と[完了済みの資源の回収](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/rendervulkan.cpp#L1423-L1434)から、bcon の EGL ウィンドウ切り替え時に残せる資源を調べた。

- 既存の [FBO](../src/gpu/fbo.rs) が同じ物理寸法なら、そのまま使う。サイズ変更時はシェーダーと VAO を共有して新しいバッファを検査し、切り替え成功時だけ交換する。画面を直接描画している場合は確認用の FBO を常駐させない。
- プレビューは黒く消去した新しい出力に描く。切り替え後はレイアウトと描画履歴を破棄し、保持していた画素を次の部分描画に流用しない。EGL コンテキストを再作成した場合は FBO も作り直す。
- 同じ1280×800への再接続で、過去の `display-recovery stale_frame` のログには同じ寸法の作成が2回、今回のログには1回記録された。RGBA8 の確認用テクスチャ1枚分、4,096,000バイトの追加確保を省いた。これは画素データの大きさで、実際の GPU メモリ計測値ではない。
- [回帰テスト](../tests/automation/qemu/display_recovery.py)で復帰途中の7画面に以前の赤い表示が出ないことを確認し、最後にもう一度分割してバッファの作成数が増えないことを検査する。新しい青い背景は復帰後と再分割後の両方で4,878画素だった。

### 4. 復旧候補の重複

[モード検索](https://github.com/ValveSoftware/gamescope/blob/f4e3e13c24109a44177348c9c5db33ab89535168/src/Backends/DRMBackend.cpp#L1215-L1235)と実際の出力タイミングを区別して調べた。bcon の復旧処理ではドライバーの推奨フラグの違いが別の候補を作り、最初の6件が重複していると別のタイミングまで届かなかった。[表示タイミングの比較](../src/drm/hotplug.rs)ではクロック、同期、走査方式、周波数を維持し、候補の出所を示す属性と名前の余白を除いた。先に選んだモードと重ならない追加候補を最大6件試す。端子の変化を検出する場合は推奨フラグの変更も引き続き検出する。

### 回帰確認と残る条件

- Rust 単体534件と統合1件が成功した。既定の除外20件は実行していない。Python 49件、QEMU 通常61件、virgl の split-drag、row-damage、kitty が成功した。通常テストから選んだ18画面は前回の調査後と RGB 画素が一致した。
- 最後の候補選択変更後に `display-recovery` の5ケースを再実行した。優先モニターでの起動、0度から90度への回転、0度から270度への回転を伴うサイズ変更も成功した。全16通りの回転の組み合わせは実行していない。
- `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only idle latency typing click scroll burst mixed` を変更前後で各1回実行した。どちらもスクロール120更新を観測し、最終画面は全面再描画と一致した。

| 項目 | 変更前 | 変更後 |
| --- | ---: | ---: |
| 打鍵 p50 / p95 / p99 | 12.29 / 13.06 / 13.70 ms | 12.14 / 13.04 / 16.01 ms |
| 負荷中の打鍵 p50 / p95 | 13.70 / 19.60 ms | 13.69 / 19.63 ms |
| クリック p50 / p95 / p99 | 13.64 / 14.19 / 15.24 ms | 13.75 / 14.52 / 19.73 ms |
| 1万行の表示マーカーまで | 18.22 ms | 18.01 ms |
| ANSI / CJK / 絵文字各1万行の解析 | 3.44 / 3.24 / 4.06 ms | 3.79 / 3.18 / 3.70 ms |
| 混合出力後の RSS | 155,152 KiB | 157,108 KiB |

今回は画面を切り替えない通常操作の中央値は近かった。打鍵とクリックの p99、混合出力後の RSS は増えた。各1回の測定で性能の改善や悪化は断定できない。

前回差が出た起動は `BCON_STARTUP_TIMING=1 tests/automation/qemu/compare --term bcon --only idle --repeat 3` で区間ごとに比較した。ゲスト起動ごとの PTY ワーカー到達時間は変更前106.64、97.02、104.81 ms、変更後74.36、101.83、91.28 ms。bcon 内部での端子検出開始から表示モード決定までの中央値は315 → 317 µs、最初のフレーム完了記録は446.02 → 453.32 ms だった。前回の大きな差は再現せず、単一の仮想 GPU での測定から複数 GPU の選択時間は判断できない。

さらに入力の配送とホイールの単位、KMS のテスト失敗記録、GPU 完了待ち、未使用バッファの解放を見直した。入力をまとめるとアプリへの移動報告の順序に影響し得る。KMS では一時的な失敗を恒久的な非対応として記録せず、表示中のバッファも完了まで保持している。これらの経路は維持した。実機の複数 GPU、VRR の消費電力、機器固有の復帰待ちについては実機比較で判断する。
