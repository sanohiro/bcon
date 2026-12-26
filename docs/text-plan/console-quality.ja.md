# Ubuntu Server での文字表示の再検証

2026-12-27。基準は `c9c3ca6`。Parallels の Ubuntu Server（arm64、1024×768）で、同じ仮想端末のサイズと色を使い、白地と黒地を等倍と整数倍で比較した。既定の文字サイズは変えていない。追加書体は試験プロセス専用の Fontconfig 設定で読み込んだ。LCD の出力比較は画素値の検査に限る。実際の液晶の配列や視距離は評価していない。

## 日本語の採用範囲

| 対象 | 判断と根拠 |
|---|---|
| 小さい半濁点 [#98](https://github.com/sanohiro/bcon/pull/98) | 輪の中心が画素の境界付近にあり、右に余白がある場合に限り、内外を一緒に最大0.5px移す。Noto Sans CJK JP のかな176字、14〜18px、3位相の2,640件中4件で変化。16pxの「ぱ」で穴の中心の被覆値が46から18に下がった。 |
| 小さな曲がり [#100](https://github.com/sanohiro/bcon/pull/100) | 「ぼ・ぽ」の下側などで線の両縁が消えかけるとき、両隣の曲がりに沿って既存の薄い画素だけ補う。2,640件中60件、69画素で変化。等倍の差は小さい。 |
| 濁点 [#103](https://github.com/sanohiro/bcon/pull/103) | 内側が本体とつながった形では、対になる斜線を確認できたときだけ外側を動かす。上の集合では「ぼ・ダ・ブ」の45件。16pxの「ぼ」の点の間は122から8に下がった。 |
| TrueType [#106](https://github.com/sanohiro/bcon/pull/106) | UDEV Gothic 正体と太字、Droid Sans Fallback、Noto Sans JP 可変書体の既定と400で二次曲線を比較。ヒント適用後に4倍で描き、元の1画素の範囲内で平均する。横画調整が優先される165件を除く23,355件で、16倍の面積平均に対する平均絶対誤差は1.206から0.215階調。14pxの極細の「ニ」2件は字全体の誤差が1、2階調増えた。未キャッシュの描画は手元の計測で1字約5〜6µs増えた。 |
| 日本語主書体 [#107](https://github.com/sanohiro/bcon/pull/107) | 2セルの幅が全角幅から0〜1pxの範囲なら通常体の主書体にも同じ調整を適用。Noto Sans Mono CJK JP の「警」で横画を分離。16pxのLCD対照は画面全体が一致。 |
| 12〜13px [#109](https://github.com/sanohiro/bcon/pull/109) | 横画を分けても輪郭の下端が変わらず、上の伸びが1px以下のときだけ採用。Noto Sans CJK JP の U+4E00〜U+9FFF、3位相で12pxは1,323件、13pxは1,845件が対象。被覆48超の最下行も全件一致。Droid の12px「濵」2位相では輪郭の下端は同じでも閾値を超える画素の行が変わった。かな、英数字、LCDは対象外。 |
| 太字 [#110](https://github.com/sanohiro/bcon/pull/110) | 14〜18pxの実太字で中央を通る密な横画が5本以上ある場合に試行。縦線に分断された横画も数える。16pxの「警・量」が読み分けやすくなった。初案のUDEVの「量」などに過大な伸びがあったため、伸びと上下の偏りに上限を設けた。14pxの「警・誓」は上側がまだ詰まって見える。 |

画素値は0〜255。日本語の調整はグレースケールでヒントが Light のときに限る。例示した漢字を個別指定して横画を動かす処理はない。字形や余白が異なれば、同じ文字でも補正の有無は変わる。

## 記号、合字、絵文字

- G02 [#99](https://github.com/sanohiro/bcon/pull/99) で U+E0B1・U+E0B3 の輪郭をキャッシュした。10×20セルでは区切り1個あたり56矩形から1件になった。16pxのグレー・RGB・BGRで最大差は1階調。動画背景の透過、カーソル、再構築はMesaで確認。
- G06 [#102](https://github.com/sanohiro/bcon/pull/102) で U+1FB3C〜U+1FB67 の44字をセルから生成する。書体がない場合の四角が消えた。別の多角形クリップ計算による46,948画素との最大差は0.5階調。
- G08 [#101](https://github.com/sanohiro/bcon/pull/101) と G06 [#104](https://github.com/sanohiro/bcon/pull/104) は解決した書体名とグリフ名を照合する。Hack、JetBrainsMono、Symbols の Nerd Font と Mono 版を主書体・補助書体に分けて比較。アイコンに隣接する x を保護し、U+EE00〜U+EE05 の進捗バーをつなぐ。回転表示と同じ符号位置の別書体の記号は変更しない。
- S03 [#108](https://github.com/sanohiro/bcon/pull/108) は、連続した最大32文字のASCIIの文脈で選ばれた演算子のうち、1セル1字形で幅と位置が変わらない置換だけを使う。JetBrains Mono の太字、斜体、太斜体と Fira Code 太字を確認。Fira Code の合成斜体は従来どおり。カーソル、選択、検索、属性境界、再拡大とキャッシュ入れ替えを試験した。
- [#105](https://github.com/sanohiro/bcon/pull/105) は縮小率に応じて色を面積加重平均する。10×23の1セルで16絵文字を白黒背景に描いたとき、線形光の面積平均に対するRGB平均絶対誤差がCBDTで3.28から0.21、COLRv1で3.38から0.20階調。10×20の実画面は最大差1階調。10×23で1セル絵文字625個を同時に描く試験では負荷が増えた。144個の2セル絵文字の試験と区別する。

## 見送ったもの

- 12〜13pxの「警」の横画を個別に優先する12案では短線が重なるか上部が潰れた。「響」の下の「日」を優先する別案は下の隙間が開いた一方で上側がさらに詰まった。どちらも採用しない。
- G04 の破線は旧記録から等間隔の空白を再構成し、8・12・16・20pxで比較した。小さい縦線は数えやすくなる一方、短いセルに必要な空白を確保できず、20pxの横線は濃さも変わる。全体の置換を見送った。
- 部分・逆方向スクロールは上下とも最終画面が一致。3〜32行の範囲で1行ずつ毎秒60回、355回更新した。release で基準、試作、試作、基準の順に上下両方を測定。描画平均は0.85〜0.91msから0.41〜0.48msになったが、フリップ待ち平均は1.13〜1.30msから1.99〜2.16msに増えた。この仮想GPUではコピーを増やす利点がない。実GPUでの速度は別途判断する。

## 再試験

Linux で Noto Sans CJK JP、Noto Sans Mono CJK JP、DejaVu Sans Mono、JetBrains Mono、Fira Code の実書体を用意し、[比較手順](../../tests/automation/README.md#text-and-separator-review)に従う。下記のパスは試験用書体の置き場所に合わせる。進捗バーの正常系では主書体が符号位置を使わない組み合わせを選び、Fira Code は独自記号が優先される対照として別に実行する。

```sh
export EGL_PLATFORM=surfaceless LIBGL_ALWAYS_SOFTWARE=1
export BCON_TEST_NERD_FONT="$fonts/HackNerdFontMono-Regular.ttf"
export BCON_TEST_TEXT_FONT="$fonts/JetBrainsMono-Regular.ttf"
cargo test --locked
cargo test --locked --bin bcon -- --ignored --test-threads=1 \
  font::freetype::dense_han_ font::freetype::small_ \
  gpu_bench::primary_japanese gpu_bench::native_style gpu_bench::styled_nerd \
  gpu_bench::nerd_progress gpu_bench::diagonal_blocks gpu_bench::powerline_
BCON_TEST_TEXT_FONT="$fonts/FiraCode-Regular.ttf" \
  cargo test --locked --bin bcon primary_private_use_glyph -- --ignored
BCON_FONT="$fonts/DroidSansFallbackFull.ttf" \
  cargo test --locked --bin bcon quadratic_curves -- --ignored
```

実画面では「警察からの警告　暴風警報　警報　量　書　響　費」「ヴぼ　ぱぴぷぺぽ　ひつら　かの」「0123456789 AaBbGgOo0」「-> => !== ===」を正体、太字、斜体、反転で比べる。下端の出っ張り、横線の隙間、輪のつながり、隣の字への侵入を等倍で判定してから、整数倍で原因を調べる。

## 明朝・ゴシックと英数字の追加検証

2026-12-27。前節までの変更を取り込んだ `466d2de` を比較元とした。Parallels 上の Ubuntu Server で 16px を中心に、白地に #282c34 と反転配色で同じ文字列を描いた。追加書体は検証用の Fontconfig にだけ登録した。

| 調べたこと | 結果と採否 |
| --- | --- |
| S1 字の高さ [#115](https://github.com/sanohiro/bcon/pull/115)・[#121](https://github.com/sanohiro/bcon/pull/121) | 14〜18px の細い横画が重なる漢字では、薄い輪郭端を考慮して横画を収める範囲を先に決める。下端を保ち、必要なら上に1行使う。IPA明朝「停・事」の上への伸びを抑えた。Noto Serif CJK JP の16px「警報」は通常・太字とも下端が揃う。従来から上下に1行ずつ広い Noto Sans CJK JP の太字「警」はそのまま。 |
| S2 密な漢字の太さ [#119](https://github.com/sanohiro/bcon/pull/119) | 小さい実太字の漢字は両側を濃い画素に挟まれた谷を開け、画線自体の減衰を避ける。16px の先頭行（漢字28字）の通常字に対する太字の濃さの比は、比較元から最終版で UDEV Gothic が1.58から1.13、Noto Serif CJK JP が1.10から1.26。UDEV は合成太字から実太字に切り替えた直後の1.04から、画線保護で1.13に回復した。赤チャンネルの背景との差の合計を使用。 |
| S3 書体に合わせた選択 [#116](https://github.com/sanohiro/bcon/pull/116) | 日本語等幅書体の主フォントで全角の送りが両ウェイトで1em、セル2個の幅が1emかそれより1px広いときに、同じファミリーの太字を使う。Noto Sans Mono CJK JP と UDEV Gothic で確認。 |
| S4 和欧混植 | 16px の「警報 08:09」「検知率 87.5%」を上下1pxの試行と比較。DejaVu Sans Mono と Noto Sans CJK JP、Noto Serif CJK JP、IPA明朝の組み合わせでは通常漢字列と数字列の濃さの重心差は0.3px未満。JetBrains Mono との混植も確認し、一律の上下移動は見送った。 |
| A1 可変書体 [#114](https://github.com/sanohiro/bcon/pull/114) | Noto Serif JP、Noto Sans JP、Cascadia Code の名前付きウェイトを描画と字形選択に反映。複数軸の主書体は従来の処理を維持した。ファイル直指定では書体の既定値になる。通常の太さを使う場合はファミリー名で指定する。 |
| A2 色付き文字 [#120](https://github.com/sanohiro/bcon/pull/120) | 明るい背景で色の濃い文字の縁が白っぽくなるのを抑える。グレースケールの線形輝度とアルファを保ち、RGB間で補正を配分。白・生成り・濃い灰色のコード表示と、256段階の濃度変化で確認した。 |
| A3 斜線と曲線 [#113](https://github.com/sanohiro/bcon/pull/113)・[#118](https://github.com/sanohiro/bcon/pull/118) | 幅が3/4em以下の小さな字の曲線をヒント適用後に4倍で描き、斜めの直線では両縁の濃さを調整。重なり指定のある輪郭は FreeType の処理を維持した。かなの三次曲線も4倍にする案は「ぼ」の軸や「ひ・つ」の底で太さのむらが増え、採用を見送った。 |
| A4 自動選択 [#112](https://github.com/sanohiro/bcon/pull/112) | 自動選択した日本語書体にも、指定書体と同じ位置・太さ・セル内の調整を使う。Noto Sans CJK JP、Noto Serif CJK JP、IPA明朝で同じ書体を選ばせた16pxの比較画面は、直接指定と全画素一致。 |
| A5 画面の自動比較 [#117](https://github.com/sanohiro/bcon/pull/117) | [比較の手順](../../tests/automation/README.md#finding-glyphs-to-inspect)。変化が大きい位置を調べてから、実画面で横画の隙間、曲がり、下端、隣の文字との釣り合いを読む。 |

### 数値の読み方と残った課題

- 明朝「警」の横画の分離を調べるため、白地に #282c34 の赤チャンネルで、背景との差を0〜255に換算した。縦1列で132を超える連続区間を数え、文字内の最大値を取った。16px の Noto Serif CJK JP では通常字が5から8、太字が4から8に変化した。この値は筆画数とは異なる。
- Linux の別試験では9書体・ウェイト、945字、14〜18px、横3位相を比較した。横画の追加調整で変化した1,307例のうち、上の指標は1,120例で増え、27例で減った。濃さ50超の行で調べると、最初の試作から最終案で上端が2px以上伸びる例が51から0、下端が伸びる例が21から1になった。
- 一部の「遺・遣・黛」などは薄い下端が濃く見える。下端をさらに固定すると UDEV Gothic 14px「填」、IPA明朝 16px「壹・寔」で横画が分かれにくくなり、見送った。物理パネルでのにじみや実際の見え方には表示倍率や視距離も影響する。
