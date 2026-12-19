# foot 1.29.0 の実装経路と bcon への適用判断

[測定結果と採用候補](foot-terminal.ja.md) ・ [端末応答の差と再現手順](foot-terminal-probes.ja.md)

2026-12-19。ソースは [foot 1.29.0](https://codeberg.org/dnkl/foot/src/tag/1.29.0) と bcon 9862045 に固定。以下のリンクは実際に比較したリビジョンを指す。実装から読み取れる仕組みと、実行して測った効果を区別する。

## 1. PTY の読み取りと表示のタイミング

- [イベントループ](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/fdm.c#L415)は epoll を使う。[PTY 読み取り](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L258)は 24 KiB のバッファで通常最大 10 回、HUP 時は上限を外して残りを回収する。通常時の 240 KiB は読み取りの上限で、実際の処理バイト数は read の戻り値次第。対話的なリサイズ中は暫定グリッドへの書き込みを防ぐため読み取りを止める。
- [遅延タイマー](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L300)は途中まで描いたフレームの表示を避ける。短いタイマーを受信ごとに延長し、長いタイマーは最初だけ設定する。[既定値](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/config.c#L3665)は 0.5 ms と約 8.33 ms。これはアイドル時の待ちの上限で、表示完了期限ではない。アプリ指定の同期更新には[別のタイムアウト](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L612)がある。
- bcon は [PTY 処理](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/mod.rs#L1378)と[表示直前の集約](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/main.rs#L5385)を分ける。スクロールが続く単一ペインではリフレッシュ周期と 12 ms の小さい方を上限にする。入力のエコー待ちも独立している。foot の定数を全出力に入れると単発キーまで待たせる可能性がある。試すなら非同期の複数行書き換えに限定し、空白フレーム数とキーの p95 を同時に記録する。
- [foot の書き込み](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L153)は貼り付け用と通常用を分離し、貼り付け受信中に別の入力が割り込むのを抑える。bcon の[貼り付け](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/mod.rs#L3085)は整形済みの全体を一度に渡し、[入力キュー](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/pty.rs#L495)は 16 MiB が上限。現在の一括投入で順序は保てる。将来ストリーム化するならブラケットの途中にキーや端末応答を混ぜない試験を先に用意する。

## 2. 描画、バッファ再利用、スクロール

foot の主経路は CPU 上の Pixman と Wayland 共有メモリ。Weston による合成が後段にある。bcon は GLES の描画結果を DRM/KMS に渡す。比較試験の時間にはゲストの画面取得も含まれる。

| 処理 | foot の仕組み | bcon の判断 |
|---|---|---|
| セルと行 | [属性 8 B、セル 12 B](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.h#L42)。clean、confined、selected 等をビットで保持。[行](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/grid.c#L86)には必要時に URL や下線の範囲を追加 | [bcon の行](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L621)は ASCII と属性範囲を圧縮し、必要時に展開している。セルの sizeof だけで履歴メモリを比較できない |
| 前フレームの補修 | [再利用先の修復](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L3198)で、スクロールがなければ前回の変更領域から今回全面更新する行を引いてコピーする。全行更新なら描き直す | [EditHistory](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/main.rs#L1578)は同じシーン・編集帯が必要な世代分連続した場合に再利用する。将来、異なる編集帯の和集合を使う場合も、バッファ年齢不明、表示失敗、ペイン変更時は無効化が必要 |
| ワーカー | [別バッファの取得が続くと](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L3374) 10 フレームを超えたところで、設定とワーカー数に応じ事前補修を有効化。[行処理と補修](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L2184)にワーカーを使う | GL コンテキスト、グリフアトラス、表示フェンスの所有関係が異なる。描画スレッドの一律増加は保留 |
| スクロール | [上移動](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L1319)と[下移動](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L1432)を分ける。移動行数と領域外の上下行数の和が画面の半分未満で、共有メモリが対応していれば [SHM の移動](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/shm.c#L275)を試す。失敗時や大きい移動では memmove | [bcon のコピー判定](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L1751)と[行移動](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L2997)は全画面から履歴に流れる上方向が中心。上下固定の TUI に向けて領域単位の移動と再描画コストを測る価値がある。SHM 固有のページ操作は不要 |
| はみ出す字形 | [セル描画](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L999)時に枠内に収まるか記録し、[事前走査](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L3461)で隣接セルにも更新を広げる | bcon の[編集帯](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/main.rs#L5872)は上下の保護行も再生する。横方向まで更新を細分化する場合は斜体、結合文字、アイコン、合字の前回のはみ出しも含める |

部分スクロールの試作条件は、同じ領域・同じ方向の移動をまとめ、露出行と移動前に汚れていた行を追跡すること。画像や選択が交差する場合、領域が変わった場合は通常再描画に戻す。画素が合っただけでは採用しない。GPU コピー量、描画時間、連続入力中の遅延も比較する。

## 3. フォント、書記素、文字幅

[印字](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L4238)で書記素の結合状態を管理し、[複合文字の検索](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/composed.c#L55)ではキー衝突も処理する。[描画](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L946)は fcft に書記素または単一文字を渡す。文字列全体のプログラミング合字と、一つの書記素内の合成は別の処理。bcon では [整形済みの行と区間](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/font/shaper.rs#L107)を再利用し、選択・検索・カーソル・前景色の境界を反映する。[グリフの格納](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/font/lcd_atlas.rs#L460)は GPU アトラスに集約している。

[OSC 66](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/osc.c#L1130)は w を解析し 7 までの値を受理する。s による拡大に対応したとは解釈できない。bcon に導入するなら、指定幅に対応できないときも可視文字を失わず、選択、検索、リフローで元の文字列を取得できることが重要。特に w=3 の abc を 3 個の独立した 3 セル文字にしない。

[DEC 2027](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/csi.c#L562)は書記素処理の切り替えを伴う。bcon は既定で書記素を扱うが、OFF でどの幅規則に戻すかを決める前に切り替え対応を広告しない。文字幅表の世代差は端末本体とライブラリの両方に依存する。

## 4. VT パーサーと通知

[foot のパーサー](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/vt.c#L1101)は入力状態を保持し、各バイトを CSI、OSC、DCS、UTF-8 などの状態別処理へ分岐する。APC は [SOS/PM と同じ経路](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/vt.c#L1026)。bcon は [高速な ASCII 処理](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L2342)と [APC/DCS を含む逐次処理](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/mod.rs#L1582)を併用する。Kitty 画像を処理する bcon では APC を読み飛ばせない。

- [モード設定](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/csi.c#L380)、[照会](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/csi.c#L646)、[保存](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/csi.c#L695)、[復元](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/csi.c#L741)を一組で評価する。DECRQM の応答だけ追加しても入力は変わらない。
- [可視性](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/terminal.c#L3330)は CSI ? 998 n の単発照会と DECSET 2033 の購読を分ける。bcon では VT が前面か、選択中のタブか、ズームで隠れているかを組み合わせる。分割された非アクティブペインも可視になり得る。フォーカス通知との混同に注意。
- [選択色](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/osc.c#L1391)は OSC 17/19 と 117/119 で扱える。bcon は通常描画、選択、カーソル下の反転表示が別経路。追加時は [既存の配色保存](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/parser.rs#L1289)にも含める。選択がないときの更新や照会だけでフレームを要求しない。
- foot は OSC 22 で形を設定できても、今回の Kitty 形式の現在形照会には返答しない。bcon の形のスタック、OSC 99 の同一 ID 更新、OSC 21 の一括処理を維持する。

## 5. キー、マウス、タッチパッド、IME

[キー入力](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L1588)から[従来形式](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L1038)と[Kitty 形式](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L1218)へ分かれる。[リピートの開始と解除](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L723)とフォーカス離脱時の状態管理を合わせて読む。bcon には押下を受けたペインへの解放経路と[キー報告の追跡](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L1215)がある。修飾キーそのものが送信されるときの修飾状態には差が残った。通常キーの互換性を保ち、押下・反復・解放を個別に検証する。

[高分解能ホイール](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L3432)は軸別の 120 単位の残差を保持し、フレーム単位で重複を避ける。[代替画面用の矢印生成](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L3305)はキー処理経路を通る。bcon の[スクロール分岐](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/main.rs#L5026)も指とホイール、履歴用の行量とアプリ用のノッチを区別する。代替スクロール追加時はキー割り当て、IME、実キーリピートを起動せず、アプリのカーソルモードを尊重する。マウス報告要求を優先する。

[入力中のポインター非表示](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/input.c#L1616)は修飾キー単体を除外する。bcon ではソフトウェアと DRM の両方で、非表示中に届いた形変更を次の移動で反映できる設計が必要。

[IME](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/ime.c#L103)は preedit と commit を一旦保持し、done で serial と対象を照合する。bcon の [Fcitx5 処理](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/main.rs#L1358)もペインと検索状態を区別している。Wayland の serial を直接移植する理由はない。今回の Weston では text-input が提供されず、foot の変換性能は比較できなかった。

## 6. 履歴、検索、リンク、コピー

[行番号をマスクするリング](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/grid.c#L39)と[リフロー](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/grid.c#L816)で、追加属性と表示位置を再配置する。[OSC 133](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/osc.c#L1603)はプロンプトとコマンド境界を行に記録する。bcon は [履歴内の位置の再計算](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L4361)と最大 256 件の出力範囲を持つ。行に移すだけでメモリが減るとは限らない。

[検索](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/search.c#L286)は大文字があれば大小を区別する。[選択範囲](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/selection.c#L346)は区切り文字を利用でき、[引用符探索](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/selection.c#L525)もある。bcon の [単語選択](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/mod.rs#L3012)は空白中心でパスを丸ごと選ぶのに向く。既定を維持し、区切り指定や引用符内の選択を別操作として試せる。

[URL の収集](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/url-mode.c#L554)、短いラベルの割り当て、表示、終了時の状態復帰はキーボード主体の操作に有用。bcon の [URL 検出](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/mod.rs#L3283)はクリック位置から論理行をたどる。全セルから同じ関数を呼ぶと長い折り返し行を何度も走査する。可視論理行を一度だけ走査し、明示された OSC 8 リンクを優先してコピーする。

## 7. 画像とプロセスの管理

[foot の Sixel 上書き](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/sixel.c#L661)は元の矩形から上書き領域を引き、残った矩形を処理する。[スクロール](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/sixel.c#L417)、[再配置](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/sixel.c#L1045)、[描画](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/render.c#L1686)にも専用の経路がある。bcon の [重なり判定](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L2877)は交差した画像配置を削除する。既存の [Yazi の消去を想定した試験](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/grid.rs#L5742)と競合するため、単に残す方向へ切り替えるのは危険。領域の断片数に上限を設け、全面消去、連続プレビュー、同位置の置換を別々に確認する。

[footclient](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/client.c#L161) と [サーバー](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/server.c#L144)は端末作成とクライアントへの終了通知を分離する。[子プロセス回収](https://codeberg.org/dnkl/foot/src/commit/da1a14a4ebe8154ef3609ef5faf69bad4888fba9/reaper.c#L84)はイベントループで管理する。bcon は複数ペインが既にプロセスとレンダラーを共有し、[PTY の回収](https://github.com/sanohiro/bcon/blob/986204583edf03ab20648ef507a97a741d499fd9/src/terminal/pty.rs#L868)も独立させている。常駐サーバーの追加は今回の計測からは勧められない。
