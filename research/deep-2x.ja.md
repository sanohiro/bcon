# OSS の実装を追った追加検証

[候補一覧](reading-list.ja.md) と [直前の比較](structure-2x.ja.md) から、
既に試した定数や処理単体の変更を避け、処理間で受け渡すデータを追った。
基準は 2db9058。以下は Apple M1、Linux ARM64 の release テストを
Parallels Ubuntu の CPU 1 に固定して実行。各節で A は対照、B は試作。

## 1. 折り返し行の列対応表を遅らせる案は不採用

[ripgrep の find_by_line_fast](https://github.com/BurntSushi/ripgrep/blob/master/crates/searcher/src/searcher/core.rs#L463)
は候補の位置から必要な行を特定し、確定済みなら再照合を省く。
[Konsole の CompactHistoryScroll](https://github.com/KDE/konsole/blob/master/src/history/compact/CompactHistoryScroll.cpp)
は行境界をセルと別に持ち、古い行を捨てた分だけ基準をずらす。
bcon は行ごとのバイト位置を既に持つが、折り返す ASCII 行にもバイトごとに
開始列と終了列を書き込む。試作は行開始位置との差で列を求め、混在行の到着時か
8 KiB を超えた途中破棄の前に既存の表へ復帰した。

bench_search_rows、2 万行、31 回の中央値を ABBA BAAB で比較。
折り返し PASS で 1.59 → 3.71 ms とばらついたため、順番を反転して 2 周追加。
追加各 8 回の中央値は折り返しで未一致 0.61 → 0.42、PASS 1.47 → 1.31、
正規表現 ^PASS 0.87 → 0.69 ms。一方で日本語混在の PASS は 1.83 → 1.99、
^PASS は 2.12 → 2.66 ms。レビューでは退避した行の列復元、再開、
混在行への移行と長い行の部分破棄を確認。単体 815 件、CLI 2 件成功。
混在行の負担と状態管理が増すので戻した。

## 2. OSC 等と同じ読み取りに入った CSI もまとめて処理する案を採用

[Contour の parseFragment](https://github.com/contour-terminal/contour/blob/master/src/vtparser/Parser-impl.hpp#L388)
は現在の状態ごとに一括走査を選び、処理できない 1 バイトだけを状態機械へ戻す。
[BulkScan](https://github.com/contour-terminal/contour/blob/master/src/vtparser/BulkScan.hpp)
では逐次処理を比較対象にしている。bcon は OSC、DCS、APC が同じ入力に一つでもあると、
通常部分でも ESC のたびに区切り、CSI を 1 バイトずつ別の Performer に渡していた。
通常状態で ESC [ を含めて process_vte_range へ渡す。これで第 3 回の色指定の
処理を同じ読み取りの中でも使える。末尾の ESC、別の導入子、処理中の DCS が
ある場合は従来処理に残す。レビューで応答の順序、同期更新の完了で止まる位置と
ESC の取り消しを確認した。

084c887 に測定行だけを加えた版と比較。bench_history_rows の 1 万行を保持した後の
出力のみ、ABBA BAAB 各 4 回の中央値、MB/s。描画時間は含まない。

| 入力 | Parallels | Docker |
| --- | ---: | ---: |
| OSC 133 と 3 色のログ | 81.3 → 193.2 | 75.2 → 163.2 |
| OSC 8 と RGB 色付きリンク | 114.0 → 144.8 | 92.0 → 121.2 |
| OSC 8 と通常色リンク | 138.2 → 152.1 | 111.8 → 116.3 |

リンク・色・端末応答の混在を 1 バイト、全体、乱数 32 通りの分割で比較。
単体 814 件と CLI 2 件が成功。Parallels で OSC 8、RGB、背景色、日本語、
絵文字を含む 2 万行の PNG は開始版と 100 列、分割後の 49 列とも一致した。

## 3. 直前に閉じた OSC 8 のリンクを再利用する案を採用

[tmux の hyperlinks_put](https://github.com/tmux/tmux/blob/master/hyperlinks.c#L141)
は ID 付きのリンクを URI と ID で検索し、匿名は別扱いにする。
bcon は既に ID と URL が同じ隣接区間をまとめる一方、閉じた後に再度開くと
文字列と Arc を作り直す。bcon の値による同一性を維持し、最後の 1 件だけを
Weak で参照した。通常の UTF-8 は借用したまま比較し、一致時は文字列を確保しない。
ID だけ、URL だけが異なるときは共有しない。閉じた後にリンクを残さず、
画面から消えたとき URL が解放されることをテストした。

d78d883 に 8 種の異なるリンクを順に出す測定行を加え、前節と同条件で計測。
同じ通常色リンクの履歴は 688 → 560 B/行、Parallels 155.2 → 165.2、
Docker 119.6 → 132.1 MB/s。RGB リンクも 688 → 560 B/行。
毎行変えると 576 B/行のまま、Parallels 142.2 → 135.6、Docker 98.2 → 100.1 MB/s。
レビューでは長すぎる ID と URL、UTF-8 置換、セミコロンの扱いを確認。
弱参照の管理領域は最大 1 件残る。単体 815 件、CLI 2 件が成功。

## 4. リンク 1 件を区間配列の内部に持つ案を採用

[Fontique の FamilyList と set_or_append](https://github.com/linebender/parley/blob/main/fontique/src/fallback.rs)
は 1 件を SmallVec に直接格納している。bcon の圧縮行はリンクがあるときだけ
Box を確保するが、中の Vec がさらに 4 区間分を確保する。Box を維持して中身を
SmallVec に変更。既に rustybuzz が使う smallvec 1.15.1 を直接依存にも追加。
レビューではリンクなしの行の大きさが変わらず、複数区間の伸長、切り詰め、
展開が既存の処理で動くことを確認。単体 815 件、CLI 2 件が成功。

4a65626 と第 2 節と同条件で比較。通常色リンクは 560 → 496 B/行、
Parallels 159.3 → 169.8、Docker 132.9 → 135.2 MB/s。
毎行変える場合も 576 → 512 B/行、Parallels 136.6 → 140.6、
Docker 103.2 → 100.5 MB/s。別途 1 万行分の区間を生成・解放する試験では
3〜4 区間の行で配列の拡張により遅くなる場合がある。
1 件の行の割り当てと容量の削減を理由に採用し、多数リンクの行は別に比較する。

## 5. リンク 2 件目で 4 件分を先に確保する案は不採用

smallvec 1.15.1 の push → reserve_one_unchecked は、容量が足りないときに
次の 2 の累乗まで拡張する。1 → 2 → 4 を 1 → 4 にする試作を単独で比較した。
同じ Arc を持つ 1 万行を生成し解放するまでの ns/行。rustc -O、Vec、現行、
試作の往復を 20 周、各 40 回の中央値。端末全体の速度ではない。

| 区間数 | Parallels 現行 → 試作 | Docker 現行 → 試作 |
| --- | ---: | ---: |
| 1 | 28 → 28 | 30 → 31 |
| 2 | 61 → 70 | 64 → 68 |
| 3 | 113 → 79 | 111 → 81 |
| 4 | 120 → 87 | 119 → 94 |
| 8 | 180 → 177 | 192 → 193 |

レビューで 2 件のとき 32 バイト余分に確保することを確認。
3〜4 件で有利だが 2 件を犠牲にする根拠がなく、実装は 23319ef のまま。

## 6. CAN の直後に vte を作り直す処理を削除して採用

Contour の一括走査で重要な復帰条件を、実際に依存する
[vte 0.13.1 の遷移表](https://docs.rs/crate/vte/0.13.1/source/src/table.rs) と
[advance と perform_state_change](https://docs.rs/crate/vte/0.13.1/source/src/lib.rs)
まで追った。OSC、DCS、APC を横取りするとき、bcon は CAN を渡した後でさらに
Parser を初期化していた。CAN で通常状態に戻り、未完の UTF-8 は置換文字を出して
通常状態へ戻る。次の ESC で引数を消す。ここだけ再作成をやめた。
レビューで DCS ハンドラーを先に外す順番を確認。CAN を送らない中断処理は変更しない。
未完の UTF-8、CSI、DCS と導入子 3 種の全分割位置で後続の印字、カーソル移動、
不要な応答がないことを検証。単体 816 件、CLI 2 件が成功。

289e0dd を基準に第 2 節の条件で比較。通常色リンクは Parallels 188.6 → 198.4、
Docker 134.5 → 160.4 MB/s。毎行変える場合は 161.6 → 169.2、98.4 → 127.7 MB/s。
Parallels で直接 RGBA 1080p は 1557 → 1552 µs/枚とほぼ同じ。

## 7. Sixel の連続する縦列を帯ごとに処理する案を採用

[libsixel の sixel_decode_raw_impl](https://github.com/libsixel/libsixel/blob/master/src/fromsixel.c#L587)
は 6 画素の縦列と繰り返しを分ける。bcon も分けていたが、縦列のたびに
領域と描画範囲を更新していた。[Contour の DCS 走査](https://github.com/contour-terminal/contour/blob/master/src/vtparser/Parser-impl.hpp#L520)
と組み合わせ、確保済みの 6 行の中だけ、連続する ?〜~ をまとめて描く。
末尾の透明な列は描画幅に含めず、各列の論理和から最下端を求める。
レビューでメモリ上限、色の再定義、領域拡張、RLE、ST、CAN、SUB の境界を確認。
従来の 1 バイト処理を残し、全 64 パターン、寸法宣言 3 種、背景 2 種、
分割 4 種で寸法と全画素が一致。単体 817 件、CLI 2 件が成功。

d34e1bd の bench_sixel_decode と比較。B は 4096 バイトごとに区切って
一括処理し、従来処理の画素と照合。9 回の中央値を ABBA BAAB 各 4 回で比較。
寸法宣言なし、復号と RGBA 変換を含む ms/枚。

| サイズ | Parallels | Docker |
| --- | ---: | ---: |
| 640×360 | 1.13 → 0.45 | 1.14 → 0.47 |
| 1000×564 | 2.73 → 1.08 | 2.77 → 1.10 |
| 1920×1080 | 10.04 → 4.03 | 10.52 → 4.21 |

Parallels の VT で 2db9058 と採用分を合わせた版を比較。書き込み開始から
後続のカーソル位置応答までの 1080p、各 21 枚の中央値は寸法宣言なしで
A 24.13、21.99 ms、B 18.20、20.21 ms。宣言ありは A 22.69、21.59 ms、
B 26.33、19.32 ms。640×360 でも差が安定しない。両サイズの最終画面は一致。
応答は描画完了を意味せず、復号単体と同じ短縮率を見込めるわけではない。

## 8. リフロー時に論理行から出力行へセルを移す案を採用

[Ghostty の bulkCopyable と bulkRunLength](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/PageList.zig#L2083)
は管理対象の文字列・リンクと通常セルを区別してまとめてコピーする。
bcon では第 2 回で圧縮行の展開結果を論理行に再利用したが、出力行は
全列を空白で埋めてから文字を複製していた。以後の位置計算が必要とするのは
論理行の行境界だけなので、セル配列を取り出して消費し、最後の行だけ埋める。
幅 2 の後半は従来通り作る。安全でないメモリコピーは使わない。

367ace6 と bench_history_memory の日本語・絵文字入り 2 万行、100 → 20 列を比較。
Parallels の ABBA BAAB 各 4 回の中央値は 94.76 → 59.62 ms。
順番反転で各 8 回追加し 68.16 → 52.18 ms。Docker 各 12 回も 136.39 → 107.33 ms。
ホスト負荷で絶対時間は大きく変動。単体 817 件、CLI 2 件成功。
レビューで最小幅 2、右端の折り返し余白、背景だけの行、画像の固定位置を確認。
別途旧関数との直接比較で、リンク、長い書記素、孤立した継続セル、色、幅、固定位置を
変えた 2 万例のセルと行開始位置が一致した。第 2 節の PNG 2 枚も開始版と一致。

## 9. 圧縮行の末尾の空白を展開前に省く案を採用

Ghostty の [PageList.zig](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/PageList.zig)
の reflowRow は折り返していない行だけ末尾の空白を除く。
bcon では圧縮されたバイト列の段階で rich_end より後の通常の空白を調べる。
背景付き空白が行末に達したと誤認しないよう装飾・リンクの直後には 1 列残す。
折り返し途中の行は全幅のままにし、画像の原点までの補完は既存の処理に任せる。

90efa8a と第 8 節と同じ条件で比較。Parallels 各 4 回で 25.60 → 20.57 ms、
順番を反転した追加各 8 回で 24.76 → 21.01 ms。Docker 各 12 回で 43.81 → 34.40 ms。
レビューで複数行の位置対応、末尾の背景色、リンクだけの空白を確認。
幅 2〜100 の比較を追加し、ランダム編集を含め debug と release の各 818 件、
CLI 2 件、virgl の描画 9 件が成功。第 2 節の分割前後の PNG は開始版と一致した。

## 全変更を合わせた確認と、残った候補

第 2 節の対照（2db9058 と同じ処理）と 3000516 を比較。Parallels で
bench_history_rows、bench_history_memory、bench_sixel_decode を各版で続けて実行し、
BAAB ABBA を 2 周、各 8 回の中央値。個別比較とはホスト負荷が異なる。

| 対象 | 開始時 | 採用後 |
| --- | ---: | ---: |
| OSC 133 色付きログ | 60.0 MB/s | 183.7 MB/s |
| OSC 8 RGB リンク | 83.3 MB/s | 127.8 MB/s |
| 同じリンクの履歴 | 688 B/行 | 496 B/行 |
| 通常の ASCII | 1240.3 MB/s | 1141.2 MB/s |
| 2 万行の幅変更 | 64.33 ms | 40.66 ms |
| Sixel 1080p 寸法指定なし | 27.62 ms | 11.14 ms |

通常の ASCII は Docker で履歴だけを各 4 回測ると 464.2 → 476.0 MB/s。
色付き ASCII も Parallels 267.1 → 289.3、Docker 267.4 → 240.7 MB/s と方向が違う。
全入力の高速化とは判断しない。通常の ASCII は今回の CSI 混在経路を通らない。
Sixel はデコード時間であり、画面表示までの短縮率には使えない。

[GPU 描画の候補](reading-list.ja.md#gpu-描画と合成)も再確認した。
Skia の DrawAtlas は区画別に変更を管理し、WebRender は複数更新の転送領域を共有、
glyphon は拡張時に GPU 内で旧テクスチャをコピーする。bcon の AtlasDamage は
既に行またぎの疎な更新を最大 2 回に分けており、密な更新ではまとめている。
拡張時の再転送を避ける余地はあるが、通常の更新には効かず、
[過去の GPU 比較](speed-2x.ja.md)ではバックエンドで優劣が逆転した。
今回は実装を見送り、物理 GPU で拡張頻度と転送待ちを測る候補に残す。
今回調べた範囲では、現環境で追加効果を安定して見込める候補はここまで。
x86_64 と AVX2 は未検証。
