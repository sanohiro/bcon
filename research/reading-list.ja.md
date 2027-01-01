# bcon の処理別に次に読むソースと資料

[文字列](#文字列と制御シーケンス) · [履歴と検索](#履歴と検索) · [SIMD](#simdcpu高速化) · [文字の形](#文字の形と読みやすさ) · [端末とエディタ](#端末とエディタの文字描画) · [GPU 描画](#gpu-描画と合成) · [速度と画質](#描画速度と画質の比較) · [実機なしの試験](#実機なしで試せる-gpu-描画) · [画像と動画](#画像と動画) · [応答性](#pty-と表示のタイミング) · [入力とペイン](#入力とペイン) · [画面と TTY](#drm-と-tty-の復旧) · [起動と計測](#起動と計測) · [Steam 関連](#steam-と周辺の-oss) · [端末と TTY](#端末の応答性と-tty-の信頼性) · [ログインとシェル](#ログインシェルセッション管理) · [新興・実験的 OSS](#新興実験的-oss)

2026-12-29、bcon [`97bebf3`](https://github.com/sanohiro/bcon/commit/97bebf3) 時点の開発用候補。実際の採用先、比較実験、上流の試験、仕様との対応を手掛かりに選んだ。右欄は次にソースを読むときの問い。初版では bcon での効果は未検証。2027-01-01 に、動画再生、VR、ゲーム、音声の OSS から、慣性スクロール、描画の待ち時間、メモリ不足、画像の縮小の 4 件を追加した。試した結果は[動きの滑らかさ、画像の縮小、メモリ不足のときの入力](motion-2x.ja.md)に記録した。

2.x での採否と測定結果は[履歴検索とコピー](search-2x.ja.md)、[ASCII 走査と数字列](ascii-2x.ja.md)、[図形描画と動画転送](geometry-2x.ja.md)、[速度改善の第 2 回検証](speed-2x.ja.md)、[内部構造と速度の比較](structure-2x.ja.md)、[制御列・リンク・Sixel・リフローの追加検証](deep-2x.ja.md)、[画面の描き直しと半角記号](repaint-2x.ja.md)、[描画準備と同じ内容の書き直し](frame-2x.ja.md)、[実際のアプリの記録](recordings-2x.ja.md)、[記録した出力の再生](replay-2x.ja.md)、[x86-64 と GPU](x86-2x.ja.md)に記録した。画像の展開は[PNG、zlib、zstd の比較](images-2x.ja.md)に、大量の受信は[PTY の読み方](pty-2x.ja.md)に、入力の速さと操作感は[調査と実施計画](input-2x.ja.md)にまとめた。

上流のリンクは原則として開発ブランチを指す。ファイルが移ったら記載の識別子で探す。既存の調査は [実装別の参照先](../docs/implementation-references.ja.md) と [他端末との比較](../docs/terminal-review.ja.md) からたどれる。

## 文字列と制御シーケンス

[ASCII 走査の実測](../docs/performance.md#printable-ascii-scanning)では、長い入力での短縮と、先頭近くで止まる入力での悪化が両方出ている。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 印字可能な ASCII の走査 [`printable_prefix`](../src/terminal/grid.rs) | [memchr の SIMD 探索](https://github.com/BurntSushi/memchr/blob/master/src/arch/generic/memchr.rs) は先頭の非整列読み取りと本体のループを分ける | 先頭付近に ESC がある色付きログと長い英字列で、何バイト目からまとめて調べると得か。DEL でも正しく止まるか。 |
| SIMD の端数処理 [`printable_avx2`](../src/terminal/grid.rs)・[NEON](../src/neon.rs) | [Google Highway の `FindIf`](https://github.com/google/highway/blob/master/hwy/contrib/algo/find-inl.h)・[`LoadN` の契約](https://github.com/google/highway/blob/master/g3doc/quick_reference.md) | AVX2 と NEON で、末尾を重ねて読む方式と端数だけ別に処理する方式の分岐数はどう違うか。 |
| 分割された UTF-8 の復号 [`process_vte_range`](../src/terminal/mod.rs) | [Ghostty の VT 復号](https://github.com/ghostty-org/ghostty/blob/main/src/simd/vt.cpp) は [simdutf](https://github.com/simdutf/simdutf) を利用。[Keiser・Lemire の検証手法](https://lemire.me/blog/2020/10/20/ridiculously-fast-unicode-utf-8-validation/) | 不完全な末尾だけを次回に持ち越し、不正なバイト直後の ESC を残すには、どこで逐次処理に戻るか。 |
| 英字と日本語の混在 [`put_mixed_prefix`](../src/terminal/grid.rs) | [Contour が使う libunicode](https://github.com/contour-terminal/libunicode/blob/master/src/libunicode/scan.h) の `scan_text` と `scan_state` | 残りの表示列数を上限に、ASCII、漢字、ASCII と続く行を何度も先頭から判定せずに書けるか。 |
| CSI・DCS・APC の一括処理 [`process_pty_output`](../src/terminal/mod.rs) → `process_vte_range`・`process_pty_output_slow` | [Contour の Parser](https://github.com/contour-terminal/contour/blob/master/src/vtparser/Parser.hpp) と逐次処理へ切り替える [BulkScan](https://github.com/contour-terminal/contour/blob/master/src/vtparser/BulkScan.hpp) | PTY の分割位置を全通り変えても、逐次処理と同じ順でイベントが出て、同期更新の境界で止まるか。 |
| 数字列の読み取り [`simple_sgr`](../src/terminal/grid.rs)・[`parse_params`](../src/terminal/kitty.rs) | [fast_float の `parse_eight_digits_unrolled`](https://github.com/fastfloat/fast_float/blob/main/include/fast_float/ascii_number.h)。[GCC などで採用](https://github.com/fastfloat/fast_float)された数値変換の整数部分 | 1〜3 桁の色指定と長い画像 ID で、桁の一括変換が効く範囲はどこか。省略値や桁あふれの扱いは保てるか。 |
| 書記素の境界 [`combine_grapheme`](../src/terminal/grid.rs) | [unicode-segmentation の `GraphemeCursor`](https://github.com/unicode-rs/unicode-segmentation/blob/master/src/grapheme.rs)・[Unicode UAX #29](https://www.unicode.org/reports/tr29/) | 次の読み取りで濁点、国旗の後半、ZWJ が来たとき、前のセルをどこまで読み直せば境界を確定できるか。 |
| 文字列の表示幅 [`put_char`](../src/terminal/grid.rs)・[幅表の更新](../scripts/update-unicode.py) | [unicode-width の `UnicodeWidthStr`](https://github.com/unicode-rs/unicode-width/blob/master/src/lib.rs)・[UAX #11](https://www.unicode.org/reports/tr11/)・[ucs-detect の端末試験](https://github.com/jquast/ucs-detect) | 文字単位の幅の合計と列全体の幅が異なるとき、右端の折り返しとアプリに報告するカーソル位置が一致するか。 |

## 履歴と検索

[履歴の格納量](../docs/performance.md#december-22-2026-memory-of-history-fonts-and-shaders)・[日本語検索の実測](../docs/performance.md#december-22-2026-history-search)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 履歴への追加と先頭の破棄 [`scroll_up`](../src/terminal/grid.rs) → `push_history` | [KDE Konsole の CompactHistoryScroll](https://github.com/KDE/konsole/blob/master/src/history/compact/CompactHistoryScroll.cpp) はセル列と行境界を `_cells` と `_lineDatas` に分ける | 短い行が多いとき、行ごとの容量の余りと、まとめて保持した場合の先頭破棄のコストはどちらが大きいか。 |
| 古い履歴の常駐量 [`compact_history`](../src/terminal/grid.rs) | [Valkey の `__quicklistCompress`](https://github.com/valkey-io/valkey/blob/8.1/src/quicklist.c) は両端を残して内側の塊を圧縮する | 既に小さくした行をさらに束ねる価値はあるか。逆スクロールの初動と全文検索で何行を展開するか。 |
| 折り返し直し [`reflow_resize`](../src/terminal/grid.rs) | [Ghostty の PageList](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/PageList.zig) の `ReflowCursor` と `Pin` | 幅を往復させたとき、全角用の余白を除いた同じ文字に選択端と表示先頭を追従させながら、作業領域を再利用できるか。 |
| リテラル検索 [`scan_search`](../src/terminal/mod.rs) | [ripgrep の `find_by_line_fast`](https://github.com/BurntSushi/ripgrep/blob/master/crates/searcher/src/searcher/core.rs) はヒット候補の抽出と確定を分ける | 既存の `memmem::Finder` で折り返しをまたぐ語を探し、一致した行だけバイト位置とセルの対応表を作れるか。 |
| バイト位置からの逆引き [`search_line`](../src/terminal/grid.rs) | [Ropey が使う](https://github.com/cessen/ropey/blob/master/Cargo.toml) [str_indices の文字位置変換](https://docs.rs/str_indices/latest/str_indices/chars/index.html) | 全角や結合文字を含む区間だけ幅を補正すると、どこまで索引を省けるか。文字数とセル数が異なる行で比べる。 |
| 正規表現検索 [`search_slice`](../src/terminal/mod.rs) | [Rust regex の戦略選択](https://github.com/rust-lang/regex/blob/master/regex-automata/src/meta/strategy.rs) の `Prefilter` | ほぼ全行が候補になる式と、まれな固定接頭辞を含む式で何が律速か。長い論理行で入力待ちを増やさず行末判定を保てるか。 |
| 大量の検索結果 [`Run`](../src/terminal/search_matches.rs) | [roaring-rs](https://github.com/RoaringBitmap/roaring-rs) の `rank`・`select` と [Roaring の比較論文](https://roaringbitmap.org/publications/) | 等間隔の圧縮が効かない不規則な単一文字ヒットで、密度別の格納が有利か。前後移動と古い行の削除も含める。 |

## SIMD・CPU高速化

まず[既存の ASCII 走査](../docs/performance.md#printable-ascii-scanning)と [Kitty の RGB 復号](../docs/performance.md#direct-rgb-decoding-with-avx2-and-neon)を基準にする。同じ CPU でスカラー版、現行版、試作版を比較し、実際に使った命令セットを記録する。短い入力は 1 回の処理時間、長い連続入力は毎秒の処理量を測る。大量出力中は打鍵から表示完了までの p99 も確認する。

### 文字列と検索

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 印字可能区間 [`printable_prefix`](../src/terminal/grid.rs) | [StringZilla](https://github.com/ashvardanian/StringZilla) のバイト集合検索・[memchr](https://github.com/BurntSushi/memchr) の短い入力処理・[simdjson](https://github.com/simdjson/simdjson) の構造文字をビットマスクにまとめる手法 | 先頭、中央、末尾に ESC、DEL、日本語の先頭バイトを置く。最初の境界で止める方式と複数の位置を一括で求める方式で、色付きログの再走査量と処理時間を比べる。 |
| UTF-8 と表示幅 [`process_vte_range`](../src/terminal/mod.rs) | [simdutf](https://github.com/simdutf/simdutf)・[simdutf8](https://github.com/rusticstuff/simdutf8) の検証と [xutf](https://github.com/can1357/xutf) の書記素・文字幅処理 | 日本語、結合濁点、絵文字を各バイト位置で分割し、不正列も混ぜる。未完の末尾、置換文字の数、カーソル位置を現行版と照合し、事前検証による二度読みのコストを測る。 |
| 履歴検索 [`scan_search`・`search_slice`](../src/terminal/mod.rs) | [bstr](https://github.com/BurntSushi/bstr) のバイト列検索・[Hyperscan](https://github.com/intel/hyperscan) の複数パターン照合 | 単一の固定文字列と複数の正規表現を分ける。初回の準備時間、繰り返し検索の時間、折り返しをまたぐ一致範囲を確認する。 |

### 字形と画像

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 字形マスク [文字アトラス](../src/font/lcd_atlas.rs) | libass の [輪郭の画素化](https://github.com/libass/libass/blob/master/libass/x86/rasterizer.asm)と[マスク合成](https://github.com/libass/libass/blob/master/libass/x86/blend_bitmaps.asm) | 12〜16 px の漢字と罫線で細線や隙間が保たれるか。初回のラスタライズとキャッシュ済みの再表示を分けて測る。 |
| CPU での描画と合成 [文字と画像の比較条件](#描画速度と画質の比較) | [Blend2D](https://github.com/blend2d/blend2d)・[Vello CPU](https://github.com/linebender/vello/tree/main/vello_cpu)・[Pixman](https://gitlab.freedesktop.org/pixman/pixman)・[tpt-raster](https://github.com/tpt-solutions/tpt-raster) | 同じ半透明の図形を重ね、初回の準備時間と反復合成の時間を分ける。同じ合成式ではスカラー版との差を画素単位で調べる。 |
| 画像の縮小 [`weighted_sample`](../src/gpu/image_renderer.rs) | [fast_image_resize](https://github.com/Cykooz/fast_image_resize)・[pic-scale](https://github.com/awxkee/pic-scale) | フィルター、色空間、アルファの扱いを揃え、CPU で縮小してから転送する場合と現行の GPU 処理を比べる。透明な縁の色にじみ、転送量、表示までの時間を記録する。 |
| 画素の転送 [`copy_rows`](../src/drm/video.rs)・[`decode_rgb`](../src/terminal/kitty/rgb.rs) | [libyuv](https://chromium.googlesource.com/libyuv/libyuv/) の行単位の形式変換と simdutf の Base64 復号 | 奇数幅と行末に余白のある画像で、復号とアルファ追加をまとめた現行処理と分けた場合を比較する。行末の画素、色順、コピー回数を確認する。 |

### 命令セットの選択と端数処理

Rust での実行時の選択は [Fearless SIMD](https://github.com/linebender/fearless_simd) と [pulp](https://docs.rs/pulp/)、ベクトル演算の表現は [wide](https://github.com/Lokathor/wide) を参照する。[Google Highway](https://github.com/google/highway)、[SIMDe](https://github.com/simd-everywhere/simde)、[Vector Class](https://github.com/vectorclass/version2) とも比較し、[AVX2](../src/terminal/grid.rs) と [NEON](../src/neon.rs) で共通に試せる入力を作る。長さ 0、各ベクトル幅の前後 1 バイト、開始位置がずれた入力で結果を照合し、短い処理では命令セットの選択にかかる時間も含める。

## 文字の形と読みやすさ

[小さい漢字の比較](../docs/text-rendering.md#dense-han-strokes-at-16-px-2026-12-26)・[多言語の読字確認](../docs/text-rendering.md#multilingual-reading-checks-on-december-27-2026)・[文字描画の試行履歴](../docs/text-plan/progress.ja.md)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 合字を含む行の再整形 [`shape_render_row`](../src/font/shaper.rs) | [HarfBuzz のフラグ定義](https://github.com/harfbuzz/harfbuzz/blob/main/src/hb-buffer.h)・[`UNSAFE_TO_BREAK` と `UNSAFE_TO_CONCAT` の使い分け](https://harfbuzz.github.io/harfbuzz-hb-buffer.html) | 演算子を 1 文字編集したら前後のどこまで再整形する必要があるか。bcon の rustybuzz で得られる情報も確認する。 |
| 欠字の再整形 [`resolve_cluster`](../src/font/lcd_atlas.rs) | [Chromium Blink の `ReshapeQueueItem`](https://github.com/chromium/chromium/blob/main/third_party/blink/renderer/platform/fonts/shaping/harfbuzz_shaper.cc) | 欠けた区間だけを別書体に渡すとき、基底文字と結合記号を同じ書体に保ち、元のセル幅に収められるか。 |
| CJK 書体の選択 [`find_cjk`](../src/font/fontconfig.rs) | [Parley の書体選択を担う Fontique](https://github.com/linebender/parley/blob/main/fontique/src/fallback.rs) の `FallbackKey` | 日中で同じ符号位置の字形が違うとき、文字体系・地域・ユーザー指定をどの順で採用し、何をキャッシュのキーに含めるか。 |
| 異体字の選択 [`shape_cluster`](../src/font/lcd_atlas.rs) | [Adobe 源ノ角ゴシックの日本語 IVS 対応表](https://github.com/adobe-fonts/source-han-sans/blob/master/SourceHanSans_JP_sequences.txt) の `3402 E0100` と `3402 E0101` | セレクタが次の読み取りで届くとき、表示列を増やさず字形を更新し、コピーで元の文字列を復元できるか。 |
| 小さな漢字とかな [`open_gaps`](../src/font/han.rs)・[`lift_marks`](../src/font/curves.rs) | 更紗ゴシックの生成設定 [Regular](https://github.com/be5invis/Sarasa-Gothic/blob/main/hcfg/Regular.json)・[Bold](https://github.com/be5invis/Sarasa-Gothic/blob/main/hcfg/Bold.json) の `hm-ideograph` | 12〜16 px の「警」の横画と「が」の濁点で、太さを保つ部分と隙間を優先する部分をどう分けるか。書体生成時と表示時の差も見る。 |
| 可変フォントの太さ [`apply`](../src/font/freetype/instance.rs) | [Fontations の fauntlet](https://github.com/googlefonts/fontations/blob/main/fauntlet/README.md) は `compare-glyphs` で Skrifa と FreeType を比較する | ウェイトを変えたときの差は輪郭・送り幅の段階にあるか、画素化した後の補正で生じるか。 |
| 細線と白背景 [`LCD_FRAGMENT_SHADER`](../src/gpu/lcd_renderer_instanced.rs) | [Skia のマスク補正](https://github.com/google/skia/blob/main/src/core/SkMaskGamma.cpp)・[設計解説](https://docs.skia.org/docs/dev/design/raster_tragedy/)・[FreeType の LCD フィルター](https://freetype.org/freetype2/docs/reference/ft2-lcd_rendering.html) | 白地の灰色と黒地の明色で、線の太さ、色縁、文字内の隙間にそれぞれ効くのはフィルターか合成時の補正か。 |
| 絵文字の書体選択 [`ensure_grapheme`](../src/font/emoji.rs) | [Android Minikin の `getBestFont`](https://android.googlesource.com/platform/frameworks/minikin/+/refs/heads/main/libs/minikin/FontCollection.cpp) | 先頭文字だけを描ける書体と ZWJ 列全体を描ける書体があるとき、同じ候補を何度も整形せず後者を選べるか。 |
| COLRv1 の色と切り抜き [`render_colrv1`](../src/font/emoji.rs) | [Google Fonts の COLRv1 試験書体](https://github.com/googlefonts/color-fonts#colrv1-test-font) は静的・可変と ClipList の有無を比較できる | 端が欠ける原因を、色レイヤーのクリップ、字形の配置、セルへの切り抜きのどこまで絞れるか。 |
| 罫線のつなぎ目 [`arms`](../src/drawing/box_lines.rs) | [Ghostty の方向別描画](https://github.com/ghostty-org/ghostty/blob/main/src/font/sprite/draw/box.zig)・[Unicode 罫線表](https://www.unicode.org/charts/PDF/U2500.pdf) | 細線・太線・二重線が交差するとき、奇数幅でも隣のセルと中心がそろい、二重線の内側がつぶれないか。 |
| ブロックの面積 [`sextant`](../src/drawing/geometry.rs) | [GNOME VTE の自前描画 `sextant`](https://github.com/GNOME/vte/blob/master/src/minifont.cc) | 高さが 3 で割り切れないセルを六分割するとき、互いに補う図形を合わせると隙間も二重塗りもなく埋まるか。 |

### 端末とエディタの文字描画

まず同じ書体の 12・14・16 px で「警が」「!=」「→」と結合濁点を含む行を用意する。白地と黒地での静止画に加え、一文字編集、選択範囲の移動、同じ行が繰り返し現れるスクロールを比べる。補正は一度に一つだけ変え、初回と再表示を分けて、再整形した文字数・キャッシュの使用量・フレーム時間の p99 を記録する。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 細線の濃さ [`LCD_FRAGMENT_SHADER`](../src/gpu/lcd_renderer_instanced.rs) | [kitty の `foreground_contrast_new`](https://github.com/kovidgoyal/kitty/blob/master/kitty/shaders/cell.slang) は前景と背景の輝度に応じて補正量を変える | 現行のガンマとコントラスト設定を基準に、白黒を反転しても細線の太さが揃い、漢字の隙間が残るか。補正を切った場合の描画時間も測る。 |
| 配色と可読性 [LCD 文字の合成](../src/gpu/lcd_renderer_instanced.rs) | [Ghostty の文字頂点シェーダー](https://github.com/ghostty-org/ghostty/blob/main/src/renderer/shaders/glsl/cell_text.v.glsl) は最低コントラストを判定し、対象外の指定も扱う | 淡いコメント文字だけを読みやすくできるか。意図的に同色にした文字、選択色、罫線を含めて配色が変わる範囲を確認する。 |
| 行の再整形 [`shape_render_row`](../src/font/shaper.rs) | [WezTerm の `line_to_ele_shape_cache`](https://github.com/wezterm/wezterm/blob/main/wezterm-gui/src/termwindow/render/screen_line.rs) | bcon の行キャッシュで選択色やカーソルだけが変わるときに何を再計算しているか。カーソル位置で合字を分ける場合も確認する。 |
| 繰り返す文字列 [行のキャッシュ](../src/font/shaper.rs) | [Neovide の `CachingShaper`](https://github.com/neovide/neovide/blob/main/src/renderer/fonts/caching_shaper.rs) は文字列とスタイルをキーに描画用の TextBlob を再利用する | 行番号だけが変わるログで、行全体と同じ書式の部分文字列のどちらを再利用すると有利か。分割位置で合字や結合文字が崩れないか。 |
| 字形の端数位置 [字形アトラス](../src/font/lcd_atlas.rs) | [cosmic-text の `SubpixelBin`](https://github.com/pop-os/cosmic-text/blob/main/src/glyph_cache.rs) は画素内の位置を軸ごとに 4 段階に分ける | セル幅は固定したまま、端数のある字形オフセットを整数に丸めた場合と比べる。結合記号の位置改善に対してアトラスの消費量がどれだけ増えるか。 |

## GPU 描画と合成

[アトラス満杯時の記録](../docs/text-rendering.md#atlas-pressure-2026-12-23)・[頂点バッファの実測](../docs/performance.md#streaming-vertex-buffers-on-december-19-2026)・[GLES の比較実験](../docs/performance.md#eight-gles-rendering-experiments)・[色出力と拡縮の検討](../docs/text-plan/gpu.ja.md)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 字形の詰め方 [`pack_glyph`](../src/font/lcd_atlas.rs) | [étagère の `BucketedAtlasAllocator`](https://github.com/nical/etagere/blob/main/src/bucketed.rs)・[WebRender での比較と可視化](https://nical.github.io/posts/etagere.html) | 同じ高さの英字と寸法の違う漢字・記号を分けると、空き領域の断片化と割り当て時間はどう変わるか。 |
| アトラス満杯時の回収 [`recycle_if_full`](../src/font/emoji.rs) | [glyphon の `try_allocate`・`trim`](https://github.com/grovesNL/glyphon/blob/main/src/text_atlas.rs) と [Skia Graphite の `setLastUseToken`・`compact`](https://github.com/google/skia/blob/main/src/gpu/graphite/DrawAtlas.h) | 今のフレームが参照中の領域を保ち、字形単位か区画単位で古い分だけ退避できるか。一画面で満杯の場合と長時間の蓄積を分ける。 |
| 字形の部分転送 [`upload_if_dirty`](../src/font/lcd_atlas.rs) | [Firefox WebRender の `UploadMethod`](https://github.com/mozilla-firefox/firefox/blob/main/gfx/wr/webrender/src/renderer/upload.rs) は直接転送と中継バッファを扱う | 散在する新規字形を何個の矩形にまとめると、余分な転送バイトと GL 呼び出し回数の合計コストが最小になるか。 |
| 文字ごとの転送量 [`Instance`](../src/gpu/lcd_renderer_instanced.rs) | [Windows Terminal の AtlasEngine](https://github.com/microsoft/terminal/blob/main/src/renderer/atlas/BackendD3D.cpp) の `QuadInstance` | 位置・寸法・色をどの精度で送るか。既に整数化したアトラス座標に続き、回転や半画素位置を保って削れる属性はあるか。 |
| 頂点バッファの再利用 [`flush`](../src/gpu/lcd_renderer_instanced.rs) | [Godot の GLES3 Canvas](https://github.com/godotengine/godot/blob/master/drivers/gles3/rasterizer_canvas_gles3.cpp) の `canvas_instance_data_buffers` と `glGetSynciv` | 複数のバッファを順に使う場合と、完了した領域を選ぶ場合で、virgl と実 GPU の待ち時間・最大確保量・画素の一致はどう変わるか。 |
| 画像の描画順とバッチ化 [`flush`](../src/gpu/image_renderer.rs) | [Firefox WebRender の `AlphaBatchList`・`BatchRects`](https://github.com/mozilla-firefox/firefox/blob/main/gfx/wr/webrender/src/batch.rs) | A→B→A の順で描くとき、B と後の A の表示範囲が重ならなければ、半透明の順序を壊さず A をまとめられるか。 |
| スクロール後の再描画 [`copy_rows_up`](../src/gpu/fbo.rs) | [Firefox WebRender のタイルキャッシュ](https://github.com/mozilla-firefox/firefox/blob/main/gfx/wr/webrender/src/tile_cache/mod.rs) の `InvalidationReason` | 固定見出しの下だけを動かす場合、行単位と矩形単位で何画素を再利用できるか。行をはみ出す字形は全面再描画と照合する。 |
| 戻ってきたバッファの差分 [`BlitHistory`](../src/gpu/fbo.rs) | [Smithay の `OutputDamageTracker`](https://github.com/Smithay/smithay/blob/master/src/backend/renderer/damage/mod.rs)・[EGL_EXT_buffer_age](https://registry.khronos.org/EGL/extensions/EXT/EGL_EXT_buffer_age.txt) | 何フレーム前のバッファかに応じて、古いカーソルや消えた選択の領域をどこまで合算するか。履歴が足りないときはどう戻すか。 |
| 画像の上の LCD 文字 [`z < 0`](../src/main.rs) → `text_renderer.flush` | [WebRender の文字シェーダー](https://github.com/mozilla-firefox/firefox/blob/main/gfx/wr/webrender/res/ps_text_run.glsl)・[合成式](https://github.com/servo/webrender/blob/main/webrender/doc/text-rendering.md)・[EXT_blend_func_extended](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_blend_func_extended.txt) | 画像も同じ FBO に描く場合、対応 GPU の二出力ブレンドとグレースケールを比べると、字幕の色縁と読みやすさはどう違うか。 |
| 半透明画像の縮小 [`weighted_sample`](../src/gpu/image_renderer.rs)・`filtered_image` | [libplacebo の `pl_shader_set_alpha`・`pl_shader_linearize`](https://github.com/haasn/libplacebo/blob/master/src/shaders/colorspace.c)・[W3C の合成式](https://www.w3.org/TR/compositing-1/) | 透明部分に白や黒が入った PNG で、現行のアルファ事前乗算に加えて補間前に色を線形化すると、輪郭の明るさがどう変わるか。 |
| 大きな画像の縮小 [`filtered_image`](../src/gpu/image_renderer.rs) | [libplacebo の `pl_shader_sample_ortho2`](https://github.com/haasn/libplacebo/blob/master/src/shaders/sampling.c) は縮小率に合わせて読む範囲を広げ、縦横を別に処理する | 現行は縦横それぞれ 8 画素までしか読まず、色も線形に直さない。写真、細い線、文字入りのスクリーンショットを 1/2、1/8、1/16 に縮め、明るさのずれと模様の出方を参照画像と比べる。描画時間の増加も測る。 |
| 画面の読み戻し [`capture`](../src/screenshot.rs) | [Google Filament の `readPixels`](https://github.com/google/filament/blob/main/filament/backend/src/opengl/OpenGLDriver.cpp) と `GL_PIXEL_PACK_BUFFER` | PNG 化は既に子プロセスが担当。読み戻しの完了待ちもずらした場合、指定したフレームを保ったまま次のキー入力への遅れを減らせるか。 |

### 描画速度と画質の比較

まず同じ GPU・解像度・リフレッシュレートで、初めて表示する字形が多い場合とキャッシュ済みの場合を分ける。現行版と試作版で同じ入力を繰り返し、転送バイト数・転送回数・フレーム間隔の p50 と p99・打鍵からフリップ完了までの p99 を記録する。GPU の処理時間を測る場合は CPU が描画命令を発行する時間と分ける。

画質は同じ書体・サイズ・背景色で静止画とスクロール中の連続フレームを保存し、等倍で比べる。転送方法だけを変えた場合は画素一致を確認する。描画方式を変えた場合は 12〜16 px の「警」「が」の隙間、罫線の継ぎ目、半透明画像の縁、移動時のちらつきを見る。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 字形の描画と [LCD 文字の合成](../src/gpu/lcd_renderer_instanced.rs) | [Vello の Sparse Strips](https://github.com/linebender/vello)・[ベンチマーク](https://github.com/linebender/vello/tree/main/vello_bench)・[画像の回帰試験](https://github.com/linebender/vello/tree/main/vello_tests) | 同じ字形の輪郭を並べた SVG で CPU と GPU の描画を比較する。端末では別途、字形アトラスを再利用する現行方式と、拡大時に輪郭から描き直す方式を比べる。 |
| 拡大時の角と細線 [文字シェーダー](../src/gpu/shader.rs) | [msdfgen の多チャンネル距離場](https://github.com/Chlumsky/msdfgen) | 拡大時に角を保てるか。小さい漢字で線が潰れないか。距離場の生成時間とアトラスの占有量も測る。 |
| 小さな更新の集約 [`upload_if_dirty`](../src/font/lcd_atlas.rs) | [wgpu の StagingBelt](https://github.com/gfx-rs/wgpu/blob/trunk/wgpu/src/util/belt.rs) は小さな書き込みに中継バッファを再利用する | GLES で利用可能な場合にピクセル転送バッファ（PBO）を交替で使い、現行の直接転送と比べる。追加コピーと再利用時の待ちを含めて、どの転送量から有利か。 |
| 画像の部分更新 [`CachedTexture`](../src/gpu/image_renderer.rs) | [ANGLE の TextureGL](https://github.com/google/angle/blob/main/src/libANGLE/renderer/gl/TextureGL.cpp) の行単位転送とパディング処理 | 奇数幅の画像と行末に余白のある切り出しで、行の長さを GL に指定する場合と連続領域に詰め直す場合を比べる。右端の色ずれや行ずれも確認する。 |
| 画像の直接出力 [`prepare_pixels`](../src/drm/scanout.rs) | [Smithay の DRM コンポジター](https://github.com/Smithay/smithay/blob/master/src/backend/drm/compositor/mod.rs) のバッファ選択と同期 | 全画面画像の直接出力と GPU 合成でコピー回数と完了待ちを比べる。カーソルを重ねて合成に戻すとき、色や表示順が変わらないか実機で確認する。直接出力の確認には合成前の画面キャプチャだけでは足りない。 |

### 実機なしで試せる GPU 描画

[現行の LCD 描画](../src/gpu/lcd_renderer_instanced.rs)は GLES 3.0 のインスタンス描画で複数の字形をまとめて送る。[GPU 研究計画](../docs/text-plan/gpu.ja.md)に沿い、まず現行経路を対照に、拡大時の一文字と画像の縮小から試す。追加機能を無効にした場合も同じ入力で確認する。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 拡大時の字形 [R06・R08](../docs/text-plan/gpu.ja.md) | HarfBuzz の [hb-gpu](https://github.com/harfbuzz/harfbuzz/blob/main/src/hb-gpu.cc) は CPU で符号化した輪郭をフラグメントシェーダーで画素化する。[GLSL 版](https://github.com/harfbuzz/harfbuzz/blob/main/src/hb-gpu.h) は GLES 3.0 に対応する。 | 対応版の HarfBuzz で「警」を拡大し、FreeType で目標サイズに描き直した結果と比べる。斜線の段差、横画の隙間、初回の準備時間、再描画時の転送量を記録する。小さい本文でも同じ利点があるか。 |
| タイルごとの描画準備 [R09](../docs/text-plan/gpu.ja.md) | [Pathfinder](https://github.com/servo/pathfinder) の CPU で描画を準備する方式と計算シェーダーを使う方式 | 罫線や曲線が密な画面で、空のタイルを飛ばすと描画量がどれだけ減るか。カーソルだけの更新ではタイル分けのコストも含める。 |
| 画像の補間 [`filtered_image`](../src/gpu/image_renderer.rs) | [Khronos VK-GL-CTS の GLES 3.0 テクスチャ試験](https://github.com/KhronosGroup/VK-GL-CTS/blob/main/modules/gles3/functional/es3fTextureFilteringTests.cpp) | 半透明の境界を持つ画像を端数倍率で縮小し、CPU で計算した参照色との差を測る。切り出しの外側を原色で塗り、隣の画素の混入を検出する。 |
| 大きな画像の縮小 [画像レンダラー](../src/gpu/image_renderer.rs) | [ANGLE の計算シェーダー試験](https://github.com/google/angle/blob/main/src/tests/gl_tests/ComputeShaderTest.cpp)・[Khronos のワークグループ試験](https://github.com/KhronosGroup/VK-GL-CTS/blob/main/modules/gles31/functional/es31fComputeShaderBuiltinVarTests.cpp) | GLES 3.1 以上で必要な形式と上限を確認できた場合に、縮小結果を事前生成して再利用する。奇数寸法で端の書き込みと同期後の読み出しを確認し、現行方式と初回・反復表示の時間、追加メモリを比較する。 |

[既存の試験手順](../tests/automation/README.md)に従い、まず `tests/automation/gpu-bench llvmpipe` で基準を取る。`BCON_TEST_TEXT_DIR` に空のディレクトリを指定すると、書体を準備した環境で 12・14・16・20 px の比較画像を保存できる。新しい方式は別途試験に加え、使用したレンダラー、GLES の版、実際に通った描画経路を記録する。未対応時は GLES 3.0 の通常描画に戻ることも確認する。

[過去の GLES 試験](../docs/performance.md#eight-gles-rendering-experiments)では llvmpipe と実 GPU で差分描画の効果が異なった。ソフトウェア描画では画素の正しさ、転送量、描画命令数を確認できる。実 GPU での速度と消費電力、パネル上の色は実機での評価に残す。

## 画像と動画

[Kitty の転送と入力遅延](../docs/performance.md#direct-rgb-decoding-with-avx2-and-neon)・[画像のコピーと転送量](../docs/performance.md#image-copies-and-uploads)・[互換性の現状](../docs/kitty-graphics-status.ja.md)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| Base64 から RGBA への変換 [`decode_rgb`](../src/terminal/kitty/rgb.rs) | simdutf の [AVX2](https://github.com/simdutf/simdutf/blob/master/src/haswell/avx2_base64.cpp)・[NEON](https://github.com/simdutf/simdutf/blob/master/src/arm64/arm_base64.cpp) と [Muła・Lemire の論文](https://arxiv.org/abs/1910.05109) | bcon は既に復号とアルファ追加を一度で行う。短いチャンクの検査、端数、パディングにまだ余分な読み直しがあるか。 |
| PNG 展開のピークメモリ [`decode_png_pixels`](../src/terminal/kitty.rs) | [Wuffs の PNG デコーダー](https://github.com/google/wuffs/blob/main/std/png/decode_png.wuffs)・[出力先と作業領域の設計](https://github.com/google/wuffs/blob/main/doc/std/image-decoders.md) | ヘッダーで寸法が決まってから、圧縮データ・展開途中の画素・最終 RGBA が同時に残る時間と容量を減らせるか。 |
| Sixel の反復と色 [`draw_sixel`](../src/terminal/sixel.rs) | [libsixel の `sixel_decode_raw_impl`](https://github.com/libsixel/libsixel/blob/master/src/fromsixel.c)・[DEC VT330/340 の手引き §2.14](https://vt100.net/dec/ek-vt3xx-hr-002.pdf#page=105) | 長い反復をまとめて描く場合、既に塗った画素の色、途中で再定義されるパレット、透明部分をどこで確定するか。 |
| 画像の配置とスクロール [`place_kitty_image`](../src/terminal/mod.rs) | [kitty 本体の `grman_scroll_images`・`grman_update_layers`](https://github.com/kovidgoyal/kitty/blob/master/kitty/graphics.c)・[プロトコル](https://sw.kovidgoyal.net/kitty/graphics-protocol/) | 同じ画像に複数の配置があるとき、部分スクロールと削除で変わる配置だけを更新し、重なり順を保てるか。 |
| 共有メモリでの連続転送 [`read_shm_pixels`](../src/terminal/kitty.rs)・[`after_read`](../src/terminal/session_image.rs) | [mpv の Kitty 出力](https://github.com/mpv-player/mpv/blob/master/video/out/vo_kitty.c) の `create_shm` と `close_shm` | 送信側の名前の再利用と受信側の読み終わりをフレーム番号で対応させると、欠落はオープン前・読込中・表示待ちのどこで起きるか。 |
| 動画のテクスチャ転送 [`CachedTexture`](../src/gpu/image_renderer.rs) | [mpv の OpenGL 出力](https://github.com/mpv-player/mpv/blob/master/video/out/opengl/ra_gl.c) の `gl_tex_upload` と `ra_tex_upload_pbo` | 全面更新と小さな差分で、直接転送と PBO 経由のどちらが GL 待ちを減らすか。追加コピーと未表示フレームの滞留も比べる。 |
| プレビュー切替時の解放 [`sync_textures`](../src/gpu/image_renderer.rs) | [Firefox WebRender の `MAX_EVICTIONS_PER_FRAME`](https://github.com/mozilla-firefox/firefox/blob/main/gfx/wr/webrender/src/texture_cache.rs) | Yazi で連続移動したとき、総量の上限を守って再生成可能なテクスチャの解放を分散できるか。CPU の原画像と GPU の複製を別に数える。 |

## PTY と表示のタイミング

[短い読み取りと描画期限](../docs/performance.md#keeping-the-scroll-deadline-across-short-reads)・[負荷中の入力](../docs/performance.md#input-under-load)・[最初のフレームの待ち時間](../docs/performance.md#december-16-2026-tracing-the-virgl-first-commit)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| PTY の短い読み取り [`read_more`](../src/terminal/mod.rs) | [Linux の `pty_write_room`](https://github.com/torvalds/linux/blob/master/drivers/tty/pty.c)・[N_TTY の出力処理](https://docs.kernel.org/driver-api/tty/n_tty.html) | 小さな読み取りが続くとき、改行変換、カーネルの空き待ち、bcon の解析予算のどれが転送量を制限しているか。 |
| 複数ペインの公平性 [`process_all_pty`](../src/pane/tab.rs)・[`flush_input`](../src/terminal/pty.rs) | [libuv の Unix ストリーム](https://github.com/libuv/libuv/blob/v1.x/src/unix/stream.c) と [`uv_run`](https://github.com/libuv/libuv/blob/v1.x/src/unix/core.c) は連続処理に上限を置く | 動画、貼り付け、別ペインへの入力が重なるとき、バイト数と周回数のどちらで区切るとキーの p95 と出力速度を両立できるか。 |
| 同期更新の解除 [`set_synchronized_update`](../src/terminal/grid.rs)・`expire_synchronized_update` | [Neovim 内蔵端末の `refresh_pending`・`sync_flush_pending`](https://github.com/neovim/neovim/blob/master/src/nvim/terminal.c) | 通常のまとめ描きの途中で DEC モード 2026 が解除されたら、どの待ちを打ち切ると中間画面を見せずすぐ反映できるか。 |
| 次の描画の開始時刻 [`wait_for_activity`](../src/main.rs)・[`drm_flip`](../src/latency.rs) | [KWin の RenderLoop](https://github.com/KDE/kwin/blob/master/src/core/renderloop.cpp) と [RenderJournal](https://github.com/KDE/kwin/blob/master/src/core/renderjournal.cpp) は描画時間の履歴を使う | 短いキー入力と全面書き換えで、次の垂直同期に間に合う余裕をどう見積もるか。平均に隠れる 1 フレーム遅れを数える。 |
| 慣性スクロールの位置 [`Glide::advance`](../src/input/glide.rs)・[描画ループ](../src/main.rs) の `glide_next` | [mpv の `estimated_vsync_interval`](https://github.com/mpv-player/mpv/blob/master/video/out/vo.c)・[`present_sync_update_values`](https://github.com/mpv-player/mpv/blob/master/video/out/present_sync.c)・[Monado の `predict_next_frame`](https://gitlab.freedesktop.org/monado/monado/-/blob/main/src/xrt/auxiliary/util/u_pacing_compositor.c) は表示時刻から間隔を推定し、次の表示時刻を予測する | 現行は描く瞬間の時刻で位置を決める。予測した表示時刻で決めると、同じ速さで動く間の 1 コマごとの移動量の揺れが減るか。コマを落としたときや VRR でも位置が戻らないか。 |
| 描画を待つ余裕の決め方 [`wait_for_activity`](../src/main.rs) | [RetroArch の `video_frame_delay_leftover`](https://github.com/libretro/RetroArch/blob/master/gfx/video_driver.c) は処理時間と予備の時間から待ち時間を自動で増減する | [現行の余裕](input-2x.ja.md#描画を遅らせる条件)は、間に合わなければ 2 倍にし、少しずつ戻す。負荷が急に変わるとき、どちらが表示の遅れと間に合わない回数を減らせるか。 |
| メモリ不足のときの入力 [`raise_thread`](../src/utils/priority.rs) | [PipeWire の `mem.mlock-all`](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/src/pipewire/context.c) は `mlockall` でメモリを固定する。既定では無効 | 空きメモリを使い切るビルドの横で打鍵すると、メジャーフォルトで入力が止まるか。再現した場合は、履歴や画像を除き、入力と描画に使う部分だけを固定して足りるか。 |
| 子プロセス終了時の末尾出力 [`relay_scroll`](../src/terminal/pty.rs) | [systemd の PTY 転送](https://github.com/systemd/systemd/blob/main/src/shared/ptyfwd.c) の `drained` と `master_write_hangup` | 子の終了と最後の読込通知が同時に来たとき、最終行を回収し、空読みのループを避ける条件は何か。 |
| VT の互換性 [`csi_dispatch`](../src/terminal/parser.rs) | [esctest2](https://github.com/ThomasDickey/esctest2)・[Contour の VT 適合試験](https://github.com/contour-terminal/contour/blob/master/docs/internals/vt-conformance.md) | カーソル報告だけで差を検出できる操作と、文字・色・余白の画面比較を要する操作をどう分けるか。 |

## 入力とペイン

[2.x の研究候補 #156　キーテーブルの仕様案と研究計画](keytables.ja.md)

[日本語入力と復旧の試験候補](../docs/follow-up.ja.md)・[マウスとタッチパッドの復旧記録](../docs/tty-reliability.ja.md#マウスとタッチパッドの中断と復旧)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 修飾キーとロック状態 [`update_key`](../src/input/evdev.rs) | [libxkbcommon の `xkb_state_update_key`](https://github.com/xkbcommon/libxkbcommon/blob/master/src/state.c)・[状態管理 API](https://xkbcommon.org/doc/current/group__state.html) | 2 台のキーボードで同じ Shift を押し、片方を抜いて VT を往復したとき、物理押下とロック状態を何から復元するか。 |
| キーの符号化 [`encode_kitty_keyboard`](../src/input/evdev.rs) | [kitty 本体の `alternate_key`](https://github.com/kovidgoyal/kitty/blob/master/kitty/key_encoding.c)・[キーボード仕様](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) | 非英字配列で Shift とリピートが重なるとき、押下時のキーと現在の入力文字のどちらを解放通知に残すか。 |
| IME の再接続 [`ime_async_main`](../src/input/ime.rs)・[`apply_ime_events`](../src/main.rs) | [Fcitx5 の GTK クライアント](https://github.com/fcitx/fcitx5-gtk/blob/master/fcitx-gclient/fcitxgclient.c) の `fcitx_g_watcher_watch` と `_fcitx_g_client_handle_process_key_reply` | 変換中の再起動やペイン切替で、旧接続の確定通知と未処理のキーを区別し、二重入力や別ペインへの流入を防げるか。 |
| ドラッグや慣性移動の中断 [`cancel`](../src/input/pointer.rs) | libinput 上流の [litest](https://wayland.freedesktop.org/libinput/doc/latest/test-suite.html) と [record・replay](https://wayland.freedesktop.org/libinput/doc/latest/tools.html) | 指を離す操作とデバイス切断を同じ軌跡で比べ、押下状態やスクロールの端数が次の機器に残る条件を再現できるか。 |
| 分割境界の丸め [`split_rect`](../src/pane/layout.rs)・[`apply_resize`](../src/pane/tab.rs) | [Zellij のペイン拡縮試験](https://github.com/zellij-org/zellij/blob/main/zellij-server/src/panes/tiled_panes/unit/pane_resizer_tests.rs) | 奇数幅で入れ子の分割を限界まで縮めて戻したとき、全領域が埋まり、触れていない軸やペインがずれないか。 |

## DRM と TTY の復旧

[VT 復帰・障害時の実測](../docs/tty-reliability.ja.md)・[直接表示とプレーンの試行](../docs/performance.md#drm-scheduling-and-plane-experiments)・[仮想 KMS の試験](../tests/automation/README.md#virtual-kms-tests)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 動画の直接表示 [`candidate`](../src/drm/video.rs)・[`prepare_pixels`](../src/drm/scanout.rs) | [Smithay の DRM コンポジター](https://github.com/Smithay/smithay/blob/master/src/backend/drm/compositor/mod.rs) のプレーン割り当てと atomic テスト | カーソルや字幕が重なってプレーン構成が通らなくなったとき、どのバッファを残せば同じフレームを GL 合成で出し直せるか。 |
| CPU 書き込みと表示の同期 [`export_fence`](../src/drm/video.rs)・[`attach_fence`](../src/drm/atomic.rs) | [Linux の `dma_buf_export_sync_file`](https://github.com/torvalds/linux/blob/master/drivers/dma-buf/dma-buf.c)・[DMA-BUF の同期仕様](https://docs.kernel.org/driver-api/dma-buf.html) | CPU アクセスの開始・終了、表示前の待機、前のバッファを再利用できる時点を分けると、どの待ちが重複しているか。 |
| ページフリップの遅延 [`flip_timed_out`](../src/drm/scanout.rs) | [KWin の DRM コミット処理](https://github.com/KDE/kwin/blob/master/src/backends/drm/drm_commit_thread.cpp) の `m_commitPending` と `s_pageflipTimeout` | メインループが通知を取りに行けない場合と、通知が届かない場合をどう見分けるか。古い完了を新しい出力に適用しない条件は何か。 |
| 接続中の信号断 [`bad_link`](../src/drm/atomic.rs)・[`detect_changes`](../src/drm/hotplug.rs) | [Linux の `drm_connector_set_link_status_property`](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/drm_connector.c)・[KMS の `link-status`](https://docs.kernel.org/gpu/drm-kms.html) | ケーブルが接続されたままリンクだけが BAD になったとき、どの通知で再検出し、どの時点で表示モードを再設定するか。 |
| VT 切替時の DRM 解放 [`take_pending_vt_event`](../src/drm/device.rs) | SDL の [`VT_RELDISP` の処理](https://github.com/libsdl-org/SDL/blob/main/src/core/linux/SDL_evdev_kbd.c) と [`KMSDRM_DropMaster`](https://github.com/libsdl-org/SDL/blob/main/src/video/kmsdrm/SDL_kmsdrmvideo.c) | VT を連続で行き来したとき、入力停止、DRM master 解放、カーネルへの応答はどの順で完了するか。 |
| 一般ユーザーでの一時停止 [`ack_disable`](../src/session/seatd.rs) | [libseat の `handle_pause_device`](https://github.com/kennylevinsen/seatd/blob/master/libseat/backend/logind.c)・[login1 の `PauseDevice`](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html) | 一時停止・強制停止・機器消失の違いはどこまで bcon に伝わるか。応答前に終える処理と再開時にやり直す処理は何か。 |
| スリープからの最初の画面 [`ResumeDetector`](../src/session/mod.rs) | [Linux の `pm_restore_console`](https://github.com/torvalds/linux/blob/master/kernel/power/console.c) と [Smithay Anvil の `ActivateSession`](https://github.com/Smithay/smithay/blob/master/anvil/src/udev.rs) | 同じ VT に戻る場合と別 VT を経る場合で、最初のキーを待たずに再描画できるか。再開通知が重複したらどう扱うか。 |
| GL コンテキストの喪失 [`rebuild`](../src/gpu/context.rs) | [ANGLE の `markContextLost`](https://github.com/google/angle/blob/main/src/libANGLE/Context.cpp)・[bcon の障害注入結果](../docs/tty-reliability.ja.md#egl-コンテキスト喪失) | 最初の失敗から描画停止までに残る古い GL 名はどれか。再構築が一度失敗しても端末内容と CPU 側の字形を保てるか。 |
| ログインと最後のペイン [`start_session`](../src/terminal/pty/session.rs)・[サービス](../bcon@.service) | [systemd のログイン統合試験](https://github.com/systemd/systemd/blob/main/test/units/TEST-35-LOGIN.sh) の `testcase_session` と `testcase_lock_idle_action` | 主シェルを先に閉じたとき、共有中のペインと同一 UID の別ログインで、どのセッションの活動時刻と寿命が変わるか。 |
| 合成後の画面検査 [`vkms_plane_transitions`](../src/drm/atomic.rs) | [IGT GPU Tools の pipe CRC](https://drm.pages.freedesktop.org/igt-gpu-tools/api_reference/igt-gpu-tools-pipe-crc.html)・[Linux VKMS の試験例](https://docs.kernel.org/gpu/vkms.html) | GL の PNG に含まれないカーソルや動画プレーンの差を、同一構成での CRC 比較や書き戻し画像で拾えるか。実機の発光や色は別に見る。 |

## 起動と計測

[起動の内訳](../docs/performance.md#critical-path-and-stage-durations)・[オフスクリーンの計測範囲](../tests/automation/README.md#offscreen-gpu-timing)・[他端末との比較条件](../tests/automation/README.md#comparing-terminals-in-the-background)

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 最初のフォント探索 [`FontFinder`](../src/font/fontconfig.rs) | [Chromium の Linux 版 `InitializeGlobalFontConfigAsync`](https://github.com/chromium/chromium/blob/main/ui/gfx/linux/fontconfig_util.cc) | 代替書体の並列探索より前に、Fontconfig 自体の初期化を DRM 探索と重ねる余地があるか。初回と再起動で最初の表示を比べる。 |
| シェーダーの初期化 [`compile_program`](../src/gpu/shader.rs) | [Qt の `cacheKey` と `verifyHeader`](https://github.com/qt/qtbase/blob/dev/src/gui/opengl/qopenglprogrambinarycache.cpp)・[プログラムキャッシュの解説](https://doc.qt.io/qt-6/qopenglshaderprogram.html) | ドライバーのキャッシュがある環境でも再リンクを省く価値はあるか。形式非対応やドライバー更新時の再コンパイルも含める。 |
| 設定ファイルの再読み込み [`ConfigWatcher`](../src/config/mod.rs) | [Alacritty の設定監視](https://github.com/alacritty/alacritty/blob/master/alacritty/src/config/monitor.rs) の `needs_restart` と `hash_paths` | エディタの置換保存やシンボリックリンクの張り替えで、監視先を失わず同じ変更に対する再初期化を一度にまとめられるか。 |
| ヒープと常駐量 [`bench_history_memory`](../src/terminal/mod.rs)・[`memory_kib`](../tests/automation/qemu/compare.py) | [KDE heaptrack](https://github.com/KDE/heaptrack) の割り当て履歴と [Linux の `smaps`](https://docs.kernel.org/filesystems/proc.html) | 履歴を消した後に残る RSS のうち、使用中のヒープ、解放済みの領域、共有フォントの寄与をどこまで切り分けられるか。 |
| GPU メモリ [`discard_retired`](../src/gpu/image_renderer.rs) | [DRM の fdinfo 出力](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/drm_file.c)・[ドライバー別統計の定義](https://docs.kernel.org/gpu/drm-usage-stats.html) | 対応ドライバーで `drm-total-*` と `drm-resident-*` を追うと、画像切替やペイン閉鎖でどの領域が残るか。共有バッファの二重計上に注意する。 |
| GPU の実行時間 [`bench_gpu_text`](../src/gpu_bench.rs) | [mpv の `gl_timer`](https://github.com/mpv-player/mpv/blob/master/video/out/opengl/ra_gl.c)・[EXT_disjoint_timer_query](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_disjoint_timer_query.txt) | 対応 GPU で結果を後から読み、時計が不連続な標本を除くと、`glFinish` までの時間のうち実際の描画はどれだけか。 |
| 入力後に CPU が動いていない時間 [`key`](../src/latency.rs) → `flip_done` | [BCC の offcputime](https://github.com/iovisor/bcc/blob/master/tools/offcputime.py)・[Brendan Gregg の解説](https://www.brendangregg.com/FlameGraphs/offcpuflamegraphs.html)・[Perfetto のシステムトレース](https://perfetto.dev/docs/getting-started/system-tracing) | 遅いキー入力の外れ値は PTY 待ち、スレッドが実行可能になってからの待ち、フリップ待ちのどこに集まるか。 |

## Steam と周辺の OSS

[Gamescope の調査記録](../docs/gamescope.ja.md)には画像の補間、絵文字の透明度、入力、KMS の表示間隔をまとめた。次は実機で VRR の消費電力と複数 GPU 環境での復帰を調べる。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 描画開始時刻 [`wait_for_activity`](../src/main.rs) | [Gamescope の垂直同期予測](https://github.com/ValveSoftware/gamescope/blob/master/src/vblankmanager.cpp) | 同じ画面で VRR を有効・無効にし、静止時の消費電力と打鍵から表示完了までの p99 を比べる。 |
| 画像の合成と [KMS 出力](../src/drm/scanout.rs) | [libliftoff のプレーン割り当て](https://gitlab.freedesktop.org/emersion/libliftoff) | 画像を別プレーンに載せられる条件は何か。文字や選択範囲が重なったときに GPU 合成へ戻しても表示順を保てるか。 |
| [端子の再検出](../src/drm/hotplug.rs) | [SDL3 の KMSDRM バックエンド](https://github.com/libsdl-org/SDL/tree/main/src/video/kmsdrm) | 複数 GPU の実機で外部画面を外して復帰したとき、どのデバイスと表示モードを選び直すか。 |
| [表示間隔の計測](../src/latency.rs) | [MangoHud](https://github.com/flightlessmango/MangoHud) のフレーム時間と電力の記録 | 連続スクロール中に計測周期を変え、記録処理自体が表示間隔の p99 に与える影響を測る。 |
| [表示バッファの再利用](../src/drm/scanout.rs) | [Mesa の RADV](https://gitlab.freedesktop.org/mesa/mesa/-/tree/main/src/amd/vulkan) の同期処理 | GPU の書き込み完了と KMS の表示終了をそれぞれどこで確認し、いつバッファを再利用できるか。 |
| [入力から表示完了まで](../src/latency.rs) | [DXVK の DXGI 実装](https://github.com/doitsujin/dxvk/tree/master/src/dxgi) のフレーム遅延制御 | 大量出力中に表示待ちのフレーム数を制限すると、打鍵の遅延と出力速度はどう変わるか。 |
| [起動時の環境確認](../src/main.rs) | [Steam Linux Runtime](https://github.com/ValveSoftware/steam-runtime) の依存関係管理 | ディストリビューション間で初期化の成否が分かれたとき、ホストの GPU ドライバーと共有ライブラリのどの版を記録するか。 |
| [再現試験](../tests/automation/README.md) | [Proton](https://github.com/ValveSoftware/Proton) のログ出力と環境変数による設定 | 特定の環境だけで起きる描画不具合を、既定設定から一つずつ条件を変えて再現するには何をログに残すか。 |

## 端末の応答性と TTY の信頼性

まず大量出力中の別ペインへの打鍵、画面幅を往復させたときの文字とカーソル、VT 切替後の入力復帰を調べる。上流の数値は測定範囲が異なる。パーサー単体、PTY を含む処理、表示完了までの時間を分け、同じ入力と画面サイズで bcon の変更前後を比較する。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| 大量出力と描画待ち [`wait_for_activity`](../src/main.rs) | C 実装の [foot の描画ワーカー](https://codeberg.org/dnkl/foot/src/branch/master/render.c)・[st の `minlatency` と `maxlatency`](https://git.suckless.org/st/file/x.c.html)・[xterm の `jumpScroll`](https://github.com/ThomasDickey/xterm-snapshots/blob/master/charproc.c) | まず短い出力をまとめる待ち時間だけを変え、次に連続スクロールの描画回数と行ごとの処理分担を調べる。単発入力と連続出力で、打鍵から表示までの p99、CPU 使用率、最終画面の一致を確認する。 |
| 出力中の打鍵 [`process_all_pty`](../src/pane/tab.rs) | [Alacritty の `pty_read` と `MAX_LOCKED_READ`](https://github.com/alacritty/alacritty/blob/master/alacritty_terminal/src/event_loop.rs)・[ghostty-xterm-bench の負荷試験](https://github.com/mxschmitt/ghostty-xterm-bench) | 一つのペインに色付きログを流し、別ペインで入力をエコーする。読み取りを一度に処理する量を変え、毎秒の処理量と打鍵から表示完了までの p99 を併記する。 |
| 分割入力 [VT パーサー](../src/terminal/parser.rs) | [vtty の差分試験](https://github.com/pindash-io/vtty#testing)と[ベンチマーク](https://github.com/pindash-io/vtty/tree/main/bench)・[xutf の文字幅計算](https://github.com/can1357/xutf) | 絵文字、結合文字、CSI を含む短い列を各バイト位置で分割する。一括入力と画面・表示幅・端末応答が一致するか確認してから解析速度を測る。 |
| VT の互換性 [`csi_dispatch`](../src/terminal/parser.rs) | [termemu の tmux 差分試験](https://github.com/ricochet1k/termemu/blob/HEAD/docs/semantics.md#differential-testing-against-tmux)・[vt55](https://github.com/hazyhaar/vt55)・[Ntilde の適合試験表](https://github.com/benyblack/ntilde/blob/main/docs/ghostty-gaps/vt_conformance_tooling.md) | 右端での折り返し待ち、部分消去、代替画面からの復帰を短い入力列にする。画面とカーソルの差を記録し、仕様上の違いと不具合を分ける。 |
| 幅変更と選択範囲 [グリッド](../src/terminal/grid.rs) | [tmux の `grid_reflow`](https://github.com/tmux/tmux/blob/master/grid.c)・[xterm.js の BufferReflow](https://github.com/xtermjs/xterm.js/blob/master/src/common/buffer/BufferReflow.ts)・[Tessera](https://github.com/takispanag/tessera) | 全角文字を右端に置き、履歴をまたいで選択したまま 80 → 39 → 80 桁に戻す。明示的な改行、コピー結果、カーソルの論理位置を比較する。 |
| 履歴の常駐量 [`compact_history`](../src/terminal/grid.rs) | [Phosphor の比較実験と棄却した試行](https://github.com/2018kguo/phosphor/blob/HEAD/docs/benchmarks.md) | 同じメモリ上限で残る行数と、同じ内容を保持したときの RSS を別々に測る。ASCII、漢字、結合文字で最古の行と検索結果も照合する。 |
| セッション再接続 [PTY](../src/terminal/pty.rs) | [Forgetty](https://github.com/vikgmdev/forgetty) の PTY 所有プロセスと表示の分離・[ptyd の保存と復元の計測](https://github.com/2018kguo/ptyd/blob/HEAD/bench/README.md) | 再接続を試作する場合、切断中に出力とサイズ変更が重なっても末尾の欠落や二重表示がないか。シェルの生存と代替画面の復元を別々に判定する。 |
| VT 切替と再検出 [DRM デバイス](../src/drm/device.rs) | [opalterm](https://github.com/OpalAayan/opalterm) の libseat とモニター再検出 | 別 VT で画面構成を変えて戻ったとき、入力が二重に届かず、各ペインの端末サイズと表示領域が一致するか。 |
| ログインと復旧 [QEMU 試験](../tests/automation/qemu/console_recovery.py) | [ghostty-kms のコンソール試験](https://github.com/KritR/ghostty-kms/blob/main/tests/qemu/e2e-console.sh)・[Linux の TTY 時刻更新試験](https://github.com/torvalds/linux/blob/master/tools/testing/selftests/tty/tty_tstamp_update.c) | QEMU 内で描画初期化に失敗した VT から通常のログインに戻れるか確認する。別試験で入力と出力を分け、TTY の時刻更新と logind のアイドル判定を照合する。 |

## ログイン・シェル・セッション管理

[ログイン用ラッパー](../packaging/bcon-login.c)は環境を整えて `/bin/login` に引き継ぐ。[シェル監視処理](../src/terminal/pty/session.rs)を使う場合も PAM セッションは login が管理する。通常の VT ログインを対照に、最初のペインと追加ペインで起動時の環境、ジョブ制御、終了時の挙動を比べる。

| 処理と bcon の入口 | 参考にする実装・資料 | 次に比べること |
| --- | --- | --- |
| ログインシェルの起動 [`supports_shell`](../src/terminal/pty/session.rs) | [util-linux の login](https://github.com/util-linux/util-linux/blob/master/login-utils/login.c)・[shadow-utils](https://github.com/shadow-maint/shadow/blob/master/src/login.c)・[uutils/shadow](https://github.com/uutils/shadow)・[BusyBox](https://github.com/mirror/busybox/tree/master/loginutils) | `login --shell` の有無で起動経路を分け、登録シェル、`argv[0]`、`HOME`、`SHELL`、`TERM`、作業ディレクトリを照合する。 |
| VT の引き継ぎ [サービス](../bcon@.service) | [kmscon](https://github.com/kmscon/kmscon)・[greetd](https://git.sr.ht/~kennylevinsen/greetd)・[tuigreet](https://github.com/tuigreet/tuigreet)・[Ly](https://github.com/fairyglade/ly) | 起動の中断、ログアウト、再ログインを繰り返し、同じ VT に入力待ちのプロンプトが二つ残らないか。端末のエコーと画面が復帰するか。 |
| 最後のペインとセッション寿命 [`start_session`](../src/terminal/pty/session.rs) | [systemd の pam_systemd](https://github.com/systemd/systemd/blob/main/src/login/pam_systemd.c)・[tmux](https://github.com/tmux/tmux)・[Zellij](https://github.com/zellij-org/zellij) | 主シェルを先に閉じた場合と最後に閉じた場合で、子プロセスの終了と logind セッションの終了を別々に追う。同じユーザーの別 VT も確認する。 |
| 初期化と初回表示 [シェル起動](../src/terminal/pty/session.rs) | [Bash の起動ファイル](https://www.gnu.org/software/bash/manual/html_node/Bash-Startup-Files.html)・[Zsh の初期化](https://github.com/zsh-users/zsh/blob/master/Src/init.c)・[dash](https://git.kernel.org/pub/scm/utils/dash/dash.git/)・[Nushell](https://github.com/nushell/nushell) | シェルごとに初期化ファイルの読み込み順と回数を記録する。最小設定と普段の設定で、プロセス起動から最初のプロンプト表示までを測る。 |
| ログインとジョブ再開 [シェル監視処理](../src/terminal/pty/session.rs) | [ksh93 の初期化](https://github.com/ksh93/ksh/blob/dev/src/cmd/ksh93/sh/main.c)と[ジョブ制御](https://github.com/ksh93/ksh/blob/dev/src/cmd/ksh93/sh/jobs.c) | 通常の VT、最初のペイン、追加ペインで `.profile` と `ENV` が指すファイルの読み込み順を比べる。対話ジョブの停止と `fg` の前後で前景プロセスグループと端末のエコー設定を確認する。 |
| ジョブ制御 [PTY](../src/terminal/pty.rs) | [fish の前景プロセスグループ制御](https://github.com/fish-shell/fish-shell/blob/master/src/exec.rs)・[brush](https://github.com/reubeno/brush)・[Yash](https://github.com/magicant/yash)・[yash-rs](https://github.com/magicant/yash-rs) | パイプラインを Ctrl+Z で停止し、`bg`、`fg`、Ctrl+C の順に操作する。前景グループと端末設定が戻り、隣のペインで動くジョブに影響しないか。 |
| 作業ディレクトリとコマンド境界 [端末パーサー](../src/terminal/parser.rs) | [Ghostty](https://ghostty.org/docs/features/shell-integration)・[kitty](https://sw.kovidgoyal.net/kitty/shell-integration/)・[WezTerm](https://wezterm.org/shell-integration.html) | OSC 7 と OSC 133 の通知を別々に記録する。空白や日本語を含むパス、複数行の入力、コマンド中断後に、作業ディレクトリと出力範囲を正しく判断できるか。 |
| プロンプトと履歴 [自動試験](../tests/automation/README.md) | [Starship](https://github.com/starship/starship)・[Atuin](https://github.com/atuinsh/atuin) | 同じシェルで各ツールを個別に有効化し、初回表示とコマンド終了後の再表示を測る。履歴検索を取り消したときに入力行とカーソル位置が戻るか。 |

## 新興・実験的 OSS

AI の利用状況は各プロジェクトの README で作者が説明した範囲を記す。以下は bcon で未検証の候補。まず同じ入力でアトラスの転送量と打鍵の遅延を測り、効果が出なかった条件も残す。

| 参考にする実装・資料 | AI の利用とライセンス | bcon で次に比べること |
| --- | --- | --- |
| [tenebraetermy](https://github.com/tenebraemiles/tenebraetermy) の [字形アトラス](https://github.com/tenebraemiles/tenebraetermy/blob/main/src/atlas.rs) | AI 支援による学習用の実装。GPL v3 | [文字](../src/font/lcd_atlas.rs)と[絵文字](../src/font/emoji.rs)を交互に追加し、アトラスを作り直す直前の転送予約が古い領域に書き込まれないか確認する。 |
| [stvt](https://github.com/SteVioDE/stvt) の [変更範囲の集約](https://github.com/SteVioDE/stvt/blob/main/src/font.zig) | Claude Code で試作。MIT | [`upload_if_dirty`](../src/font/lcd_atlas.rs) で離れた字形を一つの矩形にまとめる場合と分ける場合の転送バイト数と呼び出し回数を比べる。 |
| [zt](https://github.com/midasdf/zt) の描画頻度の調整と [zt-bench](https://github.com/midasdf/zt-bench) | 両方とも LLM 生成コードを含む。各 README に MIT と記載 | [自動試験](../tests/automation/README.md)で CPU を 1 コアに固定し、大量出力中の処理量、最大 RSS、打鍵から表示完了までの p99 を測る。Xvfb と DRM の測定値は別に記録する。 |
| [yaft-drm](https://github.com/gprocunier/yaft-drm) の VT 上の Sixel 表示 | AI 利用は未確認。MIT | 同じ仮想端末の画面条件で Sixel 画像と罫線を混ぜ、スクロール後の画像の欠けや残像を[比較する](../tests/automation/README.md)。 |
| [GlyphView](https://github.com/arpnghosh/glyphview) の Slug 方式の CPU 実装 | 初期に Claude を一部利用。MIT | [輪郭描画の試験](../docs/text-plan/gpu.ja.md)で単純な輪郭の字形を拡大し、曲線の端と細線を比較する。複合グリフは上流の未対応項目。 |
| [AffineUI](https://github.com/affineui/affineui) の fontstash と stb_truetype | 作者によると大半が AI 生成。MIT、同梱ライブラリは個別条件 | [字形キャッシュ](../src/font/lcd_atlas.rs)で英数字と漢字を混ぜた場合の初回描画時間と再表示時のキャッシュ命中率を比べる。 |

関連資料の [CowTerm](https://github.com/jamierpond/CowTerm) は作者が AI を使った個人開発と説明している。ライセンスは未確認のため、公開説明にある CoreText の字形アトラスと GPU 合成を調査候補に留める。選択範囲とカーソルだけが動いたとき、bcon で再利用できる描画データを調べる。
