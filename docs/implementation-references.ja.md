# bcon の実装を調べるときの参考資料

[改善計画と試験条件](console-plan.ja.md)・[開発チェックリスト](roadmap.ja.md)・[自動試験ガイド](../tests/automation/README.md)

2026-12-17、bcon `983c19e` を基準に整理。番号は改善計画と共通。今後も症状から参照先を探せるよう、読む関数と bcon に適用できる範囲を記す。リンク先の main/master は変わるので、実験を採用するときは確認した版・コミットと実測結果を追記する。ディストリビューションのパッチがある場合はゲストの版も記録する。

[Windows Terminal の実装調査と採用候補](windows-terminal.ja.md) では、文字・GPU・履歴・設定の比較、[VT と入力](windows-terminal-vt.ja.md)、[bcon での再現実験](windows-terminal-probes.ja.md) を扱う。

[Alacritty の実装調査と採用候補](alacritty.ja.md) では、描画と PTY、[VT と入力の差分](alacritty-vt.ja.md)、[45 件の再生・xterm との照合・検索計測の手順](alacritty-probes.ja.md)をまとめた。

[6 端末のソース再調査と bcon の変更](terminal-review.ja.md) では Windows Terminal、Alacritty、Ghostty、Kitty、foot、Tabby を順に確認し、画像・全角文字の編集、同期描画、貼り付けの修正を記録した。

[WezTerm、iTerm2、VTE の追加調査](terminal-review-extra.ja.md) には絵文字の幅変更、履歴の目印、水平タブ、文字の反復に関する確認と変更を記録した。

[gamescope の実装調査](gamescope.ja.md) は画像の補間、絵文字の透明度、マウス修飾キー、KMS の表示間隔と走査周波数を扱う。

[river と river-classic の実装調査](river.ja.md) はキーの長押し、絶対座標と相対移動の切り替え、ペイン操作時の再描画を扱う。

[wlroots の実装調査](wlroots.ja.md) は表示済みバッファの差分、部分転送と透過判定、virgl の画面検査を扱う。

## コンソールで問題が起きたときの切り分け

| 症状 | 最初に見るもの | 次に読む箇所 |
|---|---|---|
| 復帰すると画面だけ黒い | 前面 VT、libseat 通知、BOOTTIME と MONOTONIC の差、suspend_stats、入力前の画面 | [スリープ復帰の検証と参照先](tty-reliability.ja.md) |
| 電源操作が追加認証を要求する | 操作したシェル自身の TTY、Seat、VTNr、Active、同一 UID の別セッション | 下記の login → PAM → logind → polkit |
| 操作中に端末が終了する | journal の `is idle, stopping`、TTY と PTY の atime、`IdleHint` | 01・02 のセッション単位 |
| 電源操作が許可された後に終了が遅い | 停止ジョブ、対象 unit・scope、残ったプロセスと終了時刻 | `src/main.rs` の終了経路と `src/terminal/pty.rs` の reaper。認証とは別の調査 |
| VT から戻ると入力が違う | 実入力・XKB・キーボード LED、最初の入力の時刻 | 03 の kmscon と libinput。logind の Active とデバイス再取得完了を別に観測 |
| ペインを移動してもアプリが気づかない | DECSET 1004 の購読と PTY 受信順 | 07 の xterm と tmux |
| 幅変更により文字や選択が変わる | 自動折り返し、全角用余白、履歴の最古行、表示位置 | 08・09 の VTE、Windows Terminal と Ghostty |

### 01・02　ログイン、アイドル、権限

順番に追うと、どの層で情報が欠けたかを判断できる。

