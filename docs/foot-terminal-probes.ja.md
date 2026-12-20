# foot と bcon の端末応答と再現手順

[調査結果](foot-terminal.ja.md) ・ [ソースの読み合わせ](foot-terminal-internals.ja.md) ・ [全応答 JSON](foot-terminal-vt.json)

## 試験条件

2026-12-19、bcon 9862045 と [foot 1.29.0](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9)。Debian 13 の使い捨てゲスト、100 列 37 行、10×20 px、左右上下の余白は 8 px。端末ごとに別の VM を起動した。bcon は仮想コンソール、foot は Weston のキオスク。比較対象の動作を変える bcon 本体の修正は含めていない。

[試験コード](../tests/automation/qemu/vt_audit.py)は共通 211 件に foot 向け 33 件を追加した。PTY の応答はカーソル位置または DSR、物理キーは別に送る F5 を区切りにした。ホイールは QMP の仮想 USB タブレットを使って押下と解放を送り、150 ms 待ってから F5 を送った。入力デバイスが別なので、遅れて到着するイベントを完全には排除できない。追加の物理入力 6 件を入れる前の 238 件についても再実行後の両端末の値と一致した。

## 244 項目の読み方

画面寸法とバージョンのメタデータを除く。カーソルの最終列は right で表した。98 件の差には表記や初期設定の違いが含まれる。

| 項目 | 件数 | 差 |
|---|---:|---:|
| 行末と最終列の書記素 | 23 | 0 |
| カーソル移動と領域 | 19 | 3 |
| 書記素の幅 | 26 | 1 |
| 初期モードと変更後の照会 | 39 | 9 |
| 端末識別、サイズ、テーマなど | 11 | 5 |
| DECRQSS | 6 | 1 |
| XTGETTCAP | 11 | 6 |
| OSC 4/10/11/12 | 4 | 2 |
| キー 12 種 × 6 モード | 72 | 44 |
| foot 向けの追加試験 | 33 | 27 |

### 物理キー

| Kitty フラグ | 差 / 12 | 主な理由 |
|---:|---:|---|
| 0 | 1 | Ctrl+Shift+/ で bcon は DEL、foot は CSI 27;6;63~ |
| 1 | 0 | 今回の全キーで一致 |
| 3 | 10 | 押下の :1、Shift+Tab の解放 |
| 8 | 9 | 修飾キー単独の押下時点の状態 |
| 11 | 12 | 押下の :1、修飾キーの状態 |
| 31 | 12 | 押下の :1、修飾キーの状態 |

