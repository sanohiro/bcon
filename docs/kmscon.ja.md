# kmscon から学ぶ常用 VT の復旧

2026-12-20 に [v10.1.3](https://github.com/kmscon/kmscon/tree/690243bc900a5c27d2ac2562514b868fc37ba155) と [v11.0.0-rc.1](https://github.com/kmscon/kmscon/tree/63193101afb46979f2eeb48e9c4949ed80e53b79) を照合した。以下の開発版の変更が各配布パッケージに含まれるとは限らない。

[Fedora 45 の変更](https://fedoraproject.org/wiki/Changes/UseKmsconVTConsole) は logind が通常の VT で使う `autovt@` の提供元を kmscon にするもの。[導入時の解説](https://fedoramagazine.org/modernizing-the-console-with-kmscon/) と [救援・緊急モードへの別提案](https://fedoraproject.org/wiki/Changes/UseKmsconEmergencyConsole) は対象が違う。採用実績から故障率は推定できない。

## 誰がどこまで復旧するか

| 状況 | kmscon の実装 | bcon での判断 |
|---|---|---|
| 起動時に文字コンソールの設定が残っている | [起動順の修正](https://github.com/kmscon/kmscon/commit/72e8f5d) は graphics モード移行後に vconsole 設定が失敗する競合に対処 | `After=systemd-vconsole-setup.service` を追加。同時起動時の順序だけを指定し、サービスの導入を必須にしない |
| VT の提供元が終了する | [kmsconvt@](https://github.com/kmscon/kmscon/blob/v10.1.3/scripts/systemd/kmsconvt%40.service.in) は同じ VT の getty と競合し、失敗時は getty を要求する。両版の上流テンプレートに Restart 指定はない | 起動制限までは bcon が再試行する。制限後は通常の autovt に戻す。提供元が存在しない時だけ getty を要求する。マスク、競合ジョブ、提供元自身の復旧方針を尊重する |
| VT を切り替える | [seat.c](https://github.com/kmscon/kmscon/blob/6319310/src/seat.c) は入力と映像の休止をまとめ、[libseat](https://github.com/kmscon/kmscon/blob/6319310/src/uterm/vt_libseat.c) はデバイス取得を再試行する | bcon の座席再取得、キー状態の解除、画面が見えない間の入力破棄を維持。ほかの VT に移ったことを描画障害に数えない |
| ログイン子プロセスが消える | [pty.c](https://github.com/kmscon/kmscon/blob/6319310/src/misc/pty.c) は login による一時的な HUP と子の終了を区別し、短時間の再生成を制限する | 子の終了と未読出力を確認する。2 秒未満に異常終了したログイン子が 5 回続くとサービスを失敗として終了し、systemd に引き継ぐ。通常の EOF、正常終了、共有セッションの終了では連続回数をリセットする |
| 配列が読めない | [input_uxkb.c](https://github.com/kmscon/kmscon/blob/6319310/src/input/input_uxkb.c) は既定配列、組み込み配列まで用意する | 明示設定が不正なら信頼できるシステムの XKB 設定を再試行。独自の固定配列は同梱しない。最後は既存の VT キーボード入力を利用する |
| VR 機器だけが外部出力として接続される | [開発版の出力選別](https://github.com/kmscon/kmscon/commit/9e637e8) は DRM の non-desktop 属性を見る | 初期選択、一覧、接続変更で除外する。既に利用中の CRTC は空き扱いにしない |
| 前の画面更新が終わっていない | [開発版の EBUSY 対策](https://github.com/kmscon/kmscon/commit/6740c8b) は同期コミットで待ち、失敗時は再描画する | 通常の合成フレームで最初の EBUSY だけ 1 更新周期後に全面再描画を予約。入力ループは止めない。周期不明、連続失敗、その他のエラーは従来の 100 ms。3 回失敗時のモード復旧も維持 |

## 起動方式で変わる復旧先

| 起動方式 | 終了後の動作 |
|---|---|
| 一般ユーザーのシェルで `bcon` | libseat と evdev の併用時は起動元の標準入力を変更しない。Debian の logind 環境で SIGTERM と SIGKILL のどちらでも親シェルが入力を再開した |
| ログインシェルで `exec bcon` | シェルを置き換えるため終了時にログアウトする。既存の getty が再起動する環境ではログイン画面に戻る。ログイン設定を残していれば次回も bcon が起動する |
| `bcon@tty2.service` | 再起動制限に達すると `bcon-recovery@tty2` が同じ VT の標準ログインを要求する。通常停止や実行中のハングでは発動しない |

上の 2 つでは bcon 自身は別のログインサービスを起動しない。プロセス内の描画再試行と配列の再選択は共通。プロセスが死んだ後にペイン内の作業を復元する仕組みはない。

## そのほかの調査結果

- [映像の初期化](https://github.com/kmscon/kmscon/blob/6319310/src/seat.c#L921-L960) は DRM 3D の生成に失敗すると DRM 2D を試す。fbdev は別のデバイス経路。Fedora ゲストのログでも drm2d と bbulk の組み合わせを確認した。GPU に依存しない描画手段を持つ点は kmscon の強み。bcon で同じ経路を追加すると画像、文字、入力座標、回転の検証対象がほぼ二重になる。今回の復旧先には既存の OS 側の経路を使う。
- [フォントと表示](https://github.com/kmscon/kmscon/blob/6319310/src/terminal.c) は初回サイズの再試行と複数画面での行列数の維持を行う。[GL 描画](https://github.com/kmscon/kmscon/blob/6319310/src/render/gltex.c) のアトラス、ポインター単独移動は bcon にも相当する処理がある。複数画面に一つの内容を合わせる方針は bcon の画面切り替えと用途が異なる。
- [TSM](https://github.com/kmscon/kmscon/tree/6319310/src/tsm) の画面、選択、文字コード、マウス報告、CSI と OSC を照合した。開発版の OSC は 127 バイトの上限を持つ。長い URI や画像を扱う bcon では各プロトコルの制限を維持する。
- [ロック](https://github.com/kmscon/kmscon/blob/6319310/src/locker.c) は PAM の待ち時間をイベント処理から分離する。bcon のログインも子プロセスで動く。画面ロック、起動時のパスワード入力、initramfs 統合は通常の VT の復旧と別々に検証が必要。認証機能は追加していない。
- [上流の試験](https://github.com/kmscon/kmscon/blob/6319310/tests/meson.build) にはテキスト、描画、設定、フォント、TSM 等がある。bcon ではシェルでキーを受け取れるところまで障害試験を続ける。サービスが active と表示されるだけではログインの成功は分からない。

## 再現方法と限界

[自動試験の手順](../tests/automation/README.md) に従い、使い捨て KVM ゲストで実行する。以下の各ケース名は `tests/automation/qemu/test console-recovery` の引数。

- Debian では `missing-autovt` が変更前に getty 待ちでタイムアウト。修正後は `fallback`、`missing-autovt`、`provider-failure`、`oom`、`crash` で tty2 に再ログインできた。`masked-autovt` は getty が起動しないことを確認した。
- `fedora` は Fedora 45 Cloud の RPM 試験用キャッシュで、チェックアウトのバイナリと unit を配置した。bcon のログイン子プロセスが起動するたび親を強制終了した。3 回の終了後に kmscon-10.0.4-5.fc45 が起動し、同じ tty2 からログインして seat0 に PTY ができた。配布用 bcon RPM の検証とは別の試験。
- `direct` と `direct-crash` で元のシェルの PID、起動前後の stty 設定と入力を確認した。変更前は SIGKILL 後にシェルが入力を受け取れなかった。端末の raw 設定と共有ファイル記述の O_NONBLOCK が残り得るため、使わない標準入力の初期化を省いた。カーネルのキーボード入力に切り替える直接 VT バックエンドでは従来どおり初期化する。
- `prompt-crash` ではログイン子だけを 15 回 SIGKILL した。変更前は同じ親が再生成を続けた。変更後は 5 回ごとに親が終了し、3 回の起動で制限に達して getty に再ログインできた。HUP だけでは異常終了と判定しない。判定には waitpid の終了状態を使い、最後の出力を読み終えてから処理する。
- `exec-crash` と `logind` は Debian の getty 経由でログインし、一般ユーザーの `exec bcon` を強制終了するか logind を再起動する。再ログイン後にキー入力を確認した。
- `gpu` は一時ビルドで EBUSY を注入した。反転文字を含む画面全体の一致、VT 切り替え、EGL 再生成後のシェルとドラッグ終了を確認した。再試行間隔は単体試験で検査した。実 GPU の遅延値は測定していない。
- 別コマンドの `console-input` で不正な配列とバリアントからシステム配列に戻し、USB キーボード、デッドキー、Compose を検査した。`display-recovery` では 5 件の接続変更試験を実行した。non-desktop 属性の判定は単体試験のみ。物理ヘッドセット、起動時の実機での競合、長期稼働率は未検証。

## 再調査で確認した復旧の境界

[kmscon の PTY 読み取り](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/misc/pty.c#L412-L477) は一度の読み取り回数に上限を設け、[DRM の再試行](https://github.com/kmscon/kmscon/blob/63193101afb46979f2eeb48e9c4949ed80e53b79/src/video/drm_shared.c#L1302-L1339) はタイマーで動かす。bcon でも入力や PTY の処理と描画を分けていたが、EGL 再生成の待ち時間だけは VT と座席の通知しか監視していなかった。再試行間隔が 2 秒に伸びると、書き手が PTY の空きを長く待たされる。

- `gpu` で再生成を止めたまま PTY に 1 MiB の NUL を書いた。変更前は 5 秒で書き手がタイムアウトした。変更後は再生成を許可する前に書き込みを完了し、復旧後の画面も元の画面と一致した。VT が非アクティブなときと同じ待機処理を使い、描画再試行の期限を維持しながら各ペインの出力を読む。見えない間のキー入力は引き続き破棄する。
- `console-input` で Ctrl+D を 6 回続けてもサービスの PID が変わらず、認証待ちのタイムアウトが機能した。
- `limits` ではファイル記述子数を制限して分割を失敗させ、一時領域を満杯にした状態で VT を往復し、元のシェルの PID と入力を確認した。`oom` はサービスのメモリ上限を 1 MiB に絞った後に getty からログインできた。
- `soak --cycles 8` は約 88 秒でログイン 8 回、ペイン生成と終了 80 回。ログアウト後の各サンプルで FD 37、スレッド 13、ゾンビ・残存 PTY セッション・サービス再起動は各 0。RSS は 134212～137788 KiB。長期リークの判定には使えない。

描画 API 自体が戻らない場合、メインループのタイマーも動けない。非アクティブな VT やディスプレイ未接続の正常な待機中にもシェルを維持するため、描画の停止時間だけでサービスを強制終了する監視は追加しなかった。
