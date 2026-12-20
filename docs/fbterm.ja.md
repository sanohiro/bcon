# FbTerm との比較

[Debian の FbTerm 1.7 ソース](https://deb.debian.org/debian/pool/main/f/fbterm/) の原版と 1.7-5 のパッチを取得し、配布記述ファイルの SHA-256 と照合した。独自の色指定は [fbterm(1)](https://manpages.debian.org/bookworm/fbterm/fbterm.1.en.html) と付属の `terminfo/fbterm`、Linux コンソールの色指定は [console_codes(4)](https://man7.org/linux/man-pages/man4/console_codes.4.html) を参照した。以下の行番号は原版のもの。

## 1. 色指定と後続テキスト

FbTerm の `src/lib/vterm_states.cpp` と `src/lib/vterm_action.cpp` 649–703 を照合した。bcon では次の操作を既存のインデックス色とパレットに接続した。表の空白は説明用。

| 入力 | 動作 |
|---|---|
| `CSI 1 ; n }` | 前景色を n 番にする |
| `CSI 2 ; n }` | 背景色を n 番にする |
| `CSI 3 ; n ; r ; g ; b }` | パレットの n 番を指定の RGB にする |
| `ESC ] P nrrggbb` | 16 進数 1 桁の番号と RGB 各 2 桁で指定する |
| `ESC ] R` | ペイン内のパレットの上書きを全解除する |

CSI の引数は 0〜255。上限を超えた値の切り捨てや折り返しはせず、引数の個数が違う場合やサブパラメーター付きの場合も無視する。中間文字が付いた DEC の列挿入や xterm の属性復帰とは区別する。SGR 38/48、OSC 4/104、通常の TERM 設定は従来どおり使える。

Linux の 2 形式は BEL や ST を待たずに完結する。従来の bcon はこれを通常の OSC として読み続け、後続の文字が消える場合があった。今回、途中で PTY の読み取りが分かれても 7 桁で完結させ、途中の CAN・SUB で破棄し、16 進数以外の文字は通常の入力として処理し直すようにした。

### 実行比較

原版の `vterm.cpp`、`vterm_states.cpp`、`vterm_action.cpp`、`charsetmap.cpp`、`wcwidth.cpp` を組み込み、描画コールバックと初期設定だけをテスト用に置き換えた。80 列 24 行、初期の前景 7、背景 0 で動作させた。次の出力を 1 バイトずつ `VTerm::input` に渡す。実行する場合は配布ソースのルートで出力をファイルに保存できる。

```sh
export TERMINFO="$(mktemp -d)"
tic -o "$TERMINFO" terminfo/fbterm
export TERM=fbterm
{
    tput setaf 196
    tput setab 25
    tput initc 196 17 34 51
    printf 'X\033]Pa01Ff82Y'
    tput oc
    printf 'Z'
    tput op
    printf 'D\033[6n'
} > stream.bin
```

FbTerm では 196 番に #112233、10 番に #01ff82 の設定要求が届き、続いてリセットされた。XYZ の前景・背景番号は 196 と 25、D は 7 と 0 で、カーソルは 1 行 5 列。パレットのリセットと文字属性のリセットは別の操作になる。bcon では文字の残存、OSC 4 で読める値、分割受信、無効な引数、描画結果を検査した。

## 2. 背景と下線の走査

FbTerm は `src/lib/vterm.cpp` 483–518、537 以降で更新区間を選び、`src/screen.cpp` 200–248 で空白とそれ以外の連続区間を別々に描く。bcon の背景は既に同色の矩形にまとめていた。残っていたコストは、その矩形も下線も不要な行で全列を調べる処理だった。

- 通常表示と履歴表示で共通の `display_row` を使い、コンパクトな ASCII 行は属性の区間を見て背景処理を省く。前景色だけが変わる行も対象にした。選択中、反転、独自背景、下線、全角や記号を含む区間、展開済みの行では従来の検査を行う。
- 背景を調べる際に最初の下線またはハイパーリンクの列を記録する。下線描画時はそこから開始し、該当セルのない行では走査しない。曲線下線の描画順、全角文字の継続セル、選択色の処理は維持した。

## 3. 同じ色の再設定

`src/fbshell.cpp` の PaletteSet と PaletteClear、`src/screen_render.cpp` 37–64 の色変換を確認した。bcon では上書きが未設定のときに既定と同じ色を明示指定しても、表示色が変わらなければ画面全体の更新とインデックス画像の再着色を要求しない。設定再読み込み時に意味が変わるため、明示指定そのものは保持する。解除時も同じ基準で判定する。

## 再調査で維持した点

| 領域 | 判断 |
|---|---|
| スクロールと回転 | `src/fbdev.cpp` 93–142、`src/screen.cpp` 146–186 は仮想画面の広さ、パン・ラップ可否、回転、再描画面積から開始位置の移動を選ぶ。bcon は DRM/KMS と別の FBO 間のコピーを使い、更新行の多い場合や画像などがある場合は再描画する。fbdev の仮想解像度を前提とする処理は追加しない。 |
| フォント・画像 | `src/font.cpp` 229–323 は FreeType の遅延読み込みと字形キャッシュを使う。bcon はフォントの代替探索とアトラスを持ち、BMP 外の文字にも対応する。FbTerm の背景画像上への直接合成は Kitty や Sixel の配置・透過とは用途が異なる。 |
| 入力・IME | `src/input.cpp`、`src/improxy.cpp`、`src/lib/shell.cpp` 139 以降を確認。カーネルのキーマップ切り替えや独自 IM 通信の導入は見送り、XKB、libinput、Fcitx、Shift でのローカル選択を維持した。 |
| PTY・仮想端末 | `src/lib/io.cpp`、`src/fbterm.cpp`、`src/fbshellman.cpp` を比較。bcon の非同期送信、ペインごとの読み取り制限、VT の解放と再取得を維持した。アプリからの VT 切り替え、画面の電源設定、キーボード LED 制御は取り込まなかった。 |
| 互換性 | FbTerm が使う Linux 独自の SGR 38 の解釈は拡張色と競合する。Linux のカーソル形状指定も DEC の端末属性応答と同じ形になる。どちらも既存の解釈を優先した。 |

## 検証範囲

この環境には `/dev/fb0` がないため、FbTerm の実行比較は端末処理まで。実機でのパンや GPU の速度差は計測していない。bcon は QEMU の `sized-text` で新しい前景と背景を画素値で検査し、`row-damage` では部分更新と全再描画を比較した。GNOME Terminal 調査時と共通の 18 画面は画素差ゼロ。追加で履歴スクロール中とリンク表示も一致した。

Rust は 594 件成功、既定の除外 20 件。Python は 49 件成功。QEMU は通常 61 ケース、VirGL 6 ケース成功。両方で背景 RGB (17, 170, 204)、前景 RGB (238, 51, 85) を確認した。リリースビルドの `BCON_FRAME_TIMING=1 tests/automation/qemu/compare --term bcon --only probe` では全 16 区分で追加描画なし。うち `xterm` は 28 組の要求と応答を 20 回ずつ検査した。
