# Alacritty の実装から bcon に取り入れるもの

2026-12-19 ・ [VT 差分と入力の詳細](alacritty-vt.ja.md) ・ [再現手順と検索コード](alacritty-probes.ja.md) ・ [再生ツール](../tests/automation/alacritty_ref.py) ・ [Windows Terminal 調査](windows-terminal.ja.md)

## 実装と再計測

1〜8 を通常動作に反映した。9 は計測用の描画経路に入れた。キーの既定割り当ては維持した。

- **カーソルと結合文字**。Alacritty の記録 45 件、187,962 セルを再生し、全項目の一致が 38 件から 41 件に増えた。45 件とも入力の分割方法で結果は変わらない。残る差は `decaln_reset`、`deccolm_reset`、`erase_in_line`、`selective_erasure`。右端の保存・復元と別画面の往復は、どちらも次の 1 文字の後に 2 行 2 列を返す。
- **検索**。同じ行に等間隔で並ぶ一致をまとめた。装飾のない ASCII 行では 1 バイトの検索に直接バイト列を使う。[同じ入力](alacritty-probes.ja.md#bcon)で `a` が 99 万件ある場合、初回は 28.59 ms から 0.66 ms、検索結果用の確保領域は 32 MiB から 0.75 MiB になった。該当なしの初回は 1.70 ms と 1.71 ms。1 行 1 件の正規表現 `a+` は初回 6.41 ms と 5.85 ms で、索引を含む確保領域は 0.50 MiB から 0.75 MiB に増えた。いずれも端末全体のメモリ量やキーから表示までの時間ではない。
- **選択と URL**。上端と下端の 1/4 セルで 180 ms 待ってから 40 ms ごとに 1 行ずつ動かす。離すと画面外の文字もコピーする。別画面では自動スクロールしない。明示された OSC 8 リンクは末尾を補正しない。
- **貼り付け**。通常は CRLF と LF を CR にする。括弧付きでは改行を保ち、ETX、ESC、C1 CSI を除く。検索はローカルな 1 行入力で、IME 確定は従来の直接送信を維持する。ゲストで受信バイトを照合し、別の PTY で bash、zsh、Vim、tmux 内の bash に 2 行を入力して結果を確認した。
- **キーボード**。[Kitty のキーコード表](https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions)に沿い、区別を要求するアプリにテンキーと Super の状態を送る。QEMU では右 Super と A、テンキー Enter の押下・解放を確認した。マルチプレクサから先の報告内容はそのソフトと設定に依存する。

### 列単位更新の試験

`BCON_TEST_DAMAGE_PNG=damage.png cargo test --release --locked --bin bcon bench_gpu_text -- --ignored --nocapture` で更新領域を青く重ねた画像を保存できる。固定幅 ASCII の 1 行で数値の追加、短縮、移動、消去を繰り返す。列の差分は左右 1 セルずつ広げ、その領域だけをクリアし、同じ範囲に描画を制限して行を再生する。5 状態とも色を重ねる前の FBO 全体が全面再描画の RGBA と一致した。

| 200 フレーム、完了待ち込み | 行単位 p50 / p95 | 列単位 p50 / p95 |
|---|---|---|
| llvmpipe | 874 / 976 µs | 867 / 949 µs |
| D3D12、RTX 4070 Ti | 376 / 426 µs | 374 / 421 µs |

中央値の差は両方とも 1% 未満。広い文字や合字などへ適用範囲を拡大する根拠としては弱いため、通常描画は行単位を維持した。

## 調査時の優先順位

以下は実装前の bcon d7afa02 を基準にした調査記録。

| 順 | bcon で行うこと | 根拠と合格条件 |
|---|---|---|
| 1 | DECSC / DECRC と 1049 の折り返し待ちを保存する | 10 桁目直後に保存・復元して 1 文字書くと 1 行 10 列に残る。2 行 2 列が期待値。EL、BS、CUU による解除を維持。幅変更を挟む場合も試す |
| 2 | 通常画面と別画面の保存カーソルを独立させる | 1049 進入時の位置と別画面での ESC 7 が再進入後に消える。繰り返し、1047、RIS、リサイズ、文字集合、Kitty スタックを別々に確認 |
| 3 | 高頻度の検索結果を圧縮し、最初の一致までの待ちを短くする | 99 万件で初回約 29 ms。件数、重複一致、逆順、履歴追放後の n/N を維持。該当なしの短い検索を遅くしない |
| 4 | 空白に付いた結合文字を保持する | 上流 3 セルで欠落。描画、コピー、検索、リフローで同じ文字列を得る。空白のキーキャップを 2 セルにしない |
| 5 | 自動認識 URL の末尾を補正する | 括弧に囲まれた URL に余分な閉じ括弧と句点が入った。対応する括弧と IPv6 を保ち、明示された OSC 8 は変えない |
| 6 | マウス選択中にペイン端で履歴を自動スクロールする | 現在は最終セルで停止。ポインターが静止しても継続し、解放・VT 退避・ペイン消滅で即時停止。アプリのマウス報告を奪わない |
| 7 | 貼り付けの改行と ETX を経路ごとに検証する | 通常、括弧付き、IME、検索を別々にバイト検査。シェルとエディタの実挙動を確認してから変更 |
| 8 | Kitty の左右修飾キー・テンキー・Super の報告範囲を詰める | 要求したアプリだけに適用。通常入力、IME、端末側のキー割り当て、tmux 経由は独立に確認 |
| 9 | 描画範囲を可視化してから列単位の更新を試す | 計測時だけ変更範囲を別出力。全面再描画との画素一致を条件に、利益が出る場面に絞る |

## 比較対象と読み方

- A は [Alacritty 本体 3eb1538](https://github.com/alacritty/alacritty/tree/3eb15387addf2861e07fbc02c3aa628725199333/alacritty)、T は同じ版の端末コア。0.18.0-dev / 0.26.1-dev。[v0.17.0 の実体 94e7c88 からの差分](https://github.com/alacritty/alacritty/compare/94e7c8874e526b1e67b349d9ba30ddf81669119e...3eb15387addf2861e07fbc02c3aa628725199333)は 27 コミット、33 ファイル。V は Cargo.lock の vte 0.15.0。B は [bcon d7afa02](https://github.com/sanohiro/bcon/tree/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc)。以下の行番号はこの版に固定した。
- 上流本体 82、端末コア 133、記録再生 45、ドキュメント 1 の各試験が成功。bcon の差分試験は [別紙](alacritty-vt.ja.md)。X11 の実行確認は Xvfb 上。Wayland、macOS、Windows の挙動はソースに基づく。実機 GPU、実トラックパッドの測定は行っていない。
- [従来の実測](performance.md)にある Weston 上の Alacritty 0.15.1 は別の比較。今回は現行版のキーから表示までの順位を測っていない。新たに測ったのは検索処理、端末応答、セルの一致。bcon は DRM/KMS、Alacritty はウィンドウシステムを経由する。

## 1. PTY からページ反転まで

| 段階 | Alacritty | bcon の判断 |
|---|---|---|
| PTY の生成と終了 | Unix で親子、制御端末、サイズ、子の終了イベントを管理。終了時に出力を読むかは設定と分岐を確認する。[T tty/unix/mod 200–319](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/tty/unix/mod.rs#L200-L319) [T event_loop 205–310](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L205-L310) | セッションと前景プロセスを扱う。子の終了と読み残しを別に判定する現在の経路を維持。[B terminal/pty 627–652](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/pty.rs#L627-L652) [B terminal/pty 1283–1332](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/pty.rs#L1283-L1332) |
| 読み取りと排他 | 1 MiB の読み取り領域を用意。ロックが取れなければ追加で読み、処理後の累積が 65,535 バイト以上なら譲る。1 回の処理の厳密な上限ではない。[T event_loop 24–27](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L24-L27) [T event_loop 104–172](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L104-L172) [T sync 10–46](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/sync.rs#L10-L46) | bcon はペイン間の公平性を 4 KiB の処理単位と 1 ms の期限で制御する。先読み量と解析量を分ける。単一デコーダ呼び出しは期限を越え得る。[B pane/tab 373–468](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/pane/tab.rs#L373-L468) [B terminal/mod 1273–1318](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L1273-L1318) |
| 書き戻し | メッセージをキューに積み、短い書き込みの残りを保持。[T event_loop 174–203](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L174-L203) [T event_loop 409–454](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L409-L454) | 非同期に残りを書き、必要な間だけ POLLOUT を監視。連続貼り付け中の応答順、終了時の残りを試す。[B terminal/pty 495–539](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/pty.rs#L495-L539) [B main 79–136](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L79-L136) |
| 入力の集約 | WindowContext がイベントをため、AboutToWait / RedrawRequested で端末をロックして処理。更新と描画要求をまとめる。[A window_context 401–495](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/window_context.rs#L401-L495) [A event 475–499](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L475-L499) | bcon のマウス位置更新は最後の移動にまとめられる。押下・解放をまたいで移動をまとめるとクリック先が変わる。[B main 4918–4956](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L4918-L4956) |
| 描画との境界 | 表示するセルを Vec に集め、選択、色、カーソル、変更範囲を確定し、GL 呼び出しの前にロックを解放。[A display/mod 775–853](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L775-L853) | UI と PTY の共有ロックを短くする設計。bcon に毎フレームのセル複製を導入する理由は薄い。行参照と圧縮行を保持。[B terminal/grid 2934–2975](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L2934-L2975) |
| 表示待ち | X11 では swap 後に finish し次回 clear の待ちを避ける。非 Wayland では実リフレッシュ間隔に合わせ次を予約。関数のコメントより呼び出し条件を優先。[A display/mod 1015–1048](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L1015-L1048) [A display/mod 1435–1459](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L1435-L1459) [A display/mod 1576–1600](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L1576-L1600) | KMS の完了通知と表示待ちを維持。常時 glFinish や固定 60 Hz のタイマーは追加しない。計測は入力、送出、出力、描画、表示完了に分ける。[B latency 120–200](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/latency.rs#L120-L200) |

### 問い合わせだけで再描画するか

色とサイズの照会は Alacritty の端末側で応答生成イベントに変換される。UI 側の応答処理自体は PTY に書くだけ。ただし入力を解析したループは同期バッファ外のバイトを処理すれば Wakeup を送れ、受け手は dirty を立てる。[X11 上の実験](alacritty-vt.ja.md)ではサイズ・前景色・カーソル位置を個別に 20 回問い合わせ、各ケースで描画要求が対照より 20 回増えた。毎回必ず swap するという意味にはならない。[T term/mod 1675–1691](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L1675-L1691) [T term/mod 2259–2272](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L2259-L2272) [A event 1911–1938](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L1911-L1938) [T event_loop 151–171](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/event_loop.rs#L151-L171) [A event 418–426](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L418-L426)

bcon では解析結果の変更フラグを保つ。回帰試験は CSI 6 n、14/16/18 t、OSC 4/10/11/12、DECRQM、Kitty フラグ問い合わせを通常・同期・非表示ペインで繰り返し、返答数と描画数を別に取る。カーソル点滅を止めて、文字を 1 字挟んだ場合だけ表示が変わるか確認する。[B terminal/parser 178–195](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/parser.rs#L178-L195) [B terminal/parser 458–473](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/parser.rs#L458-L473) [B terminal/parser 529–555](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/parser.rs#L529-L555) [B terminal/parser 1238–1269](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/parser.rs#L1238-L1269) [B pane/tab 402–443](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/pane/tab.rs#L402-L443)

## 2. 描画領域、GPU、フォント

### 画面の変更範囲と実際の描画量を分ける

T は行ごとの左右端を記録し、カーソルの旧位置と新位置を含めて取得する。A は現在と次のフレームを持ち、選択や Vi カーソルを合成する。座標を左下原点へ変換し、左右 1 セル、上下およそ半セルの余裕を持たせ、重なる矩形を結合する。極小ウィンドウで負の Y が出る試験も追加された。[T term/mod 145–202](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L145-L202) [T term/mod 458–498](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L458-L498) [A display/damage 46–128](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/damage.rs#L46-L128) [A display/damage 227–276](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/damage.rs#L227-L276) [A display/damage 355–368](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/damage.rs#L355-L368)

それでも A は表示セルを列挙し背景を clear する。矩形を渡すのは EGL + Wayland かつデバッグ表示が無効な swap。ベル発光中、ヒント、検索で全面扱いにもなる。これを「変更セルだけを GPU に送る」と読むと設計判断を誤る。[A display/mod 607–625](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L607-L625) [A display/mod 785–858](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L785-L858)

B は保持 FBO の行消去、バッファ年齢に応じたコピー、条件付きの直接描画を既に持つ。最初に取り入れるのは矩形の観測。旧カーソル、論理編集、余白を含む消去、実際に送った矩形、表示面へコピーした範囲を別々に記録する。オーバーレイを通常の保持画像に焼くと次フレームが汚れる。テスト時に別画像に描く方がよい。[A display/mod 1017–1032](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L1017-L1032) [B gpu/fbo 200–275](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/fbo.rs#L200-L275) [B gpu/fbo 331–352](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/fbo.rs#L331-L352) [B main 5541–5596](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L5541-L5596) [B main 5781–5828](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L5781-L5828)

列単位の試作は単一ペイン、回転なし、等幅 ASCII、合字なし、画像なしから始める。行の解析は維持し、消去・転送の面積だけを変える。全角後半、斜体、結合文字、選択端、前フレームの長い文字列が消えた場合は旧範囲も必要。全角・合字・絵文字へ拡大する前に連続したカーソル移動とバッファ年齢 0/1/2/3 を全面描画と比較する。過去の [描画試験](performance.md)で見送りになった全面コピーや行クリップを無条件で再導入しない。

### 描画の種類とバッチ

| 部位 | 読み取れた仕組み | 採否 |
|---|---|---|
| API の選択 | GL の種類、GLSL バージョン、設定で GLSL3 / GLES2 / GLES2Pure を選択。[A renderer/mod 119–175](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/mod.rs#L119-L175) | bcon は GLES3 前提。古い API 用の別経路は不要 |
| GLSL3 | 65,536 インスタンスまで。BufferSubData で送信し同じバッチを背景と文字の 2 回描く。二出力ブレンドを使う。[A renderer/text/glsl3 23–54](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/glsl3.rs#L23-L54) [A renderer/text/glsl3 220–260](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/glsl3.rs#L220-L260) | B は 56 バイトのインスタンスと線形光での前景・背景合成を使う。virgl の VBO 再利用対策を保つ。[B gpu/lcd_renderer_instanced 92–157](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/lcd_renderer_instanced.rs#L92-L157) [B gpu/lcd_renderer_instanced 290–345](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/lcd_renderer_instanced.rs#L290-L345) [B gpu/lcd_renderer_instanced 914–945](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/lcd_renderer_instanced.rs#L914-L945) |
| GLES2 | 拡張があれば二出力、なければ背景に続き複数回のブレンド。[A renderer/text/gles2 372–421](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/gles2.rs#L372-L421) | API 名だけで速度は比較できない。B の llvmpipe 限定の背景コピーを維持。[B gpu/lcd_renderer_instanced 780–857](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/gpu/lcd_renderer_instanced.rs#L780-L857) |
| 装飾 | 同じ行の同色で隣接した線をまとめ、全角は後半も含める。取り消し線の色と下線色を分ける。[A renderer/rects 166–224](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/rects.rs#L166-L224) | B にも線の結合がある。点線や破線が多い場合のみ、個別の短い矩形を 1 本の手続き描画に集約する実験が可能。位相と改行を画素検査。[B main 6195–6366](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L6195-L6366) |
| GPU リセット | robustness 対応を判定し、現在のコンテキストを検査・再作成。[A renderer/mod 281–322](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/mod.rs#L281-L322) [A display/mod 556–605](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/mod.rs#L556-L605) | B はさらに VT、サスペンド、KMS 出力、画像再転送を復元する必要がある。GL だけの再生成に縮小しない。[B main 3202–3341](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L3202-L3341) |

### 字形の生成と寿命

1. A は標準、太字、斜体、太字斜体のフォントキーを選び、文字・サイズ・フォントをキーにする。不可視文字とタブは空白扱い。ゼロ幅文字は同一位置へ別の字形として追加する。[A renderer/text/mod 120–174](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/mod.rs#L120-L174) [A renderer/text/glyph_cache 117–164](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/glyph_cache.rs#L117-L164)
2. 罫線、ブロック、追加の Legacy Computing 記号の一部、Powerline 4 文字には組み込みラスタライザがある。欠字はフォント・サイズ単位で共用。B は罫線や Powerline、点字、欠字の共有、隣が埋まったアイコンの縮小を既に持つ。追加記号は欠けた実例を集めてから判断する。[A renderer/text/builtin_font 23–49](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/builtin_font.rs#L23-L49) [A renderer/text/glyph_cache 200–249](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/glyph_cache.rs#L200-L249) [B main 414–458](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L414-L458) [B font/lcd_atlas 389–458](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/lcd_atlas.rs#L389-L458)
3. A は 1024² のアトラスへ字形ごとに転送。GLES では必要に応じ RGB を RGBA に展開。満杯なら次のページを再利用または追加し、ページ変更時にバッチを区切る。クリア後もページは残る。巨大すぎる字形には空の情報を返す。[A renderer/text/atlas 12–18](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/atlas.rs#L12-L18) [A renderer/text/atlas 119–199](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/atlas.rs#L119-L199) [A renderer/text/atlas 251–296](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/atlas.rs#L251-L296) [A renderer/text/mod 120–135](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/renderer/text/mod.rs#L120-L135)
4. B は 2048² の論理アトラスを使い、更新範囲の転送と満杯後の再利用がある。[先の計測](performance.md#windows-terminal-rendering-experiments)では 16 px の漢字 9,893 種が入った。追加ページは同一フレームでの欠字が実証されたときに上限付きで試す。フォントサイズ変更後の残存メモリとページ切り替え回数も取る。[B font/lcd_atlas 460–530](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/lcd_atlas.rs#L460-L530) [B font/lcd_atlas 1051–1088](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/lcd_atlas.rs#L1051-L1088)
5. B の Rustybuzz による行整形、字形 ID、クラスタ、CJK の em 基準の位置、絵文字は維持する。A のセル単位の実装で置換すると結合列や合字の評価をやり直す必要がある。比較対象は日本語と英数混在、NFD、半角濁点、ZWJ、国旗、VS15/16、文字色の境で切れる合字。[B font/shaper 101–214](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/shaper.rs#L101-L214) [B font/lcd_atlas 54–80](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/lcd_atlas.rs#L54-L80) [B font/lcd_atlas 874–944](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/lcd_atlas.rs#L874-L944) [B font/emoji 1299–1320](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/font/emoji.rs#L1299-L1320)

A にはセルの色に依存するカーソルのコントラストが低い場合にテーマ色へ戻す処理がある。B も自動補正と OSC 12 の明示指定を区別する。比率だけを移さず、反転・選択・背景画像・点滅・横幅 2 の文字を含む明暗両テーマで検査する。[A display/content 112–146](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/content.rs#L112-L146) [B main 8425–8539](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L8425-L8539)

## 3. 行、履歴、選択

- **割り当て**。T の Storage は行の原点を循環させる。容量不足時には必要量と 1,000 行の大きい方を追加し、余剰が増えると縮める。これはスクロール履歴の上限とは別。行の `occ` は再初期化が必要な先頭からの範囲。末尾のセルとテンプレートの背景が異なると全幅を消す。[T grid/storage 96–139](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/storage.rs#L96-L139) [T grid/storage 180–233](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/storage.rs#L180-L233) [T grid/row 73–92](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/row.rs#L73-L92) [T term/cell 113–130](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/cell.rs#L113-L130)
- **bcon の選択**。圧縮行は通常の ASCII に 1 セル分の構造体を要しない。既定背景へ戻すとき密な配列を解放する。色付きの広い行の再初期化だけを別計測し、短い書き換えが続く場合に限り `occ` 相当を検討する。定型的な千行の先行割り当ては行わない。[B terminal/grid 790–873](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L790-L873) [B terminal/grid 2806–2888](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L2806-L2888)
- **履歴を見ながら出力**。T の `display_offset`、スクロール範囲、履歴行の回転、選択の回転は別の処理。部分スクロールでは上端が先頭かを区別する。B の履歴総数と表示オフセット、圧縮行、画像の座標の対応を保つ。試験対象は上下マージン内のスクロール中に履歴上限に到達する場合。[T grid/mod 154–191](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/mod.rs#L154-L191) [T grid/mod 252–309](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/mod.rs#L252-L309) [T selection 137–191](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/selection.rs#L137-L191) [B terminal/grid 2917–2977](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L2917-L2977)
- **リサイズ**。T は高さ増減、幅拡大・縮小、通常・別画面のリフロー可否を分ける。B は折り返した論理行を再構築し、右端の全角用詰め物を落とし、複数の位置を追跡する。今回の保存カーソル修正ではライブカーソルだけでなく保存側もテストする。[T term/mod 655–713](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/mod.rs#L655-L713) [T grid/resize 14–102](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/resize.rs#L14-L102) [T grid/resize 245–310](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/grid/resize.rs#L245-L310) [B terminal/grid 4225–4308](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L4225-L4308) [B terminal/grid 4349–4416](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L4349-L4416) [B terminal/grid 4621–4680](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/grid.rs#L4621-L4680)
- **選択**。T はセルの左右どちらを指したかを端点に持ち、単純、単語、行、矩形の各方式で範囲を解決する。対応括弧の検索もある。B は既存の全角選択を保ち、履歴にまたがるローカルドラッグの端点をコピー用の論理座標と整合させたい。矩形選択や Vi のキー追加は別の UX 判断。[T selection 271–386](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/selection.rs#L271-L386) [T term/search 472–541](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/search.rs#L472-L541) [T vi_mode 74–193](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/vi_mode.rs#L74-L193) [B terminal/mod 2915–2964](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L2915-L2964) [B terminal/mod 3664–3778](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L3664-L3778)

## 4. 検索で実際に時間とメモリを使う場所

A は入力中の近傍探索を 1,000 行に制限し、未発見なら 500 ms 後の再検索を予約する。履歴が短ければ制限を外す。表示ハイライト用には折り返しをたどり、画面の前後各 100 行で打ち切る。描画時は座標順に一致範囲を進める。T の RegexSearch は前後方向の lazy DFA を作り、大文字の有無で比較方法を選ぶ。[A event 71–77](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L71-L77) [A event 1512–1538](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L1512-L1538) [A event 1563–1609](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L1563-L1609) [A display/hint 318–333](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/hint.rs#L318-L333) [A display/content 524–543](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/display/content.rs#L524-L543) [T term/search 34–97](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/search.rs#L34-L97) [T term/search 121–179](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty_terminal/src/term/search.rs#L121-L179)

B は検索語入力時に古い一致を消し、確定時に全件を収集する。通常の文字列は重複一致が可能。正規表現や大文字小文字無視は完全な論理行を扱い、長さ制限もある。編集が入ると影響を受けた論理行の先頭から無効にして、次回の移動時に再検索する。入力中の待ち時間を増やす変更には意味がない。[B terminal/mod 3270–3313](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L3270-L3313) [B terminal/mod 3459–3511](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L3459-L3511) [B terminal/mod 3512–3590](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/mod.rs#L3512-L3590)

### 実測

[検索の再現コード](alacritty-probes.ja.md#検索の対照実験)を参照。

100 列 × 37 行、履歴上限 10,000 行。ASCII の a を 99 文字と CR LF で 1 行にし、10,000 回供給した。x86-64 の release ビルド、各 11 回の初回と残り 10 回の中央 2 値の小さい方。端末出力の供給、GPU、キー入力、表示待ちは時間に含めない。単発の調査で、ビルドと一部重なった。下記 2 表の仕事量は異なる。

**B の execute_search** は全件と座標を保存する。各検索語で検索状態を作り直し、同じ語の反復は結果領域を再利用。正規表現の構築も関数内。容量は VecDeque の capacity × 4 × sizeof(usize) で、プロセス RSS とは別の値。

| 検索 | 初回 | 反復 | 一致数 | 結果用の確保容量 |
|---|---:|---:|---:|---:|
| missing、通常 | 1.70 ms | 1.69 ms | 0 | 0 |
| a、通常 | 28.59 ms | 15.97 ms | 990,000 | 32 MiB |
| a+、正規表現 | 6.41 ms | 5.73 ms | 10,000 | 512 KiB |

**T の search_next** はコンパイル済みの式で画面左上から右方向の次の 1 件を探す。最初のセルで一致するケースは極端な下限。UI のハイライト、全件数、逆順の索引は含まない。

| 検索 | 初回 | 反復 |
|---|---:|---:|
| missing、制限なし | 11.58 ms | 11.38 ms |
| missing、上限 1,000 行 | 1.17 ms | 0.97 ms |
| a、先頭で一致 | 2.71 µs | 0.08 µs |
| a+、先頭行で一致 | 4.42 µs | 1.89 µs |

**提案**。まず通常の 1 行内の一致を行単位でまとめ、先頭列・終端列だけ保存する。連続する等間隔の一致は範囲と個数にできる。行をまたぐ一致は現行表現に残す。行ごとの累積件数を使えば n/N と「現在位置 / 総数」を維持できる。それでも確定時に長く止まるとき、画面近傍を優先し、残りをフレーム間で進める。途中の件数を確定値として見せない。検索世代、出力による無効化、履歴の追放、幅変更で古い仕事を破棄する。検索終了後に過大な容量を保持していないかも確認する。

比較用に `aaa` 中の `aa`、日英混在、結合文字、行アンカー、空一致、長いソフトラップ、履歴先頭からの逆検索を用意する。見つからない語の速度、初回一致、総数確定、保持容量を別に測る。正規表現エンジンを丸ごと入れ替える判断材料はない。

## 5. 設定、ウィンドウ、セッションの管理

| 課題 | 読んだ実装 | bcon への判断 |
|---|---|---|
| 設定の合成 | A の import は再帰制限 5。ファイルの正規化、読み込み、オプション適用、再読込を分離。[A config/mod 38–44](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/mod.rs#L38-L44) [A config/mod 121–179](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/mod.rs#L121-L179) [A config/mod 238–333](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/mod.rs#L238-L333) | B のシステム・ユーザー設定の階層、配列置換、診断を保つ。追加ファイルが必要になったら継承元のパスと適用順も診断に出す。[B config/mod 974–1010](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/config/mod.rs#L974-L1010) [B config/mod 1113–1190](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/config/mod.rs#L1113-L1190) |
| 変更検出 | 親の監視、10 ms のまとめ処理、1 秒のポーリング代替、監視対象の差分で再起動。[A config/monitor 17–112](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/monitor.rs#L17-L112) [A config/monitor 124–184](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/monitor.rs#L124-L184) | B は原子的な置換・兄弟ファイルを既に試験する。保存失敗、書き直し、リンク先変更で旧割り当てが欠けないかを先に測る。[B config/mod 1752–1845](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/config/mod.rs#L1752-L1845) [B config/mod 1901–1946](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/config/mod.rs#L1901-L1946) [B main 3391–3444](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L3391-L3444) |
| キーの競合 | A は一致に必要なモードと除外モードを持ち、入力、修飾、適用条件を比較する。[A config/bindings 54–84](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/bindings.rs#L54-L84) [A config/bindings 762–790](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/config/bindings.rs#L762-L790) | B の競合検査は内部の割り当てが対象。将来条件を増やすなら前置キー待ち、検索、コピーモード、通常の到達可能な組合せで検査。外部アプリの設定は読まない。[B config/diagnostics 81–130](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/config/diagnostics.rs#L81-L130) |
| ウィンドウの分離 | WindowId ごとにイベント、描画、上書き設定、タイマーを分け、終了時に取り除く。Unix IPC で新規ウィンドウ等を要求。[A window_context 261–366](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/window_context.rs#L261-L366) [A event 418–450](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L418-L450) [A polling/ipc 51–116](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/polling/ipc.rs#L51-L116) | B には既にペイン ID、タブ、共有ログインセッションがある。操作の遅延実行は予約時の ID に帰属させる。閉じた後のタイマーと IME の遅着を別ペインに渡さない。[B pane/tab 57–126](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/pane/tab.rs#L57-L126) [B terminal/pty/session 117–184](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/terminal/pty/session.rs#L117-L184) |
| 電力と復帰 | 表示可能性、描画要求、カーソル点滅、入力後の再スケジュールを管理。[A window_context 366–399](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/window_context.rs#L366-L399) [A event 1630–1690](https://github.com/alacritty/alacritty/blob/3eb15387addf2861e07fbc02c3aa628725199333/alacritty/src/event.rs#L1630-L1690) | B は VT 非アクティブ中も必要な出力処理を継続し、復帰時の画像・カーソル・KMS の世代を合わせる。ウィンドウの非表示処理だけでは代替できない。[B session/mod 27–92](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/session/mod.rs#L27-L92) [B main 3248–3330](https://github.com/sanohiro/bcon/blob/d7afa0282e024f5664d1dc0a80d2f37ad0b554cc/src/main.rs#L3248-L3330) |

## 6. 再調査の条件

- **上流更新**。基準コミットからの差分を `alacritty/src/{renderer,display,input,config,polling}`、`event.rs`、`window_context.rs`、`alacritty_terminal/src`、`alacritty_terminal/tests/ref`、Cargo.lock に絞る。vte、crossfont、unicode-width、winit、glutin の更新は依存側も追う。差分がなければ全体を再読する必要はない。
- **表示条件の変化**。新しい GPU ドライバの導入、アトラス満杯が 1 画面内で繰り返す実例、部分更新と全面描画の画素差、入力 p95 の悪化を観測したときに該当箇所を再検討する。AVX / NEON の追加は今回の調査からは推さない。
- **範囲外**。Alacritty の配布・署名、プラットフォーム固有のアプリメニュー、OS 固有のウィンドウ装飾の移植は対象外。bcon の Kitty 画像、Sixel、KMS プレーン、ペイン分割の性能は、Alacritty の文字描画だけでは評価できない。[試験ガイド](../tests/automation/README.md)の専用シナリオを使う。
