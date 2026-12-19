# Weston の描画と入力を bcon に応用する

[Weston 13ee732](https://gitlab.freedesktop.org/wayland/weston/-/tree/13ee7328333af1300335eaa56946f021325185e3) の libweston と付属の端末を調べた。以下の計測では bcon の転送方法を比較した。Weston と bcon の速度比較は行っていない。

## グリフの部分転送

[GL レンダラーのテクスチャ更新](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/renderer-gl/gl-renderer.c#L3152-3241) は変更矩形を列挙し、元のバッファの行幅を指定して必要な領域を転送する。bcon の画像も既に部分転送に対応する。一方、文字と絵文字のアトラスは前回の転送以降に追加されたグリフを囲む一つの矩形を送っていた。行末から次の行頭へ折り返すと数文字の追加でも矩形がほぼ全幅になる。

`src/font/mod.rs` で最初の行と後続行の変更範囲を別々に集計する。合計面積が全体を囲む矩形の半分以下なら2回に分け、それ以外はまとめる。動的な矩形リストは使わない。テクスチャの再確保時には既存の文字を含む使用領域を再転送する。

### 転送単体の計測

ウィンドウを作らず EGL と GLES 3 で 2048×128 のテクスチャを用意した。横幅2048の元データから行末と次の行頭に20×20ずつ送る場合と、2048×40をまとめて送る場合を交互に251回ずつ測定した。分割時は各転送で `GL_UNPACK_ROW_LENGTH` を設定して戻す。下表は `glFinish` までの中央値。アプリのフレーム時間、キー入力遅延、物理画面への表示時間は含まない。

| 実行環境 | 形式 | 1回 | 2回 |
|---|---|---:|---:|
| Mesa llvmpipe | R8 | 1.61 µs | 0.75 µs |
| Mesa llvmpipe | RGB8 | 103.13 µs | 1.93 µs |
| Mesa llvmpipe | RGBA8 | 5.01 µs | 0.88 µs |
| Mesa D3D12、RTX 4070 Ti | R8 | 303.42 µs | 302.46 µs |
| Mesa D3D12、RTX 4070 Ti | RGB8 | 400.56 µs | 299.52 µs |
| Mesa D3D12、RTX 4070 Ti | RGBA8 | 284.87 µs | 247.87 µs |

D3D12 の R8 で差は小さく、幅1024ずつのときは301.86 µsから303.84 µsに増えた。同条件の RGB8 は395.18 µsから347.85 µsに減った。分割の判断には面積だけを使い、GPUごとの分岐を増やさなかった。

## アプリからのキー制御

[Weston Terminal のモード処理](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/clients/terminal.c#L1237-1258) と [Delete の変換](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/clients/terminal.c#L2494-2501) を [xterm の制御シーケンス](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) と照合した。

- `CSI ? 8 l` でその端末宛てのキーリピートを止め、`CSI ? 8 h` で許可する。bcon のショートカットを先に処理し、アプリへのキー解放通知は残す。設定でリピートが無効ならアプリから有効にはできない。
- `CSI ? 1037 h` の通常の Delete には xterm に合わせて DEL（0x7f）を使う。参照版の Weston が送る 0x04 は一般的な端末設定で EOF になる。`CSI ? 1037 l` で既定の `CSI 3 ~` に戻す。修飾付きの Delete と Kitty の拡張報告は維持する。
- モードの照会、保存、復元に対応する。設定変更や照会で画面を更新しない。[Alt の上位ビット変換](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/clients/terminal.c#L2556-2566) は UTF-8 の入力に単独の上位ビット付きバイトが混じるため見送った。

## 既存動作を維持した箇所

| 調査対象 | 判断 |
|---|---|
| [キーボード](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/libinput-device.c#L93-114) と [ボタン](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/libinput-device.c#L194-213) | bcon の `seat_transition` も複数デバイスで同じキーを押したときの最初の押下と最後の解放を扱う。 |
| [バッファの修復と画面の変更範囲](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/renderer-gl/gl-renderer.c#L3035-3095) | bcon は EGL のバッファ年齢と変更履歴を使う。過去のフレームの修復範囲をそのまま最新フレームの差分として渡すことは避けた。 |
| [描画開始の調整](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/compositor.c#L4564-4591) | Weston はクライアントの描画時間も確保する。bcon への待ち時間追加は物理画面での応答を測れるまで保留した。 |
| [プレーン選択](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/state-propose.c#L298-320) と [セッション復帰](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/drm.c#L4534-4566) | bcon には KMS の事前検証、VT 切り替え時の入力停止と再描画がある。[ページフリップのタイムアウト](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/drm.c#L209-222) には既存の同期表示への退避を維持し、シェルを残す。 |

## 検証

- Rust 単体515件、統合1件、Python 49件、QEMU 61件、virgl 3件が成功した。通常の Rust テストで除外した20件のうち GPU テストを D3D12 と llvmpipe で別途実行した。
- `tests/automation/qemu/test --only key-modes input kitty-state kitty-keys` で A を800 ms押し続けたときの単発と繰り返し、Delete の送信バイト、次の入力への持ち越し、Kitty のキー報告を確認した。変更前にはモード照会と長押しのテストが失敗した。
- `tests/automation/gpu-bench llvmpipe` と `tests/automation/gpu-bench d3d12` で、テクスチャが拡張されない折り返しを作り、行末と次の行頭の絵文字を描画して両方の色を読み戻した。転送後の行幅設定が既定値に戻ることも確認した。
- 分割、検索、IME、行更新、画像、Unicode、マウスの既存11画面は変更前後で全画素一致した。

## 追加調査で削減した画像の再描画

[表示範囲と変更範囲の交差](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/compositor.c#L4249-4260) と [描画の省略](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/renderer-gl/gl-renderer.c#L2580-2593) を参考に、Kitty の部分編集で表示中の切り抜きに重なる画素があるかを調べるようにした。複数の配置のうち一つでも重なれば更新する。範囲外だけの編集でも画像本体とテクスチャの更新情報を保持する。仮想配置では実際のプレースホルダーの表示状態を使い、画像の端に丸められる範囲外の座標では再描画を省かない。

[完全に透明な描画要素の判定](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/compositor.c#L334-349) を画像の合成にも応用した。透明な画素の重ね合わせと、同じ不透明画素の再送では画像の世代を変えない。最初に違いが見つかった行以降は通常の処理を行う。透明色での上書きは消去になるため区別する。半透明色同士の合成も被覆率が変わり得るため省略しない。フレーム間隔の設定とフレーム追加は維持する。

[同じ状態を再設定したときの扱い](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/compositor.c#L5556-5560) にならい、配置リストの末尾と完全一致する、画像と配置の両方に ID のある `C=1` の再配置では、削除と再追加を省く。要求された応答は返す。リスト途中からの再配置は重なり順を変える場合がある。配置 ID なしでは新規配置になるため、どちらも従来の処理を行う。

### QEMU での画面更新数

`BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe` で各操作を100組実行し、状態照会への応答を待った。最後の応答後100 msまでのフレーム数を数えた。準備と片付けは含まない。変更前は保存済みのリリースビルドを使用した。フレーム数は複数の操作をまとめて表示するタイミングにより変動する。

| 操作 | 変更前の一例 | 変更後 |
|---|---:|---:|
| 表示対象外の画素を2色で交互に編集 | 56 | 0 |
| 透明色の合成と同じ不透明色の再送 | 60 | 0 |
| 位置も内容も変えずに同じ配置を再送 | 54 | 0 |

## 画面に見える画像だけでプレーンを判定

[Weston のプレーン候補の選別](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/state-propose.c#L1416-1453) を調べた。bcon では履歴に画像が残ると、画面に大きな動画しか見えない場合も直接表示の候補から外れていた。KMS と GPU の先行転送で同じ可視判定を使い、2つ目が見つかった時点で選別を終える。1行でも残る別画像や仮想配置は引き続き合成する。半透明の画素、拡大縮小、回転などに対する既存の制限も維持する。

QEMU の `planes` で最初に小さな画像を履歴に送り、1000×500 の画像を表示した。変更前は直接表示のログ検査で失敗した。変更後は `Direct` と解放フェンスを確認し、通常の合成に戻った後の表示も検査した。実機での消費電力やフレーム時間は計測していない。

## 再調査後も維持した処理

- [プレーン状態の再利用](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/state-propose.c#L1164-1311) に相当する処理は bcon にもある。レイアウトが変わるときの `TEST_ONLY` と、フリップ完了まで表示中のバッファを保持する動作を維持した。
- [KMS の変更矩形](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/drm.c#L647-671) は出力座標でカーネルに伝える。bcon の画像転送用の矩形は再利用バッファとの違いを示す。直前に表示したフレームとの差分としては使えないため、そのまま渡す案を見送った。
- [カーソル更新](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/backend-drm/drm.c#L1003-1023)、[スクロール量の変換](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/libweston/libinput-device.c#L225-268)、[端末の文字描画](https://gitlab.freedesktop.org/wayland/weston/-/blob/13ee7328333af1300335eaa56946f021325185e3/clients/terminal.c#L982-1042) も確認した。bcon はカーソル形状の再利用、回転後の同一ピクセルへの移動抑制、ホイールの高精度入力と指のスクロールの区別、グリフの一括描画に対応している。

## 追加分の検証

- Rust 単体519件と統合1件、Python 49件、QEMU 61件、virgl 3件が成功した。Rust で既定の対象外の20件は今回の追加調査では実行していない。先行転送の判定調整後には `planes`、`kitty`、`video`、`mpv`、`yazi` も再実行した。
- リリース版の画面更新検査は全15種類で0フレームだった。各測定で端末の応答も確認した。
- 変更前後の17画面が全画素一致した。新しい `kitty-crop-reveal` では、中央の緑色を表示中に左上の赤い画素を青に変更した。表示位置を左上の画素に切り替えると、60×40の全2400画素が青になった。
