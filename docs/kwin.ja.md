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

## 初回の確認範囲

Rust は単体494件と統合1件が成功し、20件は既定の除外対象。Python は49件、QEMU は通常60件、VirGL は `split-drag`、`row-damage`、`kitty` が成功した。さらにリリースビルドで `console-recovery routing` と `console-recovery tabs` を実行し、ポインターの消去と再表示、タブの選択表示を等倍の画像でも確認した。物理ディスプレイの遅延や実機 GPU での性能は未計測。

## 再調査で確認した入力の境界

初回の変更後の `050e230` から、操作中に入力先が変わる場面と、リストの端での動作を調べた。

### URL 一覧と通知パネル

KWin の [TabBox](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/tabbox/tabbox.cpp#L624-L683) は切り替え中のマウス移動を背後のアプリから隔離し、スクロールを自身の移動に使う。[ポップアップの外側を押した場合](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/popup_input_filter.cpp#L58-L78) も閉じる操作をアプリに送らない。

bcon の URL 一覧はボタン押下を消費していたが、マウス移動とホイールが背後のアプリに届いた。DEC 1003 と 1006 を有効にした QEMU の `url-copy` で、貼り付けた2本の URL の間にマウス報告が2件混ざった。修正後は一覧を開くと進行中のドラッグとジェスチャーを終了し、一覧でポインター入力を受け取る。10件のうち1件目の OSC 8 リンクをコピーし、一覧を開き直し、ホイールで2ページ目に進んで右キーを押しても一覧を維持し、10件目をコピーできる。アプリには2本の URL だけが届く。

[方向反転時の端数処理](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/input.cpp#L994-L1014) をタブバー、通知、URL 一覧に適用した。例えば +0.75 刻みの後に −0.5 を2回受けると、逆方向に1つ進む。端末履歴やアプリのマウス入力は移動量の合計を保つ。通知の上下キーやページ移動と URL 一覧のページ移動は、端で表示が変わらないときに移動処理から再描画を要求しない。

### タブ移動とタッチパッド

- [TabBox の自動リピート](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/tabbox/tabbox.cpp#L1051-L1062) と同様、次と前のタブへのキーを押し続けると端で止まり、押し直すと循環する。通常のスワイプと単押しの循環は維持した。QEMU の `tabs` は最終タブの1つ手前から Ctrl+PageDown を 500 ms 押すと、変更前は最終タブを通過した。変更後は両方向で停止と押し直しを PTY ごとに検証する。
- [スワイプ軸の判定](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/gestures.cpp#L154-L192) を参考に、3本指の累積移動がどちらかの軸で5に達するまで初動の判定を待つ。最初に縦と判定したら、途中で横に曲がってもタブを切り替えない。最初が横でも終了時に横方向の移動量が50を超え、かつ縦より大きいことを引き続き要求する。uinput で縦に動かしてから長く横に動かすと、変更前は別のタブに入力が届いた。

### ポインターの形と入力先

KWin は [ドラッグ中や操作を横取りする UI の形状](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/pointer_input.cpp#L1297-L1341) を通常のアプリより優先する。bcon は従来、真下のペインの OSC 22 指定をそのまま使った。通知と URL 一覧では bcon の既定形状に戻し、ドラッグ中は元のペインの形状を使う。ボタンを離したときにポインターが静止していても、その位置のペインの形状に更新する。ズーム中のタブバーもペインの外として扱う。

### 追加変更を見送った箇所

- [カーソルプレーンの個別更新](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/compositor.cpp#L646-L697) は bcon も通常の移動でメイン画面の描画を待たない。可変リフレッシュレートに合わせた提出時刻の調整は物理出力での計測を要する。
- [入力フォーカス変更時の未確定文字](https://github.com/KDE/kwin/blob/30b050e9625cbf073f8d97549da6cf32350ed5ac/src/inputmethod.cpp#L341-L358) について、bcon はペインと検索セッションごとに入力コンテキストを分け、遅れた応答を元の宛先に配送する。切り替え時に一律破棄すると元のペインでの変換が失われるため維持した。

### 再調査の検証結果

Rust の単体498件と統合1件、Python 49件、QEMU 60件が成功した。各変更の確認には VirGL の `url-copy`、`events`、`wheel` と、リリースビルドの `console-recovery tabs`、`pointer`、`routing` も使った。OSC 22 で I ビームを指定し、ポインターを動かさず通知を開閉すると、等倍の画像で I ビーム、十字、I ビームの順に変化した。十字のペインから I ビームのペインへドラッグすると、解放時にだけ I ビームに変わった。実機タッチパッドでの操作感と物理表示の遅延は未評価。