[Kitty キーボードプロトコル](https://sw.kovidgoyal.net/kitty/keyboard-protocol/)の既定の押下と修飾なしに相当する明示表記をこの試験の列に限って取り除くと、44 件中 15 件の差が消える。さらに修飾キー自身のイベントを除くと 27 件が一致し、残るのは上表の Ctrl+Shift+/ と Shift+Tab。例えばフラグ 11 の左 Ctrl 押下は bcon が CSI 57442;5u、foot が CSI 57442;1:1u。解放はそれぞれ CSI 57442;1:3u と CSI 57442;5:3u。アプリが押下中の状態を追跡する場合に差が出るので、単なる表記差と一括りにはできない。フラグ 3 の Shift+3 はどちらも # の後に CSI 51;2:3u。通常入力や既存の端末ショートカットは変更しない。

### モードと画面

- DEC 1007 を無効にした代替画面では上ホイールはどちらも無応答。有効にすると foot は CSI A を 3 個、カーソルアプリケーションモードで下ホイールは SS3 B を 3 個送った。bcon はどちらも空。マウス報告を要求すると両者とも CSI &lt;64;15;6M を 1 個送った。この試験は PTY に届くバイトを見ており、履歴の見え方は別途検証が必要。
- DEC 66、1007、2027 の保存、解除、設定、復元後の照会で foot は順に 2/2/1/2、1/2/1/1、1/2/1/1 を返した。bcon はすべて未知。テンキー 1 は今回の NumLock 状態では 66 の切り替えに関係なく両方とも CSI F。NumLock の有無や他のキーを含めずにテンキー全体の対応状況は断定できない。
- CSI ? 998 n の照会で foot は CSI ? 999;1n。2033 を有効にすると最初の状態とモード照会への応答が返った。実際の非表示遷移は未測定。bcon は照会に応答せず購読も未知。foot 固有の IME モード 737769 を照会すると bcon は番号 65535 の未知モードとして回答した。vte 0.13.1 の数値パラメータは u16 の飽和演算を使う。大きい ID を元のまま照会できるかを別途検討する。IME の制御を許可する提案ではない。
- OSC 17 と 19 で foot は設定した #123456 を rgb:1212/3434/5656 と返した。117 と 119 で初期応答に戻った。bcon は応答なし。逆に OSC 22 で pointer、text、wait を設定して現在形を照会すると bcon のみが名前を返した。これだけで foot のポインター表示が変わらなかったとは言えない。
- OSC 66 の直後の列を計測。w=2 の A、w=1 の日、w=3 の abc、w=1 の女性技術者の絵文字、s=2 の A は foot で順に 3、2、4、2、2。bcon はすべて 1。最後の結果は通常幅で文字を表示した場合にも得られる。
- 4〜9 行のスクロール領域外から移動すると、2 行目から 99 行下へは bcon で 9 行目、foot で 37 行目。12 行目から 99 行上へは 4 行目と 1 行目。逆折り返し時の BS でも差がある。bcon は直前の行が自動折り返しだった場合に限定する。仕様や既存アプリとの確認を経ずに foot に統一しない。
- 書記素 26 件で差が出たのは VS16 なしの 1 と U+20E3 の組。bcon は 2 セル、foot は 1 セル。単一コードポイントの幅を調べる ucs 試験とは母集団が異なる。

## 再実行

[ゲストの準備](../tests/automation/README.md#comparing-terminals-in-the-background)を済ませる。Debian のパッケージ版を使う場合は BCON_COMPARE_FOOT_BUILD を未設定にする。1.29.0 ではゲストと互換性のあるライブラリでビルドする。今回のビルドは Wayland 1.23.1、wayland-protocols 1.44、xkbcommon 1.7.0、fcft 3.3.1、tllist 1.1.0、utf8proc 2.9.0。手元のより新しい Wayland でビルドした最初のバイナリはゲストに wl_fixes_interface がなく起動できなかった。ビルド成果物の foot と f/foot、f/foot-direct をテスト用ホームに転送した。比較に使ったバイナリの SHA-256 は 5b0aade2d4c09a99ba70633693bc4b88aebdf1c52f47cbeea688e5987faddf39。ビルド日時などが入るため再ビルドで変わる。

```sh
git clone --depth 1 --branch 1.29.0 https://codeberg.org/dnkl/foot.git work/foot-src
meson setup work/foot-build work/foot-src --buildtype release --wrap-mode=nofallback -Ddocs=disabled -Dthemes=false
ninja -C work/foot-build
meson test -C work/foot-build
source work/qemu/env
export BCON_COMPARE_FOOT_BUILD="$PWD/work/foot-build"
python3 tests/automation/qemu/vt_audit.py --reference foot
python3 tests/automation/qemu/foot_pixels.py
tests/automation/qemu/compare --term bcon foot --functional --jobs 2
tests/automation/qemu/compare --term bcon foot --only idle latency typing click touchpad scroll listing syncls buffered flood burst mixed cjkburst emojiburst
tests/automation/qemu/compare --term foot bcon --only latency typing click buffered
```

比較スクリプトの difference は bcon 用の期待値との差。機能比較ではバージョンごとの実行結果と PNG を確認する。時間を測るコマンドは一つずつ実行する。1.21.0 との比較は共通 211 項目、機能試験 33 件、画素試験で実施した。1.21.0 ではグリッド原点が (12, 14) だったので、その原点を基準に切り出した。Sixel の残存画素数とスクロールの全再描画との一致は 1.29.0 と同じだった。1.29.0 で変わった共通試験はテーマ関連 3 件と DA1、DA2、バージョン応答の計 6 件だった。
