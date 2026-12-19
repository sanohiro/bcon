# Ghostty と bcon の端末応答を検証する

[調査の結論](ghostty.ja.md) ・ [実装経路](ghostty-internals.ja.md) ・ [PTY 試験](../tests/automation/qemu/vt_audit.py) ・ [履歴試験](../tests/automation/ghostty_history.py)

2026-12-19。bcon e13089f の release、Ghostty 1.4.0 の Debian 用パッケージをそれぞれ独立した KVM ゲストで実行。Ghostty は Weston。画面は 1024×768、文字グリッドは順に 100×37 と 102×40。プログラムが受け取るバイトとカーソル位置を測った。開発版のリンクは実装の追跡に使う。

## 211 項目の内訳

| 種類 | 件数 | 差あり | 読み方 |
|---|---:|---:|---|
| 右端直後の操作 | 17 | 2 | 最後の列は `right` として比較 |
| 最終列に入れた書記素 | 6 | 3 | 続く `x` の後のカーソル位置 |
| その他のカーソル操作 | 19 | 4 | 先頭は 1 行 1 列 |
| 文字列の幅 | 26 | 2 | 先頭から出力し、次の列を照会 |
| DEC モード照会 | 31 | 14 | 初期値や機能の有無を区別 |
| 有効化してからの照会 | 8 | 8 | 自発報告を含む。元の設定に戻す |
| 端末情報、寸法、テーマなど | 11 | 8 | バージョンや寸法の差を含む |
| DECRQSS | 6 | 2 | 下マージンとカーソルの既定形状 |
| XTGETTCAP | 11 | 11 | 16 進表現の大文字小文字やエスケープ表現を含む |
| 色 | 4 | 1 | パレットの 1 番 |
| キー 12 種 × 6 モード | 72 | 21 | 端末側が消費するキーも含む |

**生の差は 76 件**。同じ機能の押下と解放、端末名や配色による違いを含み、不具合数には換算できない。サイズとバージョンを記録したメタデータの 2 欄は除いた。

## カーソルと文字幅

最終列を埋めた後に Tab または `CSI s` → ホーム → `CSI u` を実行し、さらに `a` を出力した。以下では ESC の後の `[` を CSI、行の末尾まで埋める ASCII を「満行」と表す。

| 操作 | bcon | Ghostty | xterm の対照 |
|---|---|---|---|
| 満行 → Tab → a | 1 行最終列 | 2 行 2 列 | 2 行 2 列 |
| 満行 → CSI s → ホーム → CSI u → a | 1 行最終列 | 2 行 2 列 | 2 行 2 列 |
| 3 行 4 列 → `?1047h` | 1 行 1 列 | 3 行 4 列 | 3 行 4 列 |
| `?69h` → 左右を 3～10 列に設定 → 9 列から abc | 1 行 12 列 | 2 行 4 列 | 2 行 4 列 |
| 同条件で 9 列から Tab | 1 行 17 列 | 1 行 10 列 | 1 行 10 列 |
| `?45h` → 満行 → a → BS 2 回 | 2 行 1 列 | 1 行最終列 | 判定保留 |

xterm は Xvfb で 100×37、UTF-8 指定。逆折り返しの試験では画面外の位置を返したため根拠に使わない。文字幅の基準にも使わない。すでに修正した ESC 7/8 と 1049 の右端復元は今回も両者一致。

