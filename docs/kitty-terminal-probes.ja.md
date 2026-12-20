# Kitty と bcon の端末応答 244 項目

[評価と優先順位](kitty-terminal.ja.md) ・ [内部処理](kitty-terminal-internals.ja.md) ・ [観測した全応答](kitty-terminal-vt.json) ・ [試験コード](../tests/automation/qemu/vt_audit.py)

## 差の数え方

bcon 90d3aed と公式配布の Kitty 0.51.1 を別の KVM ゲストで実行。Ghostty 調査と同じ 211 項目に 33 項目を追加した。各画面の最終列を `right` に置換し、バージョンとグリッド寸法のメタデータ 2 欄は除く。応答のバイトやカーソル位置が異なる項目は 79 件。機能の有無、環境の違い、同じ意味の別表記を含む。

| 項目 | 総数 | 差 | 観察 |
|---|---:|---:|---|
| 最終列を埋めた後の処理 | 17 | 13 | 消去、保存・復元、BS など |
| 最終列の書記素 | 6 | 0 | 日本語、ハート、時計、キーキャップ、国旗、結合濁点 |
| カーソル、スクロール領域 | 19 | 6 | 別画面や領域外の移動 |
| 文字列の幅 | 26 | 4 | 半角濁点、VS16 なしのキーキャップ、スマイルと VS15、デーヴァナーガリー |
| DEC モードの初期値と有効化後 | 39 | 10 | 未認識、初期状態、2048 の画面寸法を含む |
| 情報照会と DECRQSS | 17 | 12 | 端末識別子、寸法、属性など |
| XTGETTCAP と色 | 15 | 12 | 大文字小文字と既定色も区別 |
| キー 12 種 × 6 設定 | 72 | 4 | 下表を参照 |
| Kitty 拡張などの追加試験 | 33 | 18 | 画像 12、色とポインター 4、文字サイズ 5、複数カーソル 1、端末情報 6、下線 5 |

### キーボード

配布版の既定割り当てで Ctrl+Shift+/ がスクロールバック検索を開き、後続の F5 が試験プログラムに届かなかった。Kitty の [キー割り当て](https://github.com/kovidgoyal/kitty/blob/48b43e2b4f3c596b8f74d10570cf18583952e5a9/kitty/options/definition.py#L4252) と照合し、**PTY 試験の Kitty に限り** `clear_all_shortcuts=yes` とした。実アプリ試験では既定の割り当てを維持した。アプリが受け取った押下と解放を F5 で区切った。以下の E は ESC。

| フラグ | 入力 | bcon | Kitty 0.51.1 |
|---:|---|---|---|
| 0 | Ctrl+Shift+A | 0x01 | `E[97;6u` |
| 0 | 右 Super+A | `a` | `E[97;9u` |
| 3 | Shift+3 | `#` | `#E[51;2:3u` |
| 3 | Shift+Tab | `E[9;2u` | `E[9;2uE[9;2:3u` |

フラグ 1・8・11・31 では各 12 項目すべて一致。フラグ 0 は既存アプリへの影響が大きい。Ctrl+Shift+A を一律に CSI u へ変えない。[キーイベント仕様](https://sw.kovidgoyal.net/kitty/keyboard-protocol/#report-event-types)は Enter、Tab、Backspace の解放に例外を設ける。Shift+Tab は修飾された別キーとして扱う実装もある。通常文字の解放を先に調べ、IME 確定文字に架空の解放を付けたり、別のペインへ解放を送ったりしない。今回の 12 種には左右の修飾キー全組み合わせや配列変更中のリピートは含まれない。

### 画像と表示

- [Kitty Graphics Protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) の 12 件は、1×1 RGB の問い合わせ、機能問い合わせ 6 種、返信抑止、転送、配置、削除、削除済み ID の再配置。10 件はバイト一致。残りは `C=1,U=1` の順序と `ENOENT` の説明文だけが異なる。アニメーション・合成・相対配置の問い合わせ成功と、各機能の描画検証は区別する。
- 下線 `4:1`〜`4:5` の設定後に DECRQSS で得た応答は一致した。下線の画素比較ではない。
- [色の一括照会と保存](https://sw.kovidgoyal.net/kitty/color-stack/) では、黒背景を保存 → 背景を #abcdef に変更 → 復元 → OSC 11 照会の順で Kitty は黒、bcon は変更後の色を返した。試験終了時に OSC 111 で戻した。OSC 21 と [OSC 22](https://sw.kovidgoyal.net/kitty/pointer-shapes/) に bcon 固有の応答はなく、後続の CPR だけが届いた。
- OSC 66 の 5 条件をホーム位置で試した。`w=3;abc`、`s=2;A`、`w=1;日`、`w=2;A`、`n=1:d=2:w=1;ab` の後の列は Kitty で順に 4、3、2、3、2、bcon は全て 1。複数カーソルの機能照会は Kitty だけが返した。どちらも未実装の機能を広告しない。
- `kitty-query-` の name、version、allow_hyperlinks、font_size、background、foreground は bcon が未対応と返信。端末名を Kitty と偽る変更は避ける。bcon で単位や意味を正確に提供できる項目だけを検討する。

### 既存挙動を維持する理由

満行の直後に EL、ED、ECH、DCH、ICH を送り `a` を書くと bcon は 1 行目の最終列、Kitty は 2 行 2 列。3 行 4 列から 1047/1049 に入ると bcon はその位置、Kitty はホーム。1047 は[前回の xterm 対照](ghostty-probes.ja.md)でも bcon の現行位置と一致した。`ｶﾞ` が bcon で 2 セル、Kitty で 1 セルになる差も [bcon の半角濁点テスト](../src/terminal/mod.rs#L7009)が明示的に意図している。Kitty に寄せるだけの変更はしない。

## 再現

[GUI ゲストの準備](../tests/automation/README.md#comparing-terminals-in-the-background)後、リポジトリ直下で実行する。環境変数を指定しなければゲストの Debian 版を使う。比較用の公式アーカイブはゲストの作業ディレクトリだけに展開する。VT 試験は差を一覧化する。実アプリや入力試験は bcon 向けの期待値と異なると終了コードが非ゼロになるので、結果は各コマンドの出力先で確認する。

```sh
tests/automation/qemu/compare --functional --jobs 2 --term bcon kitty
mkdir -p work/kitty19
export BCON_COMPARE_KITTY_TXZ="$PWD/work/kitty19/kitty.txz"
curl -fL https://github.com/kovidgoyal/kitty/releases/download/v0.51.1/kitty-0.51.1-x86_64.txz -o "$BCON_COMPARE_KITTY_TXZ"
echo "d309be978f017dbdcccae175d281092fefe7c8bc64478fa620581604ab0b53c0  $BCON_COMPARE_KITTY_TXZ" | sha256sum -c -
tests/automation/qemu/compare --functional --term kitty
python3 tests/automation/qemu/vt_audit.py --reference kitty
tests/automation/qemu/compare --term bcon kitty --only latency typing click touchpad mixed scroll cjkburst emojiburst kittyload
tests/automation/qemu/compare --term kitty bcon --only touchpad latency
python3 tests/automation/kitty_indexed.py
```

`vt_audit.py --pty` は画面を消去してモードを変更する。使い捨ての端末に限る。この形式は元のキー以外の 139 項目だけを対象にしている。追加 33 件とキー試験は上記のゲスト方式を使う。
