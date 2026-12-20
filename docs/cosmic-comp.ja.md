# cosmic-comp から取り入れた操作と描画の検討

System76 の [cosmic-comp c907151](https://github.com/pop-os/cosmic-comp/tree/c907151978994d241b975a232fd6f76dd94acd79) を固定し、同じ場所に複数のウィンドウをまとめるスタックを bcon のタブに、タイル配置をペインの分割に対応させて調べた。比較に使ったのはソースと bcon の変更前後の挙動で、両ソフトの速度は比較していない。

## タブを動かしても同じ端末に入力する

[スタックの左右移動](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/element/stack.rs#L434-L478) はアクティブなウィンドウと選択位置を一緒に移す。[タブのドラッグ開始](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/element/stack.rs#L858-L880) と [Esc が取り消す対象の判定](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/input/mod.rs#L2396-L2413) も参照した。

- bcon はタブを押した時点で選択する。別のタブまで横にドラッグすると移動先にも下線が出る。離した位置に挿入し、途中のタブは順序を維持する。バー外で離すか Esc を押すと並べ替えを取り消す。選択は押したタブに残る。
- キー操作の `move_tab_left` と `move_tab_right` は端で止まる。タブが1枚ならアプリにキーを渡す。タブの並べ替えだけでは端末の再描画フラグやフォーカス履歴を更新しない。
- タブ番号だけを保持するとドラッグ中に別タブが終了したときに対象がずれる。開始時のペイン ID、タブ数、位置が有効かを確認し、変化したら操作を取り消す。

## 入れ子の分割を切り替える

[分割方向の変更](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/layout/tiling/mod.rs#L2080-L2121) はフォーカスを持つウィンドウの親グループを対象にする。bcon の `toggle_split_orientation` は直近の親だけを左右配置から上下配置へ、またはその逆へ切り替える。分割比と子の順序を維持する。拡大中や子ペインが最小サイズを下回る場合は変更しない。

3つの操作は全プリセットで未割り当て。キーは文字列と配列の両方を使える。

```toml
[keybinds]
move_tab_left = "ctrl+alt+pageup"
move_tab_right = ["ctrl+alt+pagedown"]
toggle_split_orientation = "ctrl+alt+o"
```

## 見出しの省略と絵文字

[タブの見出し](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/element/stack/tab.rs#L215-L225) は1行で文字を組み、末尾を省略記号で示す。bcon ではタブと通知の文字列を、結合文字や絵文字の途中で分断しないよう書記素単位で短縮する。タブ番号しか入らないときは番号を優先する。

QEMU に Noto Color Emoji を設定して、結合絵文字「👩‍💻」と分解形の「が」、日本語の長いタイトルを OSC 2 で送った。従来のタブはコードポイント単位で描き、絵文字の場所に四角が2個並んだ。IME 候補と同じ絵文字描画処理を使い、表示幅に沿って次の文字を配置すると、2セルに1個のカラー絵文字が収まった。色付き絵文字の表示には対応フォントが必要。

## ポインターの自動非表示

[ポインター操作時の再表示とタイマー](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/render/cursor.rs#L886-L963) を参照した。`[mouse]` の `hide_after_ms` はミリ秒で指定し、既定の 0 では無効。例えば 2000 なら最後の移動、ボタン操作、スクロールから2秒で隠れる。キー入力や端末出力、指を離したことを示す移動量ゼロの通知では待ち時間を延長しない。

既存のイベント待ちに期限を加え、非表示後は次のタイマーを設定しない。アプリのドラッグ、テキスト選択、分割線やタブの操作中もタイマーを止める。設定の再読み込みで無効にすると、無操作で隠れたポインターは戻る。文字入力で隠れたポインターとは区別する。

## 今回変更しなかった処理

| 参照箇所 | 判断 |
|---|---|
| [描画開始時刻の予測](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/kms/surface/timings.rs#L366-L391) と [描画要求の集約](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/kms/surface/mod.rs#L969-L1008) | bcon もフリップ待ちの再描画要求を集約する。表示周期や送信時間から描画を遅らせる効果は、仮想 GPU で実機の入力遅延を測れないため保留した。 |
| [透過部分の除外](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/render/hollow.rs#L32-L54) と [領域の切り抜き](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/render/wayland/clipped_surface.rs#L199-L221) | bcon の分割線や下線は細い矩形を直接描く。枠の内側を除外する追加の矩形演算を導入する利点は見いだせなかった。 |
| [スワイプの速度履歴](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/input/gestures/mod.rs#L20-L104) | ワークスペース移動と違い、タブの切り替え直後に入力する文字は別の端末へ届く。指を離した後の慣性による追加移動は見送った。 |
| [スクロールによる拡大](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/input/mod.rs#L1132-L1166) | アプリの修飾キー付きホイールを奪うため、既存のピンチとキー操作を維持した。 |

## 検証

- Rust 単体508件と統合1件、Python 49件、QEMU 60件、virgl の `split-drag`、`row-damage`、`kitty` が成功した。追加のリリース版 `console-recovery tabs` は6項目、`routing` は11項目を確認した。
- 8タブで2番を5番へ移動し、入力先の PTY と隣のタブの順番を確認した。分割方向を2回切り替えると、同じ PTY で行数・列数が元に戻った。650 ms の非表示設定ではボタンを押したまま850 ms 待ってもポインターが残り、離すと待ち時間経過後に隠れ、ホイールで再表示された。
- 既存の分割、検索、IME、行更新、画像、Unicode、マウスの計11画面は変更前後で全画素一致した。見出し、ドラッグ、分割の新しい5画面もデバッグ版とリリース版で全画素一致した。
- 上記の設定例は `bcon --check-config` で警告なし。各操作を個別にコピーと同じ Ctrl+Shift+C に設定すると3操作とも競合警告が出た。外部アプリの設定は参照していない。

## 追加調査で取り入れた操作

[スタックからの取り出し](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/layout/tiling/mod.rs#L1509-L1554)、[配置の切り替え](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/layout/tiling/mod.rs#L2123-L2166)、[スタックへの追加](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/element/stack.rs#L234-L272) を調べた。bcon ではペイン ID と端末本体を移す。実行中のシェル、PTY、スクロール履歴を維持し、移動後も同じ端末に入力できる。

- `detach_pane` は分割中の選択ペインを右隣の新しいタブへ移す。
- `join_tab_right` と `join_tab_down` は単一ペインのタブを左隣に結合する。方向は移動先で選択中のペインを基準にする。切り出した直後なら元のタブに戻る。元の分割比や配置の復元は行わず、新しい分割を作る。
- 左隣がない場合や分割に必要な広さがない場合は移動しない。サービスモードでは両側の全ペインのログイン UID が判明し、一致するときだけ結合する。
- 全プリセットで初期割り当ては空。先の設定例の `[keybinds]` に以下を設定できる。既に空の配列がある場合はその行を書き換える。

```toml
detach_pane = "ctrl+alt+t"
join_tab_right = "ctrl+alt+h"
join_tab_down = ["ctrl+alt+j"]
```

## タブバーの表示範囲と更新コスト

[選択したタブの端が表示範囲を越えたときの処理](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/element/stack/tabs.rs#L811-L852) を参考にした。3個分の表示枠で3番から4番へ移ると、表示は1〜3番から2〜4番になる。3番に戻っても2〜4番のまま。クリックとドラッグは同じ表示範囲を使う。

bcon では最短の見出しと余白だけで全幅を越える場合、表示範囲をタイトル取得前に決められる。10タブ中3個を表示するテストでは、タブバーが保持するタイトルは10件から3件になり、隠れたタブのタイトル変更で見出しを組み直さず、表示時に最新の文字列を取得した。タイトルの長さで配置が変わる幅では引き続き全件を確認する。

タブバーの更新関数を単独で比較した。幅1280ピクセル、セル幅10ピクセル、末尾を選択し、先頭のタイトルを同じ長さの英字列2種類で交互に差し替えた。最適化ビルドで簡略化した端末データを使い、各2万回の平均を7組測った中央値を示す。描画時間や実際の入力遅延は含まない。

| タブ数 | タイトル | 変更前 | 変更後 |
|---|---|---:|---:|
| 8 | 変更なし | 21 ns | 23 ns |
| 8 | 表示中の先頭を変更 | 3,150 ns | 3,142 ns |
| 64 | 変更なし | 147 ns | 72 ns |
| 64 | 非表示の先頭を変更 | 6,545 ns | 76 ns |

## 追加調査で維持した既存動作

| 調査箇所 | 判断 |
|---|---|
| [方向別フォーカス](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/layout/tiling/mod.rs#L1990-L2054) | bcon は接する辺の長さと直前のフォーカスを使う。等分したペイン間を往復するときに元のペインへ戻る動作を優先した。 |
| [ドラッグの開始判定](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/shell/grabs/delay.rs#L73-L96) | bcon はタブを押した時点で選択し、水平移動が5ピクセル以上で別のタブに重なるまで並べ替えない。クリック時の手ぶれに対する余裕を残した。 |
| [カーソル画像の再利用](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/render/cursor.rs#L818-L850) | bcon の DRM カーソルはモードごとにサイズが固定され、形状ごとのバッファを既に再利用する。アニメーション用のフレーム管理は不要。 |
| [描画開始時刻の予測](https://github.com/pop-os/cosmic-comp/blob/c907151978994d241b975a232fd6f76dd94acd79/src/backend/kms/surface/timings.rs#L366-L394) | 提出にかかった時間を基に描画開始を遅らせる効果は実際の表示時刻に依存する。QEMU で物理画面の入力遅延の改善を確認できないため採用を保留した。 |

## 追加分の検証

- Rust 単体512件と統合1件、Python 49件、QEMU 60件、virgl 3件、リリース版の `routing` 12項目と `tabs` 6項目が成功した。Rust の既定で無効な20件は実行していない。
- 切り出し後に両方のシェルの PID を確認し、下へ結合、再度切り出し、右へ結合した。最初の端末サイズに戻り、起動したシェルは2つのままだった。
- タブバーの新しいテスト2件は変更前に失敗し、変更後に成功した。既存の11画面は追加調査の前後で、切り出し・タブ操作の5画面はタイトル処理の最適化前後で全画素一致した。
- 追加した3操作の設定例は標準、Vim、Emacs の各プリセットで競合警告なし。各操作をコピーと同じ Ctrl+Shift+C にすると警告が出た。
