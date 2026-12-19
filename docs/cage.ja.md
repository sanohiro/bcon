# Cage と bcon の表示領域と入力機器

2026-12-20 に bcon `0ca4a3e` と [Cage e6aa30e](https://github.com/cage-kiosk/cage/tree/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff) を比較した。Cage はアプリを最大化する Wayland コンポジッタで、子ウィンドウや一時的なポップアップを表示できる。bcon ではタブバー、検索、入力候補を同じ出力上に描くため、各要素が使える矩形と入力の扱いを調べた。

## タブバーに隠れた検索欄

[view.c の配置判断](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/view.c#L58-L115) と [xdg_shell.c のポップアップ座標変換](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/xdg_shell.c#L89-L114) を参照した。

1024×768、セル高20 pxでタブを2枚開いた。従来は検索欄の上端が740 px、タブバーの上端が742 pxで、後から描かれるタブバーが検索欄の28 pxのうち26 pxを覆った。`Ctrl+Shift+F` の後に `abc` と打っても文字が見えず、QEMU の `ime-search` に追加した画像検査が失敗した。

表示モード変更後の論理画面からタブバーの高さを引き、検索欄、未確定文字、コピー状態、通知パネルの下端に使う。通知の描画、クリック判定、Page Up / Page Down が同じ表示行数を使う。トースト、進捗表示、絵文字も同じ座標を基準にし、検索中とコピー中はさらに状態欄の高さを空ける。

## 変換候補の一部しか収まらない場合

Cage は [初回表示と再配置](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/xdg_shell.c#L343-L359) でポップアップの範囲を調整する。bcon では入力行の上下に何件の候補を表示できるか計算する。

- 全件が下に入れば従来どおり下に出す。入らなければ上下で広い側を使う。
- 収まる行だけを描き、Fcitx の候補番号と選択位置は保つ。1行分しかない場合はページ矢印より候補を優先する。上下とも1行に足りなければ入力行を残し、一覧は描かない。
- 横幅は画面幅を上限にし、長い本文は書記素の途中で切らない。

`ime-bottom` では最大フォントで「にほんご」を変換し、2番目から9番目へ選択を進めた。従来は9番目のハイライトが検索欄と重なり、画面下端で切れた。修正後は4〜9番と検索欄の両方が見える。通常サイズの入力、検索、国旗、絵文字、分割時の変換など10枚は変更前と RGB 全画素が一致した。

## 最後のポインティングデバイスを外す

[Cage の入力機器管理](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/seat.c#L115-L137) と [接続、取り外し](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/seat.c#L194-L227) を参照した。

libinput でポインター機能を持つ機器を数える。同じイベント処理で取り外しと接続があれば最終状態を使う。最後の機器が外れればポインターを隠し、再接続時には動かす前に再表示する。機器が残っている間はキーボード入力による非表示を保つ。

`console-recovery routing` は使い捨てのゲストで PS/2 マウスを外した後も USB タブレットのポインターが見えることを確認する。次にタブレットを外し、ポインターが消えることと再接続で戻ることを調べる。修正前はゲストでマウスが0台になってもポインターが残った。

## 変更を見送った処理

- [フレーム処理](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/output.c#L135-L164) は wlroots のシーン描画とクライアントへの完了通知が中心。bcon の文字アトラス、画像転送、端末のエスケープシーケンス処理に移せる独自実装は見つからなかった。
- [出力モードの選択](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/output.c#L280-L315) と [出力設定の試行と反映](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/output.c#L337-L397) を比較した。bcon は現在の構成や保存したプロファイルを考慮し、失敗した場合は別の候補を試せる。新しい出力が現れたら常にそちらを優先する動作は採用しなかった。
- [起動と終了](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/cage.c#L157-L217) では主アプリの終了コードを返せる。複数のシェルやログインを扱う bcon では主アプリを固定できない。子のシグナルマスク初期化と終了回収は PTY 側にある。
- [フォーカス処理](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/seat.c#L942-L990) と [アイドル抑止](https://github.com/cage-kiosk/cage/blob/e6aa30e92b0a64e03b232edbc25c99fb2b86c6ff/idle_inhibit_v1.c#L24-L36) を確認した。フォーカス移動に伴う合成マウス入力や、非表示タブを含む全アプリからの一律のスリープ抑止は追加しなかった。

## 検証範囲

通常の QEMU 60件、virgl の `ime-bottom`、`ime-search`、`mouse`、`row-damage` が通った。`console-recovery routing` の機器取り外しと再接続はソフトウェアカーソルで確認した。`console-recovery cursor` ではハードウェアカーソルの更新失敗からソフトウェア表示への復帰を確認した。物理機器での抜き差しと実機の GPU 性能は未測定。
