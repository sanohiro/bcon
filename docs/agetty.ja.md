# agetty と bcon のログイン画面

2026-12-20 に util-linux [v2.42.4](https://github.com/util-linux/util-linux/blob/d76cbf8f13e65ff657344f7f6a90042cf755ba59/term-utils/agetty.c) と [開発版 a9ddc8b](https://github.com/util-linux/util-linux/tree/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd) を調査した。対象は Linux の通常の VT。ログイン後の描画性能は agetty の担当範囲に含まれない。

## 標準の VT を支える仕組み

[systemd の getty@](https://github.com/systemd/systemd/blob/main/units/getty%40.service.in) が VT ごとの起動・停止・再起動と TTY の後始末を受け持つ。agetty は端末を準備し、ユーザー名を受け取ると [login](https://github.com/util-linux/util-linux/blob/v2.42.4/login-utils/login.c) を exec する。認証とセッション開始は login と PAM が担う。bcon は描画プロセスが残るので、ログイン子だけの終了も監視する必要がある。

| 調査箇所 | bcon での判断 |
|---|---|
| [TTY の取得・初期化](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/tty.c) と [VT の既定値](https://github.com/util-linux/util-linux/blob/v2.42.4/include/ttyutils.h) | サービス側で物理 VT の管理を続け、ログインごとに新しい PTY を渡す。既存の setsid、TIOCSCTTY、シグナル初期化、IUTF8 を維持。ログイン PTY に直接 agetty を置くとシリアル回線向けの設定が選ばれるため採用しない |
| [名前入力とシグナル](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/agetty.c) | bcon の名前入力中に Ctrl+C と Ctrl+\\ が子を終了させていた。繰り返すと短時間の異常終了として扱われる。専用子でだけ割り込みを受け、カーネルの行編集で入力を消して再表示する。exec するとハンドラーは既定に戻る。Ctrl+D の EOF は従来どおり正常終了 |
| [login の実行可否](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/agetty.c#L642-L665) | 開発版の方針を採用。ファイルがない、実行できない、通常ファイルでない場合は理由を案内し Enter で再確認する。その行を名前として使わない。定期ポーリングはしない。確認後のファイル入れ替えや動的ローダーの障害で exec 自体が失敗した場合は既存の子の復旧処理に戻る |
| [login.defs](https://github.com/util-linux/util-linux/blob/v2.42.4/lib/logindefs.c) | 信頼できる /etc/login.defs の LOGIN_PLAIN_PROMPT yes に従う。それ以外はホスト名の最初のラベルを表示する。名前解決はしない。バナー内の明示的なホスト名指定は別扱い |
| [案内文の統合](https://github.com/util-linux/util-linux/blob/v2.42.4/lib/configs.c) と [書式展開](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/issuefile.c) | 2.42.4 の標準探索順に合わせ、従来のディレクトリ別の連結を廃止。下記参照 |
| [引数・記録](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/utils.c) と [systemd credentials](https://github.com/util-linux/util-linux/blob/a9ddc8be6bb4a4da6c5fa47d717526c3cdf3c9fa/agetty-cmd/credentials.c) | 名前は引き続き独立した引数で -- の後ろに渡す。utmp の二重管理、自動ログイン、任意の login コマンドの指定は追加しない。SELinux の専用経路は変えない |

## 案内文の優先順位と負荷

1. /etc、/run、/usr/lib から最初の信頼できる issue 本体を選ぶ。空のファイルも選択済みとする。
2. 本体の有無にかかわらず各 issue.d の *.issue をまとめる。同名は上位のものだけを残し、ファイル名のバイト順で表示する。断片のリンクはたどらず、同名の下位ファイルも表示しない。/dev/null へのリンクで配布元の断片を抑止できる。
3. ファイルごとに展開を完結する。`\S` は PRETTY_NAME、`\S{ID}` や `\S{VERSION_ID}` は対応する os-release の値を表示する。値は文字列として扱い、シェル展開や色制御への変換はしない。
4. root 所有、グループとその他に書き込み不可の通常ファイルを使う。生の端末制御を許すのは従来の /etc/issue 本体のみ。各ディレクトリで列挙した最初の 128 件を上限とし、取り込む本文と展開結果をそれぞれ 64 KiB に制限する。上限を超える構成では全ファイルの順序は保証しない。

os-release、uname、ドメイン名は必要な書式がある場合だけ、ログイン画面ごとに最大 1 回取得する。グローバルキャッシュ、ネットワーク監視、入力途中のバナー再読み込み、シリアル回線の速度・パリティ検出は追加していない。ロックキーの固定表示も、入力機器が途中で切り替わると古い情報が残るため見送った。

## 再現試験

[自動試験](../tests/automation/README.md) の Debian 13 KVM ゲストを使用。ソースを調査した util-linux の版と、ゲスト同梱の getty は別に扱う。

- `console-recovery prompt` はゲスト内のマウントとホスト名をさらに分離した。修正前は login が実行できなくても完全なホスト名と入力欄が表示され、Ctrl+C で PTY が切れた。修正後は利用不可の案内、手動復旧、ホスト名省略と短縮、6 回の入力取り消し、EOF を確認した。
- `console-recovery banner` は修正前にローカルの断片が消え、下位の同名ファイルが表示された。修正後は OS 識別子、VT 番号、優先順位、マスクを含む案内文が期待する固定文面とピクセル単位で一致した。
- `console-input` では入力途中の Ctrl+C、ユーザー名の入力待ち、VT 往復、USB キーボードへの切り替え、ログイン、認証タイムアウトを検査した。
- `console-recovery getty` と `console-recovery auth` は同じ 7 条件で比較した。通常とホーム不在ではシェル起動と seat0 を確認した。ロック、期限切れ、パスワード変更要求、nologin シェル、保守中では試験時点のシェル起動がなく、両経路で一致した。ロック時の再入力、変更要求、通常ログインは画像でも照合した。変更後のパスワードでの再ログインはこの試験に含まない。

通常の描画・キー処理ループへの追加はない。ログイン開始時は設定ファイルと login の実行可否の確認が増える。実機での起動時間、長期運用時の故障率、各社の PAM 構成までは測定していない。