- **Tab**　[horizontalTab](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L2970) は右端なら動かない。[Grid.tab](../src/terminal/grid.rs#L3044) は次の停止位置がない時、最終列に戻す。既存の折り返し待ちまで消える。通常の Tab と CHT、タブストップを全消去した場合も確認したい。
- **保存**　[CSI s/u](../src/terminal/grid.rs#L3405) と [DEC 保存](../src/terminal/grid.rs#L3417) は別枠。右端の状態だけを保存できるようにし、ペン、文字セット、原点モードの復元範囲を勝手に広げない。[保存と復元](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L2707) も参照。
- **別画面**　[1047](../src/terminal/grid.rs#L3774) の開始位置を [switchScreenMode](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L5851) と比較。1049 と同じ座標を使えても、1047 が通常画面の ESC 7 を上書きしてはいけない。47 と混在した切り替えも対象。
- **左右マージン**　[DECSLRM](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L3358) と [スクロール時の画像](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/kitty/graphics_storage.zig#L1926) が示すように範囲が広い。`?69h` 時の `CSI s` の解釈、原点、折り返し、矩形内の挿入・削除、全角文字、画像の扱いをセットで考える。未完成の段階で有効と回答しない。
- **逆折り返し**　[backspace](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L2540) と [cursorLeft](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L2601) には 45 と 1045 の区別がある。bcon は 45 に未対応。対応するなら明示的な要求時だけ、ソフトラップでつながった前行に戻す。通常の BS や履歴への移動には広げない。

| 文字列 | bcon | Ghostty 1.4.0 |
|---|---:|---:|
| `1` + U+20E3、VS16 なし | 2 セル | 1 セル |
| U+231A + VS15 | 2 セル | 1 セル |
| 最終列からハート + VS16 → x | 2 行 2 列 | 2 行 4 列 |
| 最終列から 1 + VS16 + U+20E3 → x | 2 行 2 列 | 2 行 4 列 |
| 最終列から U+231A + VS15 → x | 2 行 4 列 | 2 行 3 列 |

通常位置の `❤️` と `1️⃣` はどちらも 2 セル。[幅を拡張する条件](../src/terminal/grid.rs#L2342) では後続セルが必要になる。最後の列で 1 セルから 2 セルへ変わる場合、表示、コピー、検索、折り返しフラグが一致する設計を優先する。U+FE0E を付ければ常に狭くなるわけでもない。[異体字セレクタ](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L2180) と [幅の整合テスト](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/Terminal.zig#L6675) を参照。画面右下、DECAWM 無効、分割受信、既存の次行を上書きする場合を別々に検証する。

## モードと返信

- **色**　`CSI ? 996 n` への応答は Ghostty が `CSI ? 997 ; 2 n`、bcon はなし。両者とも比較用の黒背景。[報告経路](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/termio/Termio.zig#L765) と [モード定義](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/modes.zig#L413) を参考に、bcon は現在の端末背景から判定し、OSC 11、リセット、ペインごとの色を考える。2031 を購読した場合だけ明暗の変化を通知する。同じ明暗の連続設定では重複通知しない。照会だけで dirty 行や提示回数を増やさない。
- **サイズ**　Ghostty は `?2048h` の直後に `CSI 48;40;102;760;1020t` を返し、その後のモード照会は set。[エンコード](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/terminal/size_report.zig#L43) の順序は行、列、高さ px、幅 px。[有効化](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/termio/stream_handler.zig#L761) と [リサイズ](https://github.com/ghostty-org/ghostty/blob/5707cac2801a739718724905a9e3851db3083495/src/termio/Termio.zig#L556) の二つの入口を持つ。bcon は `14t`、`16t`、`18t` の単発照会をすでに返す。購読時は重複を抑え、画面全体の解像度や余白を含めず、その PTY の文字領域を送る。
- **他のモード**　明示的に有効化した 45、66、67、69、1007、2027、2031、2048 は Ghostty が set、bcon が未認識。モードの応答だけから全動作の対応を推定しない。2027 と 1007 は比較した Ghostty で開始時から set。bcon の書記素処理やマウスのルーティングを調べずに識別番号だけ返す変更は避ける。
- **端末能力**　DA1、DA2、DA3、XTVERSION、TN は機種や実装差を含む。XTGETTCAP の Co はどちらも復号後に 256。RGB は bcon が 1、Ghostty が 8。Smulx などには実 ESC と表記上の `\E` の違いもある。tmux、Neovim の実際の問い合わせと terminfo を確認し、端末名や返信を一括で合わせない。

## キー入力

US 配列。表の `E` は ESC。修飾キー自体の押下・解放を省いて主キーの押下だけを示す。

| Kitty フラグ | キー | bcon | Ghostty |
|---|---|---|---|
| 1 | Ctrl+Shift+2 | NUL | `E[50;6u` |
| 1 | Ctrl+Shift+/ | `E[63;6u` | `E[47;6u` |
| 8 | Shift+3 | `E[35;2u` | `E[51;2u` |
| 8 | Ctrl+Shift+2 | `E[0;6u` | `E[50;6u` |
| 31 | Shift+3 | `E[51:35;2;35u` | `E[51:35;2;35u` |
| 3 | Ctrl+↑ | `E[1;5A` | `E[1;5:1A` |

[Kitty の仕様](https://sw.kovidgoyal.net/kitty/keyboard-protocol/)に照らすと最後の行では省略されたイベント種別も押下を意味する。差をなくす目的だけで長い形式を送らない。Ctrl+Shift+A は Ghostty 側に全選択の割り当てがある。フラグ 3 の Shift+3 では、両者が `#` を送り Ghostty は解放も送った。通常文字の解放をどう扱うかは別途検証する。Ctrl+A、Alt+B、F3、テンキー Enter、右 Super+A、Enter の組は全 6 設定で一致した。

試験用の区切りには F5 を使う。初期の試作で PTY のステータス応答がキーボード入力を追い越したため、入力の結果を区切る用途から除いた。イベント報告時は F5 の解放も待つ。試験の最後のキーはモードを戻す前に離す。Ctrl+Shift+2 の NUL を捨てないよう JSON に保存する。

## 再現手順

[ゲストの準備](../tests/automation/README.md)を済ませ、リポジトリ直下から実行する。速度はゲストを並列起動せず測る。`preview` は Sixel の色を待つため、Kitty 負荷試験を独立させる。

```sh
python3 tests/automation/qemu/vt_audit.py
python3 tests/automation/ghostty_history.py
tests/automation/qemu/compare --functional --jobs 4 --term bcon ghostty
tests/automation/qemu/compare --bench --term bcon ghostty
tests/automation/qemu/compare --term ghostty bcon --only latency typing click touchpad preview
tests/automation/qemu/compare --term bcon ghostty --only kittyload
```

`vt_audit.py` は最初に表示する作業ディレクトリへ両者の JSON を残す。比較用に別の端末でキー以外の 139 件を測る場合は、専用の新しいウィンドウで次を実行する。画面を消去してモードを変えるため、使用中のシェルで直接 `--pty` を実行しない。

```sh
xterm -u8 -geometry 100x37 -e python3 "$PWD/tests/automation/qemu/vt_audit.py" --pty "$PWD/xterm.json"
```

履歴試験では一時ディレクトリに bcon のソースを複製し、テスト専用の計数処理を追加する。表示する 3 組の数は検索前、検索後、コピー後それぞれの「セル配列を展開済みの履歴行数、配列の予約バイト数」。検索行の 2 個の整数はヒット数と結果の確保バイト数。変更後の試験は同じ検索を分割実行し、処理回数と最長所要時間も記録する。ヒット数が同期実行と異なる場合、またはコピー後に展開したセル配列が残る場合は失敗とする。クリップボード転送は含まない。
