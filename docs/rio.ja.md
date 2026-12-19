# Rio の実装と bcon への取り込み

2026-12-20 に [Rio 1653514](https://github.com/raphamorim/rio/tree/1653514e5964a7c4fefacd7247fc152e84f40779) と bcon a1d293d を比較した。計測は同じ環境で bcon の変更前後を比較したもの。Rio 本体の速度は測定していない。

## 取り込んだ変更

### 1. 作業ディレクトリの報告

Rio の [OSC 7](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/performer/osc.rs#L255-L312) と [OSC 9;9](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/performer/osc.rs#L753-L782) を参照した。以前は裸の絶対パスを無視し、`OSC 9;9` を通常の通知として表示していた。

bcon では `file://` 形式に限ってパーセントエスケープを復号する。裸の絶対パスや二重引用符で囲まれた ConEmu のパスに含まれる `%20`、空白、セミコロンはそのまま残す。空の報告で古い値を消す。単なる `OSC 9;9 BEL` は従来どおり本文が「9」の通知になる。パス報告による通知や再描画はない。ローカルパスを取得できないときのコピーにだけ使い、新しいシェルの開始位置には使わない。

### 2. 貼り付け

[Rio の貼り付け処理](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/paste.rs#L1-L105) は端末に作用する制御文字を空白に変える。bcon は通常貼り付けで Ctrl+C や ESC を送信しており、ブラケット付きでも一部の文字を取り除くと前後の単語がつながっていた。

両方の経路でタブ、CR、LF を除く C0、DEL、C1 を空白にする。通常貼り付けでは CRLF と LF を CR に変換し、ブラケット付きでは改行を保持する。変換不要な通常貼り付けは元の文字列を借用する。複数行の確認と一行化の操作は従来どおり。QEMU の `paste-bytes` と `paste-confirm` は raw モードで受け取ったバイト列を検査する。

### 3. バックグラウンドタブのベル

[Rio のタブごとのベル](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/context/mod.rs#L963-L1000) と同様に、表示中のタブだけ画面を点滅させる。その他のタブは、どのペインからベルが来てもタブの下に橙色の線を出す。同じタブでの連続したベルは表示を再更新しない。印はタブを移動しても追従し、タブを選択すると消える。ベル無効時に印は残らない。

### 4. OSC 本文の分割を省略

[Rio の OSC パーサー](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/performer/parser/mod.rs#L1016-L1031) は本文が始まる位置で分割を打ち切る。bcon の `osc_text_fields` もタイトル、パス、リンク、通知、幅指定テキストに必要なヘッダーだけを分割する。本文は元のバッファを参照する。数値が続く進捗表示や複数の色指定は従来のパラメーター処理を使う。

| OSC 2 の入力 | 変更前 | 変更後 |
|---|---:|---:|
| `shell; cwd` を5万回 | 57.22 ms | 44.63 ms |
| セミコロン4096個を1000回 | 224.63 ms | 13.94 ms |

デバッグ版の同一プロセスで各条件を5回ずつ実行した中央値。テスト用の `feed` で ESC ] 2 ; 本文 BEL を読み取りバッファへ渡し、処理後のタイトルも照合した。PTY の通信、GPU 描画、物理画面の表示時間は含まない。長い入力は区切り文字の数による影響を確かめるためのもの。

### 5. コピーモードで対応する括弧に移動

[Rio の bracket_search](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/crosswords/search.rs#L567-L610) を参考に、括弧上で `%` を押すと、同じ種類の入れ子を数えて前後の対応位置へ移動する。半角の `() [] {} <>` に加え `（） ［］ ｛｝ 「」 『』 【】 〈〉 《》` にも対応する。履歴は1行ずつ読み、選択を開始した位置を保つ。対応先がなければ動かない。文字列リテラルやコメントを区別する構文解析は行わない。

`v` → `%` → `y` で括弧を含む範囲をコピーできる。QEMU の `word-search` では `(a(b)c)` をコピーして貼り付け、コピーモード終了後の `%` もアプリに届くことを確認する。

### 6. Kitty と Sixel の画像 ID

[Rio の画像キー](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-graphics/src/lib.rs#L103-L136) は Kitty の32ビット ID と他形式の ID を別の範囲に置く。bcon は上位32ビットをペイン識別に使い、匿名画像には空き番号を最大値から降順に付ける。後から同じ番号で Kitty 画像を転送すると、既存の Sixel まで消えていた。

名前付き画像の転送が成功したときに衝突した匿名画像だけを別の空き番号へ移す。画素バッファ、メモリ計上、登録順は維持し、通常画面と退避中の画面の配置、GPU 転送対象を更新する。Sixel と ID なしの Kitty 画像を両画面で単体検査した。QEMU では `i=4294967295` の画像転送前後で Sixel の96×48画素が一致した。

## ほかに比較した処理

| 調査対象 | bcon での判断 |
|---|---|
| [変更範囲の種類](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/event/mod.rs#L115-L153)、[同期更新](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/context/renderable.rs#L149-L192)、[GPU の行更新](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/sugarloaf/src/grid/webgpu.rs#L340-L380) | Rio は画面のスナップショットに行の変更を反映し、前景と背景の更新を分ける。bcon は行単位の変更履歴、スクロール再利用、同期更新の境界を既に持つ。スナップショットを追加するとグリッドから描画までにコピーが増えるので見送った。 |
| [フォント探索](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/sugarloaf/src/font_cache.rs#L106-L143) と [文字幅テーブル](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/codepoint_width.rs#L1-L55) | Rio は文字とスタイルごとに探索結果を保持し、BMP と第1面の文字幅を初回に表にする。bcon は既存のグリフキャッシュ、ASCII や全角文字の連続処理を維持した。全端末で新たに表を構築するだけの効果は未確認。 |
| [IME](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-grid/src/preedit.rs#L1-L22)、[マウス](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/mouse/mod.rs#L32-L53) と [キーの適用モード](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/bindings/mod.rs#L169-L200) | 変換文字列が右端に来たときの位置調整、押下から解放までマウス操作の宛先を維持する処理を照合した。既定のアプリ向けキー送信や IME 操作は維持した。 |
| [スクロールバック](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/crosswords/grid/storage.rs#L168-L244) と [コマンド出力](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/crosswords/semantic.rs#L47-L112) | bcon には圧縮した行、折り返し情報、OSC 133 の出力範囲と `copy_last_output` がある。括弧移動は履歴検索用の文字列と列の対応を再利用する。 |
| [PTY](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/teletypewriter/src/unix/mod.rs#L881-L919)、[タイマー](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/scheduler.rs#L80-L123)、[設定監視](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/frontends/rioterm/src/watcher.rs#L8-L48) | bcon は PTY の子プロセスへの不要な FD 継承を防ぎ、入力と描画の期限を同じ待機処理に集める。設定の書き込み完了とファイル置換も監視済み。 |
| [VT スナップショット](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/rio-vt/src/crosswords/formatter.rs#L6-L35) と [グリフプロトコル](https://github.com/raphamorim/rio/blob/1653514e5964a7c4fefacd7247fc152e84f40779/specs/glyph-protocol.md) | Rio のスナップショットは再接続用で、画像や処理途中の制御列は含まない。bcon でプロセスや画像を復元する仕組みまで必要かは別途検討が必要。アプリがグリフを登録する拡張も、対応アプリと確認できる用途が見つかるまで保留した。 |

## 検証結果

- `cargo test --locked -- --test-threads=4` で単体542件、CLI 2件が成功した。既定で除外される20件は未実行。QEMU 自動化用の Python テスト49件が成功した。
- QEMU の通常構成で61件、virgl で `split-drag`、`row-damage`、`kitty`、`sixel`、`ime-search`、`word-search`、`paste-confirm` の7件が成功した。
- 変更前と比較した入力、分割、IME、文字、画像の18画面は RGB 全画素が一致した。新しいベル表示は別にタブの下線色を検査した。
- リリース版で問い合わせ15種類がすべて応答し、それぞれ再描画は0フレームだった。物理ディスプレイ上の遅延や消費電力は測定していない。
