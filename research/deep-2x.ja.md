# OSS の実装を追った追加検証

[候補一覧](reading-list.ja.md) と [直前の比較](structure-2x.ja.md) から、
既に試した定数や処理単体の変更を避け、処理間で受け渡すデータを追った。
基準は 2db9058。以下は Apple M1、Linux ARM64 の release テストを
Parallels Ubuntu の CPU 1 に固定して実行。各節で A は対照、B は試作。

## 1. 折り返し行の列対応表を遅らせる案は不採用

[ripgrep の find_by_line_fast](https://github.com/BurntSushi/ripgrep/blob/master/crates/searcher/src/searcher/core.rs#L463)
は候補の位置から必要な行を特定し、確定済みなら再照合を省く。
[Konsole の CompactHistoryScroll](https://github.com/KDE/konsole/blob/master/src/history/compact/CompactHistoryScroll.cpp)
は行境界をセルと別に持ち、古い行を捨てた分だけ基準をずらす。
bcon は行ごとのバイト位置を既に持つが、折り返す ASCII 行にもバイトごとに
開始列と終了列を書き込む。試作は行開始位置との差で列を求め、混在行の到着時か
8 KiB を超えた途中破棄の前に既存の表へ復帰した。

bench_search_rows、2 万行、31 回の中央値を ABBA BAAB で比較。
折り返し PASS で 1.59 → 3.71 ms とばらついたため、順番を反転して 2 周追加。
追加各 8 回の中央値は折り返しで未一致 0.61 → 0.42、PASS 1.47 → 1.31、
正規表現 ^PASS 0.87 → 0.69 ms。一方で日本語混在の PASS は 1.83 → 1.99、
^PASS は 2.12 → 2.66 ms。レビューでは退避した行の列復元、再開、
混在行への移行と長い行の部分破棄を確認。単体 815 件、CLI 2 件成功。
混在行の負担と状態管理が増すので戻した。
