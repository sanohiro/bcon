# KWin と bcon の入力、フォーカス、描画

2026-12-20 に bcon `218d17b` と [KWin 30b050e](https://github.com/KDE/kwin/tree/30b050e9625cbf073f8d97549da6cf32350ed5ac) を比較した。KWin のウィンドウに相当する操作を bcon のタブとペインに置き換え、実際の入力先と画面の両方を調べた。

## キーを押したときのポインターとリピート

- KWin の [Hide Cursor](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/plugins/hidecursor/hidecursor.cpp#L61-L101) は通常の文字キーと機能キーを区別する。bcon は `mouse.hide_when_typing = true` のとき、左矢印、F1、Ctrl+L、Alt+X の操作でポインターが消えていた。XKB の文字列に制御文字以外が含まれる初回押下を対象にし、Ctrl、Alt、Super、ドラッグ中は除外した。Shift 付きの文字は対象に含めた。アプリが実際に文字を挿入したかは判定しない。
- KWin の [KeyboardRepeat](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/keyboard_repeat.cpp#L42-L60) はリピートレートがゼロならタイマーを開始しない。bcon の `keyboard.repeat_rate` はミリ秒単位の間隔で、従来は 0 を 1 ms に切り上げていた。QEMU の `routing` で開始遅延 150 ms、間隔 0、押下時間 500 ms とすると、変更前の一例で PTY に b が311文字届いた。0 ならタイマーを開始しないようにして1文字になった。既定の間隔は 30 ms のまま。
- [複数デバイスのキーとボタン](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/backends/libinput/connection.cpp#L295-L363) は seat 全体で最初の押下と最後の解放を通知する。bcon の `seat_transition` も同じ条件を使う。[ホイールの V120](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/backends/libinput/events.cpp#L191-L218) と指のスクロールは bcon も区別し、指の停止時には軸ごとに端数を消す。

## タブを閉じた後の入力先

KWin の [FocusChain](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/focuschain.cpp#L252-L284) は使用順の末尾からフォーカス可能な候補を探す。bcon では各タブを離れた順番を記録し、選択中のタブを閉じたときだけ、残ったタブで最も新しいものを選ぶ。別のタブのシェルが終了した場合は現在の入力先を保つ。手動でのタブ閉じ、最後のペインを閉じた場合、子プロセス終了時の回収は同じ処理を通る。

QEMU の `tabs` では8枚開き、7番から1番に移って1番を閉じる。以前は元の2番に次のキーが届いた。変更後は元の7番に届き、タブバーでは左に1つ詰まった6番の下線が点灯する。明示的に直前のタブを呼ぶ `toggle_last_tab` はそのタブが消えたら何もしない。履歴をさかのぼって別の PTY に送ることはない。

## 描画で維持した判断

| KWin の処理 | bcon での判断 |
|---|---|
| [DamageJournal](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/utils/damagejournal.h#L40-L86) | バッファの経過フレーム数が不明、履歴外、交換失敗の場合に差分を信用しない。bcon も `BlitHistory` とソフトウェアカーソルの履歴を成功時に引き継ぐ。履歴不足で全面転送が頻発する根拠がなく、長さは据え置いた。 |
| [重なりの除外](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/scene/workspacescene.cpp#L786-L821) | 不透明と分かる領域なら下層を省ける。端末では半透明の Kitty 画像やセルを越える字形がある。矩形だけで下層の文字を消さず、既存の画面外除外と行単位の更新を維持する。 |
| [テクスチャの更新](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/opengl/gltexture.cpp#L186-L225) | bcon の画像レンダラーも部分転送を行う。行間隔を指定できない場合に幅の異なる矩形をそのまま渡さない条件を残す。 |
| [頂点バッファの再利用](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/opengl/glvertexbuffer.cpp#L282-L316) | 永続マッピングは使用中の領域を上書きしないための同期が必要になる。現在の STREAM_DRAW から変えるには、対象 GPU で転送待ちの発生と同期コストを測る必要がある。 |
| [描画時間の推定](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/core/renderjournal.cpp#L25-L47) と [表示時刻の予測](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/core/renderloop.cpp#L36-L125) | KWin は時間加重平均に遅いフレームの余裕を加える。静止状態からの最初のキーに待ち時間を足す可能性があるので、実画面での入力から表示までの測定を先に行う。 |
| [DRM コミットの統合](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/backends/drm/drm_commit_thread.cpp#L186-L305) | 独立した更新や準備済みのバッファが前提になる。[以前の検証](performance.md) では仮想出力にオーバーレイプレーンがなかった。提示待ちのキューは増やさない。 |
| [入力パネルの配置](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/inputpanelv1window.cpp#L131-L166) | bcon では [Cage 調査時の修正](cage.ja.md) でタブバーや検索欄を除いた領域に候補を収めている。 |

## 確認範囲

Rust は単体494件と統合1件が成功し、20件は既定の除外対象。Python は49件、QEMU は通常60件、VirGL は `split-drag`、`row-damage`、`kitty` が成功した。さらにリリースビルドで `console-recovery routing` と `console-recovery tabs` を実行し、ポインターの消去と再表示、タブの選択表示を等倍の画像でも確認した。物理ディスプレイの遅延や実機 GPU での性能は未計測。
