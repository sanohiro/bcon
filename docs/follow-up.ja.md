# 入力・起動・動画の追加実験

2026-12-27 時点の引き継ぎ。起点は `c9c3ca6`。下記は別作業で実施する計画で、今回の文字描画の評価には含めていない。[自動試験の準備](../tests/automation/README.md)に従って Linux の使い捨てゲストを用意し、開始時の main と候補を同じ release 条件で比較する。各試行の SHA、機器、画面寸法、フォント、コマンド、画像、結果 JSON を一緒に保存する。時間の比較は逐次実行し、基準→候補→候補→基準の順を反転して再度測る。

## 1. 日本語入力と変換の復旧

```sh
tests/automation/qemu/test --only ime ime-edge ime-bottom ime-search
tests/automation/qemu/test --only ime-timeout
tests/automation/qemu/test --only ime-search-timeout
BCON_LATENCY=1 tests/automation/qemu/compare --term bcon --only ime latency
```

既存の一時停止試験に加え、テスト専用の fcitx5 プロセスを変換中に終了して再起動する。本文と検索欄で、未確定文字と候補が消え、古い確定通知が別ペインへ漏れず、次の英字と再変換後の確定文字が一度ずつ届くかを PTY と画像で検査する。通常入力、変換、復旧直後で送信と画面反映の p50・p95 を分ける。[CPU 固定](performance.md#private-ime-scheduling-experiment)は送信だけ短縮して画面反映が悪化した。

別件として `terminal.ime_disabled_apps` の設定から実際の入力先判定までを追う。起点では設定の読み込みだけがある。シェル→エディタ→シェル、SSH、ペイン切り替えで期待する動作を決めてから試作する。

## 2. 出力中のキーとマウス

```sh
tests/automation/qemu/compare --term bcon --only listing mixed burst typing click preview kittyload --repeat 3
```

通常の一覧、日本語と英字の大量出力、Sixel、Kitty の負荷を分ける。最終表示までの時間、途中表示回数、キーとクリックの p95、受信数、最後の画面を照合する。異なる取得周期で結果が変わる場合は、ゲストの入力到着とフリップ完了をホストの画像取得と分けて記録する。欠落・順序違い・更新の間引きによる短縮は採用しない。

## 3. 起動と常駐メモリ

```sh
BCON_STARTUP_TIMING=1 tests/automation/qemu/compare --term bcon --only probe --repeat 3
tests/automation/qemu/compare --term bcon --only idle mixed cjkburst emojiburst --cycles 3
```

初回とキャッシュ利用時を分け、シェル起動・入力準備・フォント探索・GPU 初期化・最初の有効な画面の時刻を記録する。空シェル、混在出力後、履歴消去後に RSS と PSS を採取し、フォント、ドライバー、ヒープを分ける。[履歴とフォントの削減](performance.md#december-22-2026-memory-of-history-fonts-and-shaders)後の版で再測定し、初回スクロールや入力の悪化がないか確認する。

## 4. mpv の直接転送と共有メモリ

```sh
tests/automation/qemu/compare --term bcon --only play60 shm30 shm60 --require-playback
tests/automation/qemu/compare --term bcon --only hd60 fullhd60 shmhd60 shmfullhd60 av60
```

通常版の mpv のバージョンを記録し、番号付きフレームの欠落、表示間隔、音声とのずれ、mpv のドロップと bcon の共有メモリを開くエラーを別々に計測する。[共有名の再利用](performance.md#who-removes-the-shared-memory-name)が疑われる場合は送信側変更の対照試験を分ける。受信時点で既に消えたフレームを区別する。30 fps で120枚、60 fps で240枚の全数と順序を確認する。

## 5. 対応機器での直接表示・VRR・DMA-BUF

[DRM の計画 6〜8](roadmap.ja.md#全8件の実験順)を個別に実施。機器・ドライバー・コネクタ・対応形式を記録する。仮想 GPU での確認範囲は受け渡し、所有権と合成への復帰まで。

- 直接表示とプレーン合成は、IME・字幕・選択・回転の有無、重ね合わせの前後を通常合成と比較する。
- VRR は同じパネルで固定周期と切り替え、アイドル後の初回入力、ちらつき、発光までの p99 を測る。
- DMA-BUF は対応送信側を用意し、同じ映像でコピー数、アップロード、フレーム欠落と音声同期を比較する。
