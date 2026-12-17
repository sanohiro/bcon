# TTY としての信頼性とスリープ復帰

## 誰が何を保証するか

| 観点 | 参考実装 | bcon の扱い |
|---|---|---|
| 起動と復旧 | [systemd getty@](https://github.com/systemd/systemd/blob/v257/units/getty%40.service.in) | 同じ VT の getty と競合させ、getty-pre の後、getty.target の前に起動する。rescue.service に端末を譲る。停止時の TTYReset、TTYVHangup、TTYVTDisallocate を維持する。 |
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
