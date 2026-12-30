# 2.x の履歴検索の検証

[候補一覧](reading-list.ja.md#履歴と検索)から、検索結果と操作を変えずに変換コストを減らす案を試す。

## 測定方法

Apple M1、Docker Linux ARM64、Rust 1.100.1。100 列 × 37 行、履歴上限 20,000 行。
`cargo test --locked --release --bin bcon bench_search_rows -- --ignored --nocapture`
で同期検索 31 回の中央値を取る。変更前後のテスト実行ファイルを保存し、
ABBA BAAB の順で各 4 回実行した中央値を ms で示す。
同じ実行ファイルの `bench_history_memory` と `bench_terminal_scroll` も直列に実行。
共有ホストの負荷で時間は変動する。検索時間は打鍵から表示までの遅延ではない。
物理画面、打鍵から表示までの p99、x86 は未検証。

## 1. 色とリンクが付いた ASCII 行のリテラル検索を採用

基準は 8563576。[ripgrep の find_by_line_fast](https://github.com/BurntSushi/ripgrep/blob/master/crates/searcher/src/searcher/core.rs)
が候補の判定と一致の確定を分ける点を参考にした。bcon の圧縮行のうち、
書式とリンクしか付かない行は全バイトの位置がそのまま列番号になる。
この場合は一致があっても列対応表を作る必要がない。

| 入力 | 検索語 | 変更前 | 変更後 |
| --- | --- | ---: | ---: |
| 色付き | missing | 7.25 | 0.65 |
| 色付き | PASS | 7.51 | 1.55 |
| 無装飾 | PASS | 1.24 | 1.27 |
| 日本語混在 | PASS | 7.50 | 7.72 |
| 折り返し | PASS | 9.76 | 9.25 |

一致数は全条件で同じ。混在行の missing は 6.11 → 7.18 ms と遅い回もあり、
他の入力での高速化は主張しない。別の日本語検索で RSS 増分は両方 1,024 KiB。
ANSI 1 万行投入の第 3 バッチは 4.24 → 4.21 ms。

レビューでは描画用の ascii() を変更せず、全角の折り返し余白と複数バイトの文字を除外し、
複数行の照合条件を保ったことを確認。重複一致とリンク境界をテストに追加した。
cargo test --locked は単体 809 件と CLI 2 件が成功。
Parallels Ubuntu ARM64 の tty8（1024×768、100 列 × 37 行、試験時のみリピート無効）で
2 万行出力後に aab を入力。装飾境界と右端で折り返す 2 件の強調表示を確認し、前後の PNG が一致した。
