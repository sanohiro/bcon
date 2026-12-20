# TTY としての信頼性とスリープ復帰

## 誰が何を保証するか

| 観点 | 参考実装 | bcon の扱い |
|---|---|---|
| 起動と復旧 | [systemd getty@](https://github.com/systemd/systemd/blob/v257/units/getty%40.service.in) | 同じ VT の getty と autovt と競合させ、getty-pre の後、getty.target の前に起動する。rescue.service に端末を譲る。停止時の TTYReset、TTYVHangup、TTYVTDisallocate を維持する。 |
| ログイン前の表示 | [agetty](https://github.com/util-linux/util-linux/blob/v2.41/term-utils/agetty.c) | 各ログインで /etc、/run、/usr/lib の順に issue と issue.d を読み直す。/etc/issue.d は本体を読めた場合のみ。通常ファイル、root 所有、グループとその他に書き込み不可、各ディレクトリ最大128断片、入力合計64 KiB。従来の /etc/issue 以外の制御文字を改行・タブ等に制限する。シリアルの通信速度設定や全書式の互換性は対象外。 |
| 認証と終了 | [login](https://github.com/util-linux/util-linux/blob/v2.41/login-utils/login.c)・[pam_systemd](https://github.com/systemd/systemd/blob/v257/src/login/pam_systemd.c) | サービスの主ログインだけに検証済みの VT と seat0 を渡す。PAM の開閉は login が担当する。最後のペインやタブを閉じても同じ親で新しい PTY を開き、入力待ち・IME・通知状態を消去する。直接起動は最後のペインで終了する。 |
| PTY とジョブ制御 | [kmscon の exec_child](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/misc/pty.c) | setsid、TIOCSCTTY、IUTF8、初期ウィンドウ寸法に加え、exec 前に子のシグナルマスクと対話用シグナルの無視設定を解除する。親の設定は変えない。 |
| VT と入力 | [logind のセッション](https://github.com/systemd/systemd/blob/v257/src/login/logind-session.c) | 直接起動は libseat の停止・再開に従う。割り込みは再試行し、接続の致命的エラーを無視しない。サービスの取得通知は VT_GETSTATE と照合する。グラフィックスモードとキーボード抑止を再設定してから入力を再開する。 |
| 離席と電源 | [login1](https://manpages.debian.org/trixie/systemd/org.freedesktop.login1.5.en.html) | 前面の実入力のみアイドル判定に反映する。電源ボタン、蓋、サスペンドの可否と複数ユーザー時の認証は OS の設定に従う。抑止ロックや polkit の例外を追加しない。 |

## 同じ VT でのスリープ

同じ VT のまま休止すると、libseat の再開通知がなくても画面の再設定が必要になる。直接起動では S3 復帰後にキーが PTY まで届く一方、静止画は8秒後も全面黒だった。サービスでは同じ現象を再現しなかった。

[Linux の時計](https://man7.org/linux/man-pages/man2/clock_gettime.2.html)の BOOTTIME と MONOTONIC の差の増加を検出する。初回値は基準とし、測定中に5 ms を超えて中断されたサンプルを捨てる。50 ms を超える増加で復帰と判断する。KVM の s2idle では両方の時計が約12秒進み、差が増えなかった。[Linux の suspend_stats](https://github.com/torvalds/linux/blob/v6.12/kernel/power/main.c) の success は0から1に増えたため、既存ループで通常は最大毎秒2回、成功・失敗回数も確認する。失敗でもドライバーが停止処理まで進む可能性がある。カウンターを読めない場合は時計のみとなり、同様に時計差のない休止を検出できない。

前面かつ DRM を使用中のときだけ、キーリピート、修飾キー、マウス操作などを解除し、VT 復帰用の出力再検出とモード設定、テクスチャ再転送、全体再描画を要求する。他の VT が前面なら通常の再取得を待つ。休止前に保存すべきアプリ状態を追加していないため、PrepareForSleep の完了待ちや新しい常駐スレッドは設けていない。復帰時の自動ロック機能は提供しない。

## KVM での実測

Debian 13.8 x86_64、Linux 6.12.121、systemd 257.13、Q35、Standard VGA 16 MiB、1920×1080。使い捨て VM の QMP で KVM を確認した。比較元は b4805b2。記録はローカルの work/tty 以下にある。

| 試験 | 観察結果 |
|---|---|
| 静止画で S3 | old-still の直接起動は黒、サービスは維持。a-still では両方とも PNG が完全一致。 |
| s2idle | 時計のみの a-light は直接起動が黒。b-shallow は両方とも PNG が完全一致し、復帰後にキーを1回受信。 |
| tty2 で S3、次に tty3 で S3 | b-sleep の両方で tty3 を維持。2回目はカーネルが S3 入退場を記録したが即時復帰したため、休止時間を確保する試験は別 VM に分けた。tty2 の PTY が a、FocusOut、FocusIn、b を順に各1回受信。 |
| 最後のペインを閉じる | old-last は2秒後に MainPID=0、8秒後に再起動1回。c-last は同一 PID のまま再起動0回、新規ログインで seat0 を取得。 |
| 不要な SIGUSR1、強制終了 | c-crash の KDGETMODE、KDGKBMODE、VT_GETMODE は前面で 1/4/1、別 VT で 0/3/1、遅延通知後も 0/3/1。再取得と SIGKILL 後のサービス再起動は 1/4/1。古い seat0 が消え、再ログイン可能。停止後 0/3/0 で getty に復帰。 |
| 案内表示 | /etc の本体と断片、/run の断片、/usr/lib の本体を順に確認。書き込み可能な断片と FIFO は無視した。 |

最終版では直接起動の console-sleep で前面の s2idle・S3、別 VM の tty3 で S3 が通った。サービスも d-still、d-shallow、d-away で個別に再確認した。別 VT の S3 では両方とも QMP の suspended を確認し、復帰後に tty3 を維持した。

再実行手順は[自動試験ガイド](../tests/automation/README.md)を参照。追加の自動試験は 1280×800 でソフトウェアポインターの中央10×10だけを除外する。上の 1080p 静止画比較は除外なし。

## 残る検証と設計上の制約

- ゲストは swap なし、CanHibernate は na。ディスク休止、ハイブリッド、実機の蓋、外部出力の抜き差し、USB 入力の再列挙、GPU コンテキスト喪失、ARM64 と Parallels は別途確認する。実機では AC、バッテリーの両方で試す。
- 休止失敗回数の変化は単体試験。実際のドライバーの失敗、libseat 接続切断、救援モードへの移行は未試験。画面ロックが必要な環境では別のロック機構が必要。
- 分割先の独立した PAM ログインは主ログインの権限や活動時刻を引き継がない。主ログインだけが終了すると残ったペインで電源操作に再認証を求められる場合がある。[分割の設計記録](console-plan.ja.md)の通り、同じ UID の別セッションへ seat や入力時刻をコピーしない。

## 追加調査　ログイン前の入力とキーボードの復旧

比較元は b996699。Debian 13.8 の使い捨て KVM ゲストで通常の getty と同じキーを入力し、改修後は [console-input](../tests/automation/qemu/console_input.py) で確認する。

| 条件 | 変更前 | 変更後 |
|---|---|---|
| LOGIN_TIMEOUT をゲスト内だけ8秒に短縮し、ユーザー名を途中まで入力 | bcon の PID は同じまま login が 842、850、855 と入れ替わり、入力が消えた。tty3 の agetty は同じ PID で入力を保持 | 9秒待っても同じプロンプトで続きから入力できる。名前の確定後にパスワードを入力しない場合は従来の認証タイムアウトで新しいプロンプトに戻る |
| PS/2 キーボードだけを udev で libinput の対象外にする | getty では入力可能。bcon は初期化成功を記録するが文字が入らず、Ctrl+Alt+F3 後も tty2 のまま | サービスは前面 VT のカーネル入力を使用。tty3 へ切り替え、戻って USB キーボードを追加し、ユーザー名の残りを1回ずつ入力して認証成功 |
| 別のキーボードを抜く | 全キーボードの修飾キー状態をリセットするコードだった | 1台目で Shift を押したまま2台目を追加・削除し、A を入力。Shift を離して b を入力し、Ab を確認 |
| US intl、右 Alt を Compose に指定、IME 無効 | XKB の合成シーケンスを処理する実装なし | デッドキーと Compose で éœ を確認 |

### 認証の境界

[agetty](https://github.com/util-linux/util-linux/blob/v2.41/term-utils/agetty.c) の get_logname と [login](https://github.com/util-linux/util-linux/blob/v2.41/login-utils/login.c) の alarm の順序を参照した。agetty を PTY で直接動かす試作はログインできたが、シリアル回線用の termio_final により IEXTEN と ECHOCTL が消え、IXOFF が付いたため見送った。

主ログインは検証済みの VT に限り、新しい PTY の標準行編集で名前を1行受け付ける。空行、先頭のハイフン、制御文字、空白を含む名前、256バイト超、UTF-8 以外を受け付けない。シェルを通さず同じ PID で /bin/login -p -- と名前を実行する。パスワード入力、認証失敗、PAM、アカウント制限とタイムアウトは login に任せる。ゲストで IUTF8、IEXTEN、ECHOCTL と IXOFF 無効を確認した。SELinux の判定ファイルが存在するか存在確認に失敗した場合は、RPM 版では後述の専用プログラムを経由し、未導入なら直接 login を起動する。この経路のユーザー名待ちには引き続き認証タイムアウトがかかる。

### 入力と seat

- [libinput](https://wayland.freedesktop.org/libinput/doc/latest/api/group__base.html) は入力デバイス0台でも seat の割り当てに成功し得る。サービスでは A と Enter を持つ機器があるかを確認する。電源ボタンしかない機器を文字入力用に数えない。カーネル経路では OS のコンソール配列を使用し、XKB、IME、bcon 専用キーの全機能は提供できない。入力切替時に古いバイトを捨てる。libseat の管理下でカーネルモードを横取りしない。
- libinput の再開エラーは前面で1秒後に再試行する。実際のデバイス障害による失敗は未注入。複数のキーボードは [Weston](https://github.com/wayland-mirror/weston/blob/main/libweston/libinput-device.c) と同様に、同じキーの最初の押下・最後の解放を処理する。リピート対象は XKB の定義に従う。
- 明示した配列と XKB_DEFAULT_LAYOUT を優先する。未指定時は /etc/default/keyboard、/etc/vconsole.conf の順に root 管理の XKBLAYOUT などのリテラルを読む。シェル展開は行わない。KEYMAP のみのファイルの変換は未対応。Fcitx5 が入力を所有する間や Kitty キーボードプロトコルで物理キーを渡す間はローカル合成を避ける。
- libseat が返す seat 名を libinput に渡し、DRM 自動選択では全 card 番号を列挙して ID_SEAT を照合する。通常の番号付き VT は [logind の seat0](https://github.com/systemd/systemd/blob/v257/src/login/logind-seat.c) で扱う。KVM で唯一の DRM カードに ID_SEAT=seat-other を設定したときは座席不一致で自動選択されず、seat0 に戻すと --list-modes が成功した。2席実機での検証は残る。

比較画像はローカルの work/tty/timeout-1797470655、work/tty/nokb-1797470717 に保存した。

## ログインと入力の追加検証

2026-12-17、変更前は 7e43094。[greetd・kbd・Weston の参照箇所](implementation-references.ja.md#コンソールの追加調査) を固定した。セッション比較は Debian 13.8、Linux 6.12.121、systemd 257.13、QEMU q35、Standard VGA 16 MiB、1920×1080。QMP の query-kvm で enabled=true を確認。比較用スクリプトと記録はローカルの work/tty3 にある。

### 認証を始める前と終えた後

bcon@tty2 のユーザー名待ちで Ctrl+Shift+Enter を押すと、変更前は pts/0 の bcon-prompt と並んで pts/1 に login が起動した。そちらで本人確認を終えても seat は空だった。認証の省略は起きていない。変更後は元のプロンプトだけが残り、ログイン後に seat0、VT2 を確認した。console-input で左右分割、上下分割、新規タブをユーザー名待ちとパスワード待ちの両方で確認した。Ctrl+D で新しいプロンプトに戻り、login のタイムアウトも機能した。

サービスで分割やタブを作れるのは既存の pane_user で一般ユーザーを特定できる場合に限る。root としてログインした場合もこの操作は無効。特権シェルは複製しない。通常の直接起動にはこの制限を加えていない。作成操作のキーリピートはどちらでも無視する。

認証後、主ペイン、右分割、追加タブの順にシェル自身から cgroup、loginctl、CanPowerOff を記録した。測定用 SSH は問い合わせ前に切断した。下表は変更前後で一致した。yes と challenge はこのゲストでの問い合わせ結果で、電源断の実行結果ではない。

| 起動経路 | 主ペイン | 右分割と追加タブ | タブと主ペインを閉じた後の右分割 |
|---|---|---|---|
| getty でログインして直接起動 | tty2、seat0、yes | 同じ session-3.scope、yes | seat0、yes |
| bcon@tty2 | pts/0、seat0、yes | pts/1 と pts/2、それぞれ別 scope、seat なし、challenge | pts/1、seat なし、challenge |

```text
直接起動    login → shell → bcon → 各 PTY の shell
サービス    bcon ┬ login    → shell  (主ログイン)
                 ├ login -f → shell  (分割)
                 └ login -f → shell  (タブ)
```

最後のシェル終了後は両経路とも対象のログインが消えた。別の試験で tester のログアウト後、second のパスワード待ちに tty3 に切り替え、tty2 に戻って認証した。seat0 のシェルは second だけだった。

**初回調査で保留した設計**　主シェルを閉じると login が PAM を閉じるため、追加のシェルに環境変数を渡しても寿命は共有できない。greetd のようにセッションを監督するプロセスを置くなら、認証ごとにそのユーザーの配下で各 PTY を起動し、最後のシェル終了まで監督する案を比較する。管理者によるセッション停止と明示的ログアウトの扱い、監査、PAM の制限が変わるため [計画 02](console-plan.ja.md#s02) の判断を要する。今回は login、PAM、polkit の設定と権限を変更していない。

### キーボードとポインター

| 条件 | 変更前 | 変更後 |
|---|---|---|
| カーネル入力で Caps Lock を入れて USB キーボードを追加 | VT の現在値は 4、LED は 1 と 0 | 両方 1。Shift+T は小文字になり tester のログインに成功 |
| USB で Caps Lock を入れて最後の入力用キーボードを外す | 未計測 | KDGKBLED は 0x24。既定値 0x20 を保持し、次の Caps Lock で消灯 |
| uinput マウス2台で左ボタンを押し順番に抜く | 押下2回、最初の切断で解放 | 押下1回、最後の切断で解放1回 |
| SGR ドラッグ中に tty3 に移動し、離して tty2 に復帰 | 押下、FocusOut、FocusIn、q | 押下、同じセルで解放、FocusOut、FocusIn、q |

サービスで確認した前面 VT のみで Caps Lock と Num Lock を受け渡す。Scroll Lock と既定値を温存し、カーネルのキーマップは書き換えない。Num Lock は XKB の単体試験で確認した。実機のテンキー、独自の修飾キー割り当て、物理 LED は未確認。ログイン後に同じ物理キー Y、Z、Shift+2、Shift+7、右 Alt+Q を送ると US は y z @ & ESC+q、JP は y z " ' ESC+q、DE は z y " / @ となった。代替入力ではカーネル側の配列が使われ、XKB との一致は保証しない。

Rust は351件成功、17件除外。通常の QEMU 51件、console-input、console-media、console-sleep、--guest-unit が成功した。物理2席、タッチ途中のスリープ、認証失敗を繰り返す PAM 構成、SELinux の直接 login は引き続き実機・別構成の対象。

## サービスのログイン共有

2026-12-17、[計画 02](console-plan.ja.md#s02) の実装。サービスが対応状況を確認し、自動で経路を選ぶ。ログインファイルから監督プロセスを起動する試作は撤去した。設定項目の追加、ユーザーのシェル登録、PAM、polkit の変更はない。

- [util-linux 2.42 の login](https://github.com/util-linux/util-linux/blob/v2.42/login-utils/login.1.adoc) が提供する `--shell` を使う。バージョン文字列で決めず、サービスが C ロケールで `/bin/login --help` の対応を確認する。
- 対象は標準パス（/usr/bin/bcon または /usr/local/bin/bcon）の検証済みサービス VT で、登録シェルが /bin または /usr/bin の bash、sh、dash、zsh、fish である一般ユーザー。SELinux の login 経路、root、制限シェル、独自ラッパー、非対応の login は独立ログインを維持する。直接起動とその自動起動は変更しない。
- シェル引数は固定パスのみ。[login の実装](https://github.com/util-linux/util-linux/blob/v2.42/login-utils/login.c) はスペースを含む値をコマンドとして扱うため、任意の文字列やオプションを連結しない。認証の再試行で対象が変わる場合に備えて、認証後の実 UID と登録シェルを再確認し、対象外なら監督プロセスを開始せず再ログインを求める。各シェルでは SHELL を登録パスに戻す。

### 仕組み

[util-linux login](https://github.com/util-linux/util-linux/blob/v2.41/login-utils/login.c#L1090-L1178) は子の終了を待って PAM を閉じる。[greetd の worker](https://github.com/kennylevinsen/greetd/blob/9cba565136c05c553374ca1466a17e0886107386/greetd/src/session/worker.rs#L232-L322) のように、セッション全体を待つプロセスと対話用のプロセスを分けた。認証後の login が bcon をログインシェルとして直接起動し、その終了を待つ。

```text
bcon@tty2 (root)
└─ /bin/login (PAM)
   └─ -bcon (ユーザー、ログイン用 pts/0)
      ├─ -bash (pts/1)
      ├─ -bash (pts/2)
      └─ -bash (pts/3)
```

- [session.rs](../src/terminal/pty/session.rs) ではサービスが Linux の抽象 Unix ソケットを作る。名前は秘密として扱わない。接続者のカーネル資格情報、ログイン PTY のセッションリーダー、login の子と認証済み UID を照合する。監督プロセスも接続先が UID 0 であることを確認する。root のシェルと SELinux の直接 login 経路では共有しない。
- サービスから監督プロセスへ、新しい PTY の slave と終了検出用のソケットを渡す。サービスは利用者からコマンド、環境、ファイル記述子や終了対象の PID を受け取らない。各シェルはユーザー側で setsid と TIOCSCTTY を行い、同じ PAM 環境・制限・グループで起動する。ペインごとに PAM の開始・終了や utmp の記録を追加しない。
- 監督プロセスは SIGCHLD と各ペインの切断を待つ。最初のシェルを閉じても他のペインがあれば残り、最後のペインでサービスがログイン PTY を解放する。明示的なセッション停止や監督プロセスの終了で全ペインを片付ける。再ログインでは新しい接続先と PTY を用意する。
- 前面 VT の入力を最大毎秒1回通知し、監督プロセスが本人のログイン PTY の atime を更新する。元の PTY へのメッセージは制御文字を除いた短い通知として表示する。アプリの入力やエスケープシーケンスとして扱わない。

### 自動選択の KVM 検証

同じ Debian 13.8 ゲストで標準の login 2.41.5 と、別の使い捨て VM に Debian の login 2.42.4 の実行ファイルだけを入れた場合を比較した。前者の分割先は独立 scope で CanPowerOff は challenge。後者では最初のペイン、右分割、追加タブ、最初のペインを閉じた後の右分割のすべてで session-3.scope、seat0、yes、SHELL=/bin/bash を確認した。ログインファイルを変更しない電源試験では右分割だけを残し、sudo なしの systemctl poweroff で約2.2秒後に VM が終了した。登録シェルを /bin/dash にした別 VM でも、分割先が同じログインに残り、最後の exit で終了した。記録は work/tty5 の old、auto、power、dash。console-session もログインファイルを編集せずに実行する。

### 監督プロセスの試作時の比較

Debian 13.8、Linux 6.12.121、systemd 257.13、Bash、Standard VGA 16 MiB、1920×1080。観測用 SSH を切ってから各シェル自身で調べた。実行記録は work/tty4 の last-session、last-idle、last-power、admin、last-detach、ctrl-tty、ctrl-final に保存した。

| 条件 | 独立ログイン | 共有ログイン |
|---|---|---|
| 主・分割・タブの scope | 3個 | すべて session-3.scope、seat0、VT2。シェルの制御端末とプロセスグループは個別 |
| 各ペインの CanPowerOff | yes、challenge、challenge | すべて yes。主ペインを閉じた後も右で yes |
| StopIdleSessionSec=24s で右に約27秒間入力 | 左のログインが終了 | 16文字すべて受信し Active=yes、IdleHint=no。放置後は logind が停止 |
| 最後の exit | 各 login が個別に終了 | 全シェルが終了し、元のログインが消失 |

- 主ペインを閉じ、残った分割先から sudo なしで systemctl poweroff を実行。使い捨て VM が2回とも終了した。Enter 後から QEMU 終了まで約3.0秒と3.2秒。このゲストのポリシーでの結果であり、他の利用者がいる場合などに認証が不要になる保証はない。
- loginctl terminate-session で全ペインを閉じ、同じサービス PID で別 UID がログインできた。別 VT からの systemctl stop でログインを終了し tty3 を維持した。監督プロセスを SIGKILL した場合もサービスの再起動は0回。
- setsid で端末から切り離した sleep を残すと、getty と共有モードの両方で以前のセッションが closing になった。次の認証後は以前の Active=no、新規の Active=yes を確認した。別のプロセスまで一律に終了する設定は加えていない。
- work/tty4/clip3 で、UID 1000 の分割先から OSC 52 に設定した paste-test を Ctrl+V 後に読み取った。管理者によるセッション終了後、同じサービスで UID 1001 にログインすると、同じ操作への応答は空だった。
- tests/automation/qemu/test console-session で実際の scope、独立した PTY、ジョブ制御、最初のペインを閉じた後の画像・クリップボード・スクリーンショット、再ログインと管理者によるセッション終了を検査する。

残る確認対象は別ディストリビューションの login と PAM 構成、Zsh と Fish のサービス起動、各種 IME のユーザー交代、外部監査システムでの記録、実機のマルチシート。

### 古い login で設定なしに共有できるか

2026-12-17、QEMU x86_64 の使い捨て VM で KVM 有効を QMP で確認。Debian 13.8、Linux 6.12.121、systemd 257、PAM、Bash を固定し、各パッケージの login 実行ファイルだけを入れ替えた。各 OS の標準構成や ARM64 の検証は別途必要。実行ファイルの差を調べる試験であり、運用環境での入れ替えは推奨しない。

bcon@tty2 で一般ユーザーとして認証し、SSH 接続を切ってから、最初のペイン、右分割、最初のペインを閉じた後の右分割で順に loginctl と logind の CanPowerOff を記録した。全件で最初は seat0、VT2、yes。表の判定は電源操作の許可照会であり、実際のシャットダウン時間や認証プロンプトの有無は測っていない。

| login の配布元 | 実装 | 右分割の scope と seat | 右分割の判定（最初の exit 前 → 後） |
|---|---|---|---|
| Debian 12 | shadow 4.13、4.13.1 | 別、seat なし | challenge → challenge |
| Debian 13 | util-linux 2.41.5 | 別、seat なし | challenge → challenge |
| Ubuntu 22.04 | shadow 4.8.1 | 別、seat なし | challenge → challenge |
| Ubuntu 24.04 | shadow 4.13 | 別、seat なし | challenge → challenge |
| Ubuntu 26.04 | util-linux 2.41.3 | 別、seat なし | challenge → challenge |
| Ubuntu 26.10 | util-linux 2.42.2 | 同じ、seat0 | yes → yes |

[shadow 4.13](https://github.com/shadow-maint/shadow/blob/4.13/src/login.c#L1192-L1224) では Bash の親の login が制御端末のセッションリーダーだった。[util-linux 2.41](https://github.com/util-linux/util-linux/blob/v2.41.3/login-utils/login.c#L1437-L1492) では子が新しいセッションを作った。ここでの SID はカーネルのプロセスセッション ID で、logind のセッション ID とは別。前者ではシェルから exec しても監督プロセスの PID は端末の SID と一致しない。Ubuntu 22.04 と 24.04 の login で認証後に旧試作がこの検査で終了することを確認した。現行版の独立ログインは成功する。接続元の検査は緩めない。

旧試作を使い、ユーザーのファイルを編集せずにサービスだけで /etc/profile.d のスクリプトを読ませる方法も比較した。[systemd.exec](https://manpages.debian.org/trixie/systemd/systemd.exec.5.en.html) のマウント分離がログイン後にも残る。

- ExtensionDirectories では Debian 13 の共有に成功したが、端末から見た /etc 全体が読み取り専用の overlay になった。
- BindReadOnlyPaths では Debian 13 の Bash と Dash、Ubuntu 26.04 の login と Bash で共有できた。ただしサービス停止後も VM の /etc/profile.d に空ファイルが残った。Debian 13 の Bash で /mnt にマウントした tmpfs は別の SSH 接続から見えず、通常起動では見えた。フックより先の初期化処理も2ペインで計3回実行された。現行版は2回だった。

どちらも見送り。全ログインにフックを配布する案も SSH や通常の TTY にまで影響し、シェルごとに初期化経路が異なる。今後、古い login でも共有が必須になった場合は、greetd のような独立した PAM ワーカーを別設計としてレビューする。認証の再試行、期限切れパスワード、認証情報の設定と破棄、監査記録、制限シェル、SELinux、異常終了時のセッション解放を含めて検証するまでは login に委ねる。ローカル記録は work/tty6 の stock-*、debian、bind-*、count-debian、err-*。

## RPM 版の VT 競合と SELinux 環境の電源操作

2026-12-17、QEMU/KVM x86_64 の使い捨て VM で比較した。署名確認済みの 1.9.1 RPM のポリシーを使い、実行ファイルとサービスは作業ブランチのものに入れ替えた。サービスには spec のパス、PAM 用 capability、Mesa キャッシュの変換を適用した。すべて SELinux Enforcing。ログは work/tty7 の fed5〜7、各 OS の -aux と -policy に保存した。

[Fedora 45 の autovt](https://fedoraproject.org/wiki/Changes/UseKmsconVTConsole) は kmsconvt を指す。tty2 に切り替えてから bcon を起動すると、getty@tty2 をマスクしていても同一のキー操作で別々の PTY に2つのログインが成立した。サービスの Conflicts と Before に autovt@%i.service を追加した。先に kmscon が動いている場合も、先に bcon を起動して tty2 → tty3 → tty2 と切り替える場合も、tty2 のログインは1つになった。ほかの VT の kmscon は維持された。openSUSE の標準構成では修正前も二重起動しなかった。console-input は別の autovt を用意して競合の解消を検査する。

### 修正前の比較

同一ゲストの tty2 で bcon サービスを停止し、標準の autovt で再ログインして比較した。SSH を切ってから端末内で logind に CanPowerOff、CanReboot、CanSuspend を照会した。各欄の判定は3操作すべてに共通。電源操作自体は実行していない。

| ゲスト | 標準のログイン | 標準の判定 | bcon の最初のペイン |
|---|---|---|---|
| Fedora Cloud 45 | kmscon、pts/1 | seat0、VT2、yes | seat なし、VT0、challenge |
| openSUSE Leap 16.0 | getty、tty2 | seat0、VT2、yes | seat なし、VT0、challenge |
| openSUSE Tumbleweed 20261210 | getty、tty2 | seat0、VT2、yes | seat なし、VT0、challenge |

3環境とも bcon から起動した login の環境に XDG_SEAT=seat0 と XDG_VTNR=2 があり、/proc の auxv では AT_SECURE=1 だった。[pam_systemd](https://github.com/systemd/systemd/blob/v257/src/login/pam_systemd.c) は PAM 環境に値がない場合に [secure_getenv](https://man7.org/linux/man-pages/man3/getenv.3.html) を使うため、この条件ではプロセス環境からの取得ができない。標準の getty は実 VT から判定でき、Fedora の kmscon 側の login は AT_SECURE=0 だった。二重起動時に seat0 が付いたのは kmscon 側だった。login の --shell 対応とは別の問題である。

### RPM 版の修正と再検証

[専用の起動プログラム](../packaging/bcon-login.c)を /usr/libexec/bcon-login に root 所有、モード 0700 でインストールする。サービスが標準入力と対象 VT の一致を確認した主ログインでだけ使う。VT 番号は標準入力のデバイス番号から取り、起動プログラムでも 1〜63 の正規表記に限定する。任意のユーザー名、シェル、login オプションは受け取らない。

- [RPM ポリシー](../packaging/bcon.cil)で bcon_t から専用ラベルのプログラムを経て local_login_t に遷移する。遷移時の安全な実行を維持し、noatsecure は付与しない。環境を許可した端末・ロケール情報と検証済みの seat0、VT 番号から組み直し、同じ PID、同じドメインで /bin/login -p を実行する。PAM と polkit の設定は変更しない。
- local_login_t から login_exec_t を同じドメインで実行する execute_no_trans が必要だった。これは当該型の組全体に適用される。初回の試作ではこの許可がなく Fedora の監査ログに拒否が記録された。SELinux の状態ファイルにアクセスできない場合にも専用プログラムを選ぶ。通常ユーザーによる起動と分割先はこの経路を使わない。
- 上の3ゲストで署名したテスト RPM を導入し、SELinux Enforcing のまま検証した。主ログインで /bin/login の AT_SECURE は 0、ログインは seat0、VT2、Active=yes になった。SSH を切って照会した3操作は標準のコンソールと同じ yes。別の使い捨て VM で一般ユーザーが sudo なしの systemctl poweroff を実行し、3環境すべてで VM 終了を確認した。再起動とサスペンドは許可照会のみ。分割先には seat が付かず、tty3 への切り替えで主ログインは Active=no になった。記録は work/tty8 の各 -v2 と -power。
- 共有ログインの対象は変わらない。複数ユーザー、別の認証ポリシー、抑止ロックがある場合の電源操作は OS の判定に従う。

### シェルと IME の再検証

Debian 13.8 と login 2.42.4 では Zsh と Fish の両方で分割時の PTY は別、ログインは1つ。最初の exit 後も同じ seat0 を維持し、最後の exit でログインが終了した。サービス再起動は0回。

変換中に管理者がログインを終了した後、定期清掃まで旧ユーザーの Fcitx5 が残る場合があった。最終ペイン終了時にプライベートバスを解放し、接続中の結果も引き継がないようにした。Debian の終了指示から約0.6秒待って採取した記録で、修正前は旧プロセスが残り、修正後は終了していた。console-session に終了検査を追加した。Debian、Fedora、Leap、Tumbleweed で別 UID に交代し、先頭の入力が abc、次の変換結果が日本語であることを確認した。SELinux の監査ログには補助プロセスの照会などで拒否記録もあり、全アクセスの許可を意味しない。

### RPM 版の回帰試験

- tests/automation/rpm/login.c は login の実行をテスト用関数に置き換え、引数、UID、端末、環境変数の選別を検査する。実アカウントで認証しない。
- tests/automation/rpm/packages.sh はインストールと更新時に起動プログラムのラベルと所有者・モードを検査する。tests/automation/qemu/package_guest.py は実際のログインシェルで loginctl show-session self を実行し、最初のログイン、IME 有効時、再ログインで seat0、VT2、Active=yes、TTY=pts/N を確認する。
- ローカルの work/tty8/*-full は x86_64 の署名付きテスト RPM と使い捨ての KVM ゲストを使用。ARM64 は既存の 1.9.1 アーカイブを使って新しい起動プログラムのクロスビルドと RPM への収録を検査した。ARM64 上の動作は未検証。

## 障害後のログインと画面の復旧

2026-12-17 に使い捨ての x86_64 QEMU/KVM ゲストで確認。主試験は Debian Trixie、Standard VGA 16 MiB、1280×800、llvmpipe。ホストの PAM、polkit、デバイス権限は変更していない。再実行手順は [console-recovery](../tests/automation/README.md) を参照。

### サービスの起動失敗

[常用 VT の復旧と kmscon の調査](kmscon.ja.md) に、起動順、autovt の有無、強制終了後の再ログインをまとめた。

以前の Restart=always と 5 秒間隔では高速な異常終了を繰り返した。OnFailure で直接 getty を起動した試作では、再試行のたびに getty が停止して入力途中の利用者を切断した。[systemd の再起動処理](https://manpages.debian.org/trixie/systemd/systemd.service.5.en.html) と [起動頻度制限](https://manpages.debian.org/bookworm/systemd/systemd.unit.5.en.html) を分け、補助ユニットは bcon が failed の場合に限り、その VT の autovt を要求する。停止ジョブと競合する要求は置換しない。通常の停止では起動しない。既存の getty をマスクせず disable にとどめる。

| 条件 | 観測結果 |
|---|---|
| Debian で ExecStart を /bin/false に置換 | 再試行中は getty 停止。起動制限到達後、tty2 の getty で seat0 にログイン |
| Debian でサービスに MemoryMax=1M、MemorySwapMax=0 | oom-kill を確認。標準ログインへ復帰 |
| 同 12 MiB | 30 秒集計では約 120 秒で再起動 4 回、なお再試行中。180 秒集計では約 80 秒で getty 起動 |
| Fedora 45 で高速な起動失敗 | kmsconvt のみ起動。getty は停止。ログイン後の VT 往復でも同じ seat0 セッション |
| openSUSE Leap 16.0、Tumbleweed で同じ障害 | ともに getty が起動し VT 往復でも同じ seat0 セッション |

3 分間に 3 回の起動制限には管理者による手動起動も含まれる。復帰先への切り替えは永続化しない。再開手順は[導入ガイド](installation.ja.md#systemd)を参照。非アクティブな VT で待機する正常な起動を妨げないよう、起動の絶対時間に制限は設けていない。プロセスが終了せず停止したままの場合、または起動頻度制限に達しない障害は対象外。

### 認証、座席と資源

- getty、標準 login のサービス、login 2.42.4 の共有経路で比較。アカウントロック、期限切れ、パスワード変更要求、nologin シェル、/etc/nologin の各条件では通常シェルなし。正常時とホーム不在時は 3 経路とも seat0 のシェルが起動。パスワード変更は要求画面までを対象とした。
- rootless で systemd-logind を再起動すると、以前はシェルを残したまま入力が途絶え、VT 復帰時に KMS が EACCES を返した。入力デバイスの解放失敗後、libseat とカーネルの両方がその VT を前面と認識する間に空の ATOMIC TEST_ONLY が 1 秒以上隔てて 2 回 EACCES を返した場合だけ終了する。権限を取り直さず、元のログイン端末に制御を戻す。getty から再ログインして入力を確認した。別途 seatd 0.9.1 停止時は従来の dispatch エラーで終了した。どちらも作業中のシェルは失われる。テストした端末は login シェルから exec で起動した。
- RLIMIT_NOFILE のソフト上限を 12 に下げてペイン作成を失敗させ、EMFILE の記録と元のシェルの継続を確認。上限を戻し、ゲストの /tmp を 1 MiB の tmpfs で満杯にしても同じシェルが応答し、別 VT の打鍵は届かなかった。ルートファイルシステム全体の枯渇は試していない。

### EGL コンテキスト喪失

[eglSwapBuffers](https://registry.khronos.org/EGL/sdk/docs/man/html/eglSwapBuffers.xhtml) の EGL_CONTEXT_LOST をテスト専用のソースコピーで注入。新しいコンテキストをすぐ作れない条件も設けた。GBM ウィンドウと表示中のバッファを保持し、プログラムと GPU リソースを再構築する。文字は CPU 側のアトラスを再利用し、古い GL 名を新しいコンテキストで削除しない。復旧前後で日本語と絵文字を含む静止画が全画素一致し、シェル PID を保ったまま VT 往復と入力ができた。通常ビルドに障害注入機能はない。

実機では GPU リセット後も EGLDisplay とネイティブウィンドウが有効か、画像、複数ペイン、再サスペンドを確認する。DRM デバイスの消失やドライバー内部での無期限の停止はこの試験では再現していない。

### 連続運転

変更前の短時間試験ではログイン 50 回、ペイン生成・終了 500 回を 362.8 秒で完了。ログアウト後の各サンプルで FD 37、スレッド 13、ゾンビ・残存 PTY セッション・サービス再起動が各 0。RSS は 131648～140144 KiB。全サイクルで 1000 行出力と Sixel を使い、5 回に 1 回 VT を往復した。USB キーボード、IME、サスペンドは別の回帰試験で扱う。

長時間試験は依頼者の希望で短縮し、ログアウト後の待機中に停止した。24 時間の完走や長期的なメモリリークの有無は判定していない。両ゲストとも KVM 有効。実装途中版は最終的な再試行間隔と起動頻度制限の調整前で、障害試験と通常の回帰試験は調整後に再実行した。

| 対象 | 最終サンプルまで | ログイン | ペイン生成・終了 | RSS 範囲 (KiB) |
|---|---:|---:|---:|---:|
| 変更前 | 39 分 0 秒 | 28 | 280 | 130820～140124 |
| 実装途中版 | 24 分 39 秒 | 18 | 180 | 131336～140264 |

両ゲストとも全サンプルで FD 37、スレッド 13、ゾンビ・残存 PTY セッション・サービス再起動は各 0。実行時間と入力の送信間隔が異なるため速度比較には使わない。記録は work/tty9/day.log と candidate-day.log。終了コードは手動停止によるもの。

## マウスとタッチパッドの中断と復旧

Debian x86_64 の使い捨て QEMU/KVM で確認した。テストは QMP で KVM の有効化を確認する。通常は Standard VGA 16 MiB、カーソル障害は Virtio VGA を使う。入力は USB タブレットとゲスト内 uinput で生成した。比較元は 748677d。

| 操作 | 修正前の観測 | 修正後の観測 |
|---|---|---|
| EGL 復旧待ちに左ボタンを離す | 次の移動が SGR 32 のドラッグになる | (20,10) に解放が1回届く |
| 通知パネルを開いて離す | 閉じた後もドラッグが続く | (30,15) に解放が1回届く |
| 押したままタブを作る | 元の PTY に (1,1) で解放が届く | 元の位置 (22,10) で解放が届く |
| 3本指スワイプ中に切断 | 別タブに移る | 元のタブを維持 |
| ピンチ中に切断 | 114列32行から105列30行に変化 | 114列32行を維持。通常のピンチでは126列37行から114列32行に変化 |

ボタンはアプリに送った押下だけを記録し、操作の中断時には元のペイン内の最終位置で解放する。ローカル選択の中断では自動コピーしない。スクロール端数は対象ペイン、入力元、報告モードを区別する。クリック間隔は libinput のイベント時刻で判定する。

ジェスチャーの途中で機器を外すと、取消扱いにならず終了した後でデバイス削除が届いた。同一バッチの削除を調べるだけでは防げなかった。切断では BTN_TOUCH が解除されていても追跡中の指が2本以上残り、正常終了では残らなかった。動作を確定する直前に限り libinput に渡した FD で最大16スロットを調べ、必要な場合だけキー状態も確認する。デバイス消失やこの矛盾があれば取り消す。照会できない機種では libinput の通知に従う。通常の移動には照会も待ち時間も加えない。機器によっては切断と正常終了を区別できない可能性がある。

再試験は `tests/automation/qemu/test console-recovery` に以下の引数を1つずつ指定する。

- `gpu` では一時ビルドで EGL の復旧を遅らせ、SGR の押下と解放をバイト単位で照合する。通知パネルとタブも同じ方法で確認する。
- `cursor` では一時ビルドで DRM のカーソル移動を失敗させ、ソフトウェア描画への移行、次の移動と旧位置の消去を画面で確認する。
- `pointer` では release ビルドで切断、別タブ、別 VT、深いスリープ、通知パネル、2台のタッチパッドを試す。高精度ホイールでは1台目の60/120で切断し、2台目の60/120では何も届かず、さらに60/120で初めて1回届くことを検査する。プロセス停止中にボタン解放と8192件の移動を発生させ、再開後、機器を抜く前に解放が1回届くことを確認する。同じセルでの連続クリックは別タブに引き継がず、同一タブなら単語を選択する。
- `console-input` ではサービスで2台のマウスの押下を集約し、VT を離れる際は FocusOut より先に解放する。`console-sleep` では s2idle と deep、別 VT での deep からの復帰を確認する。

実機では Bluetooth の休止と再接続、内蔵タッチパッドの指を順に離す操作とホバー、高ポーリングレートの USB マウス、GPU リセット、物理2席を追加確認する。仮想機器の大量入力試験は実機の遅延測定を兼ねない。[参照実装](implementation-references.ja.md#ポインターの操作が途中で終わる場合)も参照。

### 高負荷時のポインターと出力の再構成

- 高速ドラッグでは32件の異なるセルへの移動が順序どおり届き、最後のセルに1回だけ解放が届くことを確認する。ハードウェアカーソルの表示位置をまとめても PTY への報告は省略しない。ホイールは6分割で1目盛りに届かない浮動小数点誤差を補正する。通知パネルは微小なスクロールごとに1項目動かさず、パネル専用に端数を積算する。
- `display-recovery` で別 VT に移り、仮想コネクターを16往復させてから2番目の画面に切り替えて戻った。新しい画面でのクリック座標、解放、キー入力が一致。画面のない間に滞留した押下、解放、キーは再接続後の PTY に届かなかった。
- `display-stress` の270度回転・16周で FD は53、フレームバッファは4のまま。RSS は初回144,680 KiB から148,748 KiB、再試験では144,792 KiB から150,580 KiB。短い試験でメモリの長期安定性までは判定しない。
- 制約として、Debian 6.12.121+deb13-amd64 の Virtio VGA で上記のコネクター連続変更後、別 VT で deep を挟むと復帰時に停止した。bcon のスレッドはカーソル ioctl の drm_modeset_lock 待ち。bcon を一度も起動しない対照 VM でも chvt と logind が停止し、両 VM のカーネルワーカーで drm_fb_helper_damage_work から virtio_gpu_queue_fenced_ctrl_buffer の待ちを確認した。s2idle を組み合わせた bcon の試験も DRM 状態の取得がタイムアウトした。この組み合わせは通常の自動試験に含めていない。Bochs 単体のスリープ試験と区別する。カーネル内で止まる現象を bcon の設定や待ち時間で回避する変更は加えていない。