1. **コンソールの割り当て**　[systemd v257 の getty@.service](https://github.com/systemd/systemd/blob/v257/units/getty%40.service.in) と [bcon@.service](../bcon@.service) の `TTYPath`、標準入力、端末リセットと再起動を比較。bcon の親が持つ tty2 と、子が制御端末にしている pts/N は異なる。
2. **ログイン**　[util-linux v2.41 の login.c](https://github.com/util-linux/util-linux/blob/v2.41/login-utils/login.c) で `PAM_TTY`、`pam_open_session`、子シェルの起動、`pam_close_session`、環境の初期化を追う。[kmscon の pty.c](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/misc/pty.c) の `exec_child` が座席と VT 番号を渡す例。bcon では [PR #74](https://github.com/sanohiro/bcon/pull/74) で検証済みの主ログインに限定した。
3. **PAM → logind**　[pam_systemd.c](https://github.com/systemd/systemd/blob/v257/src/login/pam_systemd.c) の `getenv_harder`、`XDG_SEAT`、`XDG_VTNR` と [logind-dbus.c](https://github.com/systemd/systemd/blob/v257/src/login/logind-dbus.c) の `tty_is_vc`、`Already occupied by a session` を読む。通常の利用者セッションを同一 VT に二重に割り当てる設計は避ける。アプリ内の環境変数だけで成功を判定しない。
4. **アイドル**　[logind-session.c](https://github.com/systemd/systemd/blob/v257/src/login/logind-session.c) の `session_get_idle_hint`、`session_set_idle_hint`、`session_dispatch_stop_on_idle` を一緒に読む。[Linux 6.12 tty_io.c](https://github.com/torvalds/linux/blob/v6.12/drivers/tty/tty_io.c) の `tty_update_time` はアクセス時刻の更新単位を調べる箇所。各キーで時刻が変わるとは限らない。[Debian の logind.conf](https://manpages.debian.org/trixie/systemd/logind.conf.5.en.html) ではマシン全体の `IdleAction` とセッション単位の `StopIdleSessionSec` を区別する。
5. **活動通知の選択**　[swayidle の idlehint](https://github.com/swaywm/swayidle/blob/master/swayidle.1.scd) はイベントを基準にする考え方が参考になる。[login1 の D-Bus API](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html) と実際の版のソースでセッション種別と controller の制約を確認する。TTY の試作では [futimens の所要権限とタイムスタンプ](https://man7.org/linux/man-pages/man2/utimensat.2.html) も確認。システムポリシーと自然な放置時の動作を保持する。
6. **認可**　[polkit 126 の systemd バックエンド](https://github.com/polkit-org/polkit/blob/126/src/polkitbackend/polkitbackendsessionmonitor-systemd.c#L426-L459) は UID 全体の active 状態も見る。同一 UID の SSH が残ると判定が変わり得る。別ユーザー、管理用 SSH の有無、ディストリビューションの既定ポリシーを揃えて比較する。

観測例。対象のログインシェル内から実行する。SSH から `self` を調べると別のセッションを見ることになる。管理側からはセッション ID を指定する。

```sh
tty
loginctl list-sessions
loginctl show-session self -p Type -p Class -p Seat -p VTNr -p TTY -p Active -p Remote -p State -p IdleHint -p IdleSinceHintMonotonic
loginctl show-seat seat0 -p ActiveSession
stat -c '%n %X %Y' /dev/tty2 "$(tty)"
busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager CanPowerOff
```

`/dev/tty2` は選んだ実際の VT に合わせる。`CanPowerOff` は問い合わせ。実際の電源断、セッション停止の試験は専用 VM に限る。C API で情報が必要なら [sd_session_get_tty / sd_session_get_vt](https://man7.org/linux/man-pages/man3/sd_session_get_seat.3.html) の失敗条件と bcon 本体・子の所属の差を確認する。

### 03〜05　入力機器、ログイン案内、PTY

| 読むもの | 注目する箇所 | 適用時の注意 |
|---|---|---|
| [kmscon input_uxkb.c](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/input/input_uxkb.c)・[XKB state](https://xkbcommon.org/doc/current/group__state.html) | `uxkb_dev_update_keyboard_leds` と `xkb_state_led_name_is_active` | 入力後の状態を使う。bcon は [libinput_device_led_update](https://wayland.freedesktop.org/libinput/doc/latest/api/group__device.html) と Rust の `Device::led_update` を優先 |
| [agetty.c](https://github.com/util-linux/util-linux/blob/v2.41/term-utils/agetty.c)・[agetty(8)](https://man7.org/linux/man-pages/man8/agetty.8.html) | `Caps Lock on`、`issuedir_read`、issue ファイルの優先順位と展開 | VT の状態を読む agetty と、XKB を持つ bcon の違い。利用者が見るログイン画面ごとに確認 |
| [openpty(3)](https://man7.org/linux/man-pages/man3/openpty.3.html)・[TIOCGWINSZ / TIOCSWINSZ](https://man7.org/linux/man-pages/man2/TIOCSWINSZ.2const.html) | 初期 `winp`、サイズ変更、SIGWINCH | 行列とピクセルを別に比較。カーネル側がピクセルを使わなくても画像アプリは参照し得る |

### 06〜09　入力の宛先、選択、履歴

| 対象 | 参照先と読み方 |
|---|---|
| 06 検索 | [Alacritty event.rs](https://github.com/alacritty/alacritty/blob/master/alacritty/src/event.rs) の `fn paste` と IME commit の分岐。通常入力・検索・貼り付けの送り先を一緒に確認する |
| 06 遅延した IME 応答 | [Fcitx5 の D-Bus frontend](https://github.com/fcitx/fcitx5/blob/master/src/frontend/dbusfrontend/dbusfrontend.cpp) の `ProcessKeyEvent`、`CommitString`、`ForwardKey`。どの応答が入力コンテキスト単位かを見て [bcon の IME](../src/input/ime.rs) と比較する |
| 07 フォーカス | [xterm 制御シーケンス](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) の 1004 と [tmux window.c](https://github.com/tmux/tmux/blob/master/window.c#L678-L739) の `window_pane_update_focus`。購読とフォーカス遷移の両方を検査する |
| 08 単語・選択 | [GNOME VTE](https://github.com/GNOME/vte/blob/master/src/vte.cc) の `is_word_char`、`soft_wrapped` と [Alacritty](https://github.com/alacritty/alacritty/blob/master/alacritty_terminal/src/term/mod.rs) の `bounds_to_string`、[検索](https://github.com/alacritty/alacritty/blob/master/alacritty_terminal/src/term/search.rs)。全角文字の余白、明示改行、選択端の扱いに注目 |
| 09 閲覧位置 | [Windows Terminal TextBuffer](https://github.com/microsoft/terminal/blob/main/src/buffer/out/textBuffer.cpp) の `visibleViewportTop` と `mutableViewportTop`、[Ghostty PageList](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/PageList.zig) の `trackPin`。bcon の圧縮履歴を保ち、位置を追跡する考え方だけを取り入れる |

### 10〜12　既存機能の小さな拡張

- [WezTerm のクローズ確認](https://wezterm.org/config/lua/config/skip_close_confirmation_for_processes_named.html) はプロセスを調べる例。bcon では login 親、前景ジョブ、タブ内の全ペインを考慮する。プロセス名から未保存状態は判定できない。
- [kitty のシェル連携](https://sw.kovidgoyal.net/kitty/shell-integration/) は `mouse_select_command_output` と OSC 133 の C/D を読む。bcon は [既存のパーサー](../src/terminal/parser.rs) と `previous_prompt` / `next_prompt` を維持し、出力の範囲選択を独立して評価する。
- [WezTerm の OSC 7](https://wezterm.org/shell-integration.html) はローカルとリモートのホスト情報を区別する手掛かり。プログラムの出力はディレクトリへ移動する権限の証明にはならない。

## さらに調べるときの入口

| 関心 | 最初に読む記録 | 次に確認すること |
|---|---|---|
| 起動・シェルの応答 | [過去の計測と試作](performance.md) | 最初の有用なフレーム、PTY の初期寸法、最初のキーまで。高速化で初期化順が変わる条件を含める |
| DRM・電源復帰 | [モニター切り替え](display-selection.ja.md)・[DRM の比較](performance.md#drm-scheduling-and-plane-experiments) | Weston のバッファ管理、KWin の commit、Mutter のフレーム時刻。VT 再取得・ホットプラグ・低 VRAM の復旧を同時に試験 |
| 日本語・文字表示 | [文字品質の比較](text-rendering.md) | 検索欄、候補、選択、狭いペインでも実寸画像を比較。以前の見送り理由を確認する |
| 画像と長時間の運転 | [Kitty 対応状況](kitty-graphics-status.ja.md)・[既存の計画](roadmap.ja.md) | 画像の所有者、繰り返しログイン、メモリ・FD、mpv と入力同時負荷。通常版と実験版を分ける |

資料を追加するときは、症状、対象バージョン、一次資料の関数、bcon の対応箇所、比較条件、採否と理由を残す。プロジェクト名だけの一覧にせず、別の環境で同じ判断を再検証できる形にする。

## コンソールの追加調査

2026-12-17 に下記の版を確認した。[再現条件と採否](tty-reliability.ja.md#ログインと入力の追加検証) と、今後も使う試験条件を分けて記録する。

### 1. greetd とログインの寿命

- [context.rs](https://github.com/kennylevinsen/greetd/blob/9cba565136c05c553374ca1466a17e0886107386/greetd/src/context.rs#L302-L420) は現在の子と開始待ちのセッションを分け、終了を確認して次を起動する。worker は認証、アカウント確認、資格情報の設定、PAM セッション開始を経て子を待ち、セッションを閉じて資格情報を破棄する。複数の独立した login を同じ seat に登録する仕組みではない。
- [server.rs](https://github.com/kennylevinsen/greetd/blob/9cba565136c05c553374ca1466a17e0886107386/greetd/src/server.rs) と [session/worker.rs](https://github.com/kennylevinsen/greetd/blob/9cba565136c05c553374ca1466a17e0886107386/greetd/src/session/worker.rs) で、認証の取消、端末選択、PAM を開く時点、子の終了を待つ位置を読む。[greetd の設定](https://man.archlinux.org/man/greetd.5.en)で起動時の一回限りのセッションと再ログイン待ちを区別する。
- bcon は端末を維持し、主ログインの PTY を作り直す。ログイン前の Ctrl+D、認証失敗、認証途中の VT 切り替え、サービス停止、プロセス異常終了、別ユーザーの再ログインを並べ、前の PTY・seat・入力・IME が残らないことを確認する。
- 分割先が独立した PAM セッションになる問題は、ログインを所有するプロセスと各シェルの親子関係を図にする。認証セッションを共有する案は PAM の開始・終了、監査、制限、最後のシェル終了を同時に検証できるまで採用しない。照合先は [util-linux login](https://github.com/util-linux/util-linux/blob/v2.41/login-utils/login.c)、[kmscon PTY](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/misc/pty.c)、[logind](https://github.com/systemd/systemd/blob/v257/src/login/logind-session.c)。

### 2. kbd とカーネル VT

- [kbd_mode.c](https://github.com/legionus/kbd/blob/0e9573ac68a5742fd9c6892c6e536e86b71f0aa2/src/kbd_mode.c)、[setleds.c](https://github.com/legionus/kbd/blob/0e9573ac68a5742fd9c6892c6e536e86b71f0aa2/src/setleds.c)、[loadkeys.c](https://github.com/legionus/kbd/blob/0e9573ac68a5742fd9c6892c6e536e86b71f0aa2/src/loadkeys.c)、[openvt.c](https://github.com/legionus/kbd/blob/0e9573ac68a5742fd9c6892c6e536e86b71f0aa2/src/openvt.c) を [Linux keyboard.c](https://github.com/torvalds/linux/blob/v6.12/drivers/tty/vt/keyboard.c) と [vt_ioctl.c](https://github.com/torvalds/linux/blob/v6.12/drivers/tty/vt/vt_ioctl.c) に対応付ける。
- kbd_mode のモード変更と setleds のロック操作を別々に扱う。setleds が扱う KDGKBLED の下位3ビットは現在値、上位側は既定値。openvt の VT 確保と loadkeys のキーマップ書き換えは既存の番号付き VT を使う bcon には不要。
- 画面モード、キーボードモード、VT 制御、LED の実表示と論理ロックを個別に記録する。通常終了、SIGKILL、別 VT での停止、起動失敗、USB 再接続で元の状態と比較する。カーネル配列の KEYMAP と XKB の名前を機械的に同一視しない。US・JIS・DE の記号、AltGr、ロック状態をログイン前後と代替入力中に実測する。
- カーネルのキーマップや他 VT の設定を変更する必要性はない。試験は使い捨て VM に限定する。

### 3. Weston の入力処理

- [libinput-seat.c](https://github.com/wayland-mirror/weston/blob/0b53c51c68a12d0224fb4c03b93a4736acfa89a2/libweston/libinput-seat.c) のデバイス数と再開処理、[libinput-device.c](https://github.com/wayland-mirror/weston/blob/0b53c51c68a12d0224fb4c03b93a4736acfa89a2/libweston/libinput-device.c) の座席単位のキー集約、[input.c](https://github.com/wayland-mirror/weston/blob/0b53c51c68a12d0224fb4c03b93a4736acfa89a2/libweston/input.c) のフォーカス・ボタン・タッチ取消を追う。
- [libinput の初期化](https://wayland.freedesktop.org/libinput/doc/latest/api/group__base.html)、[座席内の押下数](https://wayland.freedesktop.org/libinput/doc/latest/api/group__event__keyboard.html)、[udev の座席割り当て](https://wayland.freedesktop.org/libinput/doc/latest/device-configuration-via-udev.html)、[XKB リピート](https://xkbcommon.org/doc/current/group__components.html)、[Compose](https://xkbcommon.org/doc/current/group__compose.html) も照合する。
- Weston はキーとボタンの両方で seat 内の押下数を確認する。bcon でも同じボタンの最初の押下と最後の解放だけを扱う。Wayland のフォーカス喪失と違い PTY では解放を待つプログラムに明示的に通知する必要がある。
- 2台で同じキーを押して片方だけ離す、押している側を抜く、マウスのドラッグ中に抜く、タッチ操作中にスリープする、libseat の無効化と再開が連続する場合を検証する。押下・解放の対、リピート停止、PTY への入力回数、VT 復帰直後の1文字目を記録する。別 seat の GPU とキーボードにアクセスしないことも物理2席で確認する。

### ポインターの操作が途中で終わる場合

- [Weston の input.c](https://github.com/wayland-mirror/weston/blob/main/libweston/input.c) の pointer_cancel_grab、[Sway の cursor.c](https://github.com/swaywm/sway/blob/master/sway/input/cursor.c) の操作の委譲を参照。bcon では元の PTY にのみ解放を送る。別のマウスが同じボタンを押している場合は seat の最後の解放まで待つ。
- [KWin の input.cpp](https://github.com/KDE/kwin/blob/master/src/input.cpp)、[Mutter の meta-seat-impl.c](https://github.com/GNOME/mutter/blob/main/src/backends/native/meta-seat-impl.c)、[libinput のジェスチャー](https://wayland.freedesktop.org/libinput/doc/latest/gestures.html) で完了と取消の区別を確認。デバイス切断時には取消フラグだけでは判別できない場合がある。[Linux の input_dev_release_keys](https://github.com/torvalds/linux/blob/v6.12/drivers/input/input.c) と [SYN_DROPPED の仕様](https://docs.kernel.org/input/event-codes.html) をあわせて確認する。evdev の再同期は libinput に任せる。
- [foot の input.c のミラー](https://github.com/DanteAlighierin/foot/blob/master/input.c) の axis_stop を参考に、指を離した軸だけ端数を破棄する。ホイールには指の停止規則を適用しない。
- [kitty の multi_click_count](https://github.com/kovidgoyal/kitty/blob/master/kitty/mouse.c) はウィンドウごとの位置・時間を確認し、[Ghostty の Surface](https://github.com/ghostty-org/ghostty/blob/main/src/Surface.zig) は選択操作を画面ごとに管理する。bcon は従来の同一セル判定を保ち、入力時刻とデバイスを照合し、フォーカス変更で履歴を消す。

## Kitty Graphics の自動判定

2026-12-17 に各アプリのソースを確認。実行確認したバージョンとソースへのリンクは
[アプリ別一覧](kitty-apps.md)、表示枚数と空白時間は [Yazi の実測](performance.md#yazi-previews-and-kitty-placement) を参照。

| 判定方法 | 代表例 | bcon での方針 |
| --- | --- | --- |
| Kitty の問い合わせ | kitten icat、Viu、ratatui-image、Überzug++ | 画像 ID を含む応答を DA1 より先に返す。直接転送と共有メモリの可否は個別に返す |
| 端末名と対応機能の優先順 | Yazi、timg、Chafa | bcon の名前を維持し、上流に対応を提案する。timg と Chafa には出力形式の指定もある |
| プロセス名や端末名の一覧 | Fastfetch、snacks.nvim | Fastfetch はローカル PNG に `--kitty-direct`。snacks.nvim は image の force 指定で PNG 表示を確認 |
| 出力先や設定で選択 | mpv、ranger、image.nvim | mpv は `--vo=kitty`、ranger 4bd20bb は画像プレビューを有効にして `preview_images_method kitty`。image.nvim は既定で Kitty |

[kitten icat の問い合わせ](https://github.com/kovidgoyal/kitty/blob/1676cad/kittens/icat/detect.go) は、1×1 の RGB 画像で一時ファイルと共有メモリの名前の長さを `S` に設定する。
bcon はこの形式の問い合わせで実体がちょうど 3 バイトあることを確認する。転送時の範囲検査とアクセス制御は変更しない。
`kitten icat --detect-support` は KVM で `memory` を返した。ローカル PNG の表示にはファイル転送が使われた。

textual-image 0.14.4 は `a` を省略して画像を送り、後から `a=p,U=1` で配置する。
[仕様の既定値](https://sw.kovidgoyal.net/kitty/graphics-protocol/#control-data-reference) を `t` として扱うことで余分な帯が消え、320×180 の画像が一度だけ表示された。
再検証には `tests/automation/qemu/test --only kitty kitty-shm fetch-kitty` と `tests/automation/qemu/test console-media` を使う。実アプリの画面確認は別途行う。

### terminal-code 0.4.7 の検証

Debian 13 x86_64 の QEMU/KVM で [terminal-code](https://github.com/zenbu-labs/terminal-code/blob/v0.4.7/src/launch.ts) と code-server 4.132.0 を検証。配布版の起動処理では X サーバーが必要だった。同梱の Pixel 0.3.4 の `dist/bin.js` に合わせて、描画プロセスに `--ozone-platform=headless` と `--screen-info={8192x8192}` を渡すと、インストール内容を変更せずに X11・Wayland なしで動作した。[起動と終了の手順](kitty-apps.ja.md#terminal-code)

- 1260×700 の RGBA 画像は 3,528,000 バイトだが、共有メモリは 4,194,304 バイトで `S` の指定なし。使用する範囲だけを読み、確保容量が画像サイズを上回っていても表示できるようにした。
- [Kitty キーボード](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) のフラグ 27 で文字情報が欠けると、Enter と Ctrl+S が届いても英字が挿入されない。修正後は実際にキーを送り、保存したファイルの先頭行が `# bcon tty` であることを確認した。
- Ctrl+Q と Enter で終了後の共有メモリは 0 件。別プロセスからの強制終了試験では、最後に bcon が受け取った番号より後の未送信バッファが 10 個残った。端末から未受信の名前を推測して削除しない。

[アプリ別ガイド](kitty-apps.ja.md)に通常の alias と [Yazi の実験用起動方法](kitty-apps.ja.md#yazi) をまとめた。

上流への提案では、Yazi の XTVERSION 応答で `bcon ` を識別し、Kitty の直接転送プローブが成功し、
マルチプレクサを経由しない場合に Unicode 版を優先する。旧版はセル数省略時に画像が縮むため、
修正を含む最初のリリースを確認して対象を絞る。失敗時には従来の Sixel 経路を残す。
