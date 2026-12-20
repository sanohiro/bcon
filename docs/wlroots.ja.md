# wlroots と bcon の再描画・入力・表示完了

2026-12-19。比較元は bcon `da8a385`。[river のビルド設定](https://codeberg.org/river/river/src/commit/2ea74a2d8263030ea6df2d774e5967ffbab72d19/build.zig#L183) に合わせ、[wlroots 0.20.3](https://gitlab.freedesktop.org/wlroots/wlroots/-/tree/4748d7d6088bf598e8f0858f128b9d2c99f3f6e0) の実装を読んだ。測定対象は bcon。wlroots への依存は追加していない。

## 表示を終えたバッファの更新

[damage ring](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/wlr_damage_ring.c#L79-128) は、今回書き込めるバッファを前回使ってからの変更領域を合成する。未登録のバッファは全面を更新し、矩形が20件を超えると外接矩形にまとめる。[scene](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/scene/wlr_scene.c#L2444-2545) は直前の表示との差と、書き込み先に欠けている内容を分けて管理する。[GLES のアップロード](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/render/gles2/texture.c#L64-98) は行間隔を指定し矩形ごとに変更部分を転送する。

bcon では A → B → C と画像を編集し、B を表示中に A のバッファが戻る。C を準備するには両方の編集が必要になる。以前の KMS 経路は両隅を少し編集すると全面を RGBA から BGR の並びに変換していた。

- [scanout.rs](../src/drm/scanout.rs) で配置の一致する退役済みバッファを対象に、[GLES と共通の履歴](../src/terminal/mod.rs)から変更領域を取得する。連続する2編集を分割して512 KiB 以上の変換を省けるときに適用する。履歴不足、世代の不一致、新規割り当ては全面を使う。履歴の長さは増やしていない。
- [video.rs](../src/drm/video.rs) で両矩形の範囲を先に検証し、1組の DMA 同期の中で最新画像から変換する。透明画素を見つけたら世代を無効のままにして GL 合成に戻る。既存の AVX2、NEON、スカラーの各変換処理をそのまま使う。
- dirty 通知は全面のまま。ドライバーやパネルが転送する量は測っていない。[DRM atomic の FB_DAMAGE_CLIPS](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/backend/drm/atomic.c#L363-379) は別の最適化で、今回の VKMS は未対応。通常文字は[過去の実験](performance.md)でもクリップ指定の効果が安定しなかった。

### VKMS の結果

`tests/automation/qemu/test kms --vkms <vkms.ko>` を3回実行。960×704 の両隅各64×40画素を更新する。変換対象は2,703,360 → 20,480 バイト。同じ割り当てに全面・部分・部分・全面の順で各8回書く。各条件16回の中央値で単位は µs。DMA 同期と dirty 通知を含み、表示待ちを含まない。

| 配置 | 1回目 全面 → 分割 | 2回目 | 3回目 |
|---|---|---|---|
| 画像が前面 | 47.11 → 1.78 | 49.12 → 1.78 | 50.32 → 1.89 |
| 画像が背面 | 61.18 → 1.84 | 50.85 → 1.91 | 47.50 → 1.87 |

実際の bcon でも1000×500の画像で左上、右下、内部を編集し、交互に戻る2枚の ID と各段階の全50万画素を検査した。右下の透明化で GL に移行し、不透明にすると KMS に復帰した。

## virgl の上下反転を切り分ける

[前回の600×400のケース](gamescope.ja.md)を再現した。QEMU 11.1.3 の [SDL 出力](https://github.com/qemu/qemu/blob/v11.1.3/ui/sdl2-gl.c#L233-L254) は画像の向きを [egl_fb_blit](https://github.com/qemu/qemu/blob/v11.1.3/ui/egl-helpers.c#L141-L172) に渡している。テストはコピー元の FBO を読み、常に先頭行が上と仮定していた。GL 合成から直接表示に変わるときに flip が真から偽に変わり、上端が y=8 から 768−8−400=360 に移ることを記録した。

[テスト専用の読み出し](../tests/automation/qemu/virgl.c) で直前の転送方向に従って画像と動画カウンター行の向きを揃えた。600×400の画像と両隅の編集が通常のゲストと全画素一致した。bcon の出力方向には変更なし。QEMU 内部の関数呼び出しを捕捉できないビルドでは従来の先頭行が上という前提に戻る。直接表示と GL の切り替えは `tests/automation/qemu/test --virgl --only planes kitty` で再確認できる。

## ほかに照合した処理

- [シーンの不透明領域](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/scene/wlr_scene.c#L2540-2577) は背景の塗りつぶしを減らす。端末では画像の下に字幕や負の z 順の文字がある。文字の可視判定を増やす効果は今回の変換時間からは判断できない。
- [swapchain](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/render/swapchain.c#L69-110) と DRM のフリップ管理を確認。bcon は既に表示完了前のバッファに上書きせず、フェンス対応時だけ同期ファイルを渡す。未完了のフレームを増やす変更は見送った。
- [libinput](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/backend/libinput/pointer.c#L149-184) と [seat](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/seat/wlr_seat_pointer.c#L324-394) は軸ごとの高精度な値と段階的な通知を区別する。bcon もホイールの120分の1単位、指の連続量と停止、アプリ向けの端数を区別している。座標やキー解放の順序に影響する入力の間引きは加えなかった。
- [ソフトウェアカーソル](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/output/cursor.c#L109-151) は描画領域との交差だけを処理する。bcon はハードウェアカーソルを優先し、既に同一画素への移動を省く。フォールバック時の部分描画には古いカーソル位置と出力バッファごとの復元が必要になる。

## 通常の操作と回帰検査

変更前の river 調査時のリリース版と、他のビルドやゲストの終了後に再測定したリリース版を比較した。最初の測定はコンパイルなどが重なったため除外した。各1回、単位は ms。

| 操作 | 変更前 p50 / p95 | 変更後 p50 / p95 |
|---|---|---|
| キー入力 | 12.08 / 12.82 | 11.97 / 12.84 |
| 負荷中の打鍵 | 13.37 / 14.06 | 13.46 / 19.03 |
| クリック | 13.47 / 14.42 | 13.39 / 14.05 |

120回のスクロールは全面再描画と一致し、6負荷の終了画面も変更前後で全画素一致。大量出力の解析は2.81 → 2.56 ms、混合負荷後の RSS は151,032 → 154,788 KiB。負荷中の打鍵の p95 は伸びた。これらの文字入力では画像の部分変換を通らず、単発測定から因果関係は判断できない。

Rust 通常477件と統合1件、Python 49件、標準 QEMU 60件、virgl の planes、kitty、play30 を確認。初回の Rust 試験で PTY の disconnect_ends_only_its_own_pane が失敗し、単独再実行と全体再実行では通った。PTY のコードは変更していない。

## 追加調査（bcon 12b3de1 以降）

### ソフトウェアポインターの復元

[出力上のカーソル描画](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/output/cursor.c#L109-151)と[バッファごとの変更履歴](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/wlr_damage_ring.c#L79-128)を組み合わせた。再利用するバッファに残るポインターの矩形を余白まで復元する。文字カーソルはそのバッファと現在の行を対象にし、本文は間に挟まった全フレームの変更行を含める。履歴は swap 成功時に確定する。履歴不足、回転、分割、スクロール、画像や選択範囲の表示中などは全面コピーに戻す。

リリース版の `bench_gpu_text` で1024×768の背景復元から GL 完了までを測定した。全面・矩形・矩形・全面の順に各条件58標本、単位は µs。5形状の中央と端で復元後の全画素も確認した。

| 描画環境 | 1回目 p50 全面 → 矩形 | 2回目 | 3回目 |
|---|---|---|---|
| llvmpipe | 1043 → 873 | 1059 → 871 | 1073 → 876 |
| D3D12（RTX 4070 Ti） | 300 → 314 | 258 → 256 | 319 → 319 |

短縮が安定したのは llvmpipe。物理ディスプレイの表示待ちやマウス入力は計測外。QEMU でハードウェアカーソルを失敗させ、バッファ履歴の長さを超えて移動後、元の位置に戻した画面も一致した。

### 画像の重なりとクリップ

[シーンの可視領域](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/scene/wlr_scene.c#L1450-1550)を追って、bcon がセルの包含だけで下の画像配置を消していた問題を再現した。ID 付きの通常の Kitty 配置は保持し、[Kitty の重ね順](https://sw.kovidgoyal.net/kitty/graphics-protocol/#controlling-displayed-image-layout)に従って同じ z では小さい画像 ID を下に置く。匿名動画と Sixel の古いフレーム回収は維持した。QEMU では半透明の青を先に、赤を後に送信し、合成色と青を削除した後の赤を60×40画素で確認する。

通常の GL 描画はペイン境界を外向きに丸め、完全に外れた画像をテクスチャ取得前に除外する。一部が見える場合は元の UV を保つ。画像がないパスではクリップ設定も省く。別経路の大画像の先行転送は行の可視性だけを確認する。[GLES2 のブレンド省略](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/render/gles2/pass.c#L222-238)は検討したが、bcon の RGBA データは更新で透明度が変わるため、毎回全画素を調べる処理は加えなかった。

### 再調査で変更を見送った箇所

[複数キーボードの統合](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/wlr_keyboard_group.c#L70-108)は bcon の libinput の座席単位の押下数と照合した。最初の押下と最後の解放だけを通し、LED も接続中の機器に同期している。[フレーム要求の集約](https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/0.20.3/types/output/output.c#L834-861)も、表示完了待ちの間に入力や PTY を処理し、描画要求をまとめる現行の動作を維持した。

### 追加変更の回帰検査

Rust 通常478件と統合1件、Python 49件、標準 QEMU 60件、virgl の planes・kitty・video、D3D12 と llvmpipe の描画検査を通過。virgl と標準 QEMU の両方で合成色は全2,400画素が RGB (127, 0, 128)、削除後は (255, 0, 0) だった。

QEMU のリリース版で同じ6負荷を再測定した。単位は ms、各欄は p50 / p95。

| 操作 | 前回の変更後 | 今回1回目 | 今回2回目 |
|---|---|---|---|
| キー入力 | 11.97 / 12.84 | 12.27 / 13.26 | 12.27 / 12.99 |
| 負荷中の打鍵 | 13.46 / 19.03 | 13.82 / 19.64 | 13.65 / 19.92 |
| クリック | 13.39 / 14.05 | 13.73 / 14.76 | 13.64 / 14.01 |

今回の中央値は前回より0.19〜0.36 ms遅い。変更前は過去の1回のみで、原因の切り分けには至っていない。両回ともスクロール120回後の画面は全面再描画と一致し、6負荷の終了画面は変更前と全画素一致した。
