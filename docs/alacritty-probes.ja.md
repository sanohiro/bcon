# Alacritty 調査の再現手順

[判断と検索計測](alacritty.ja.md) ・ [記録の差分、端末応答、描画要求](alacritty-vt.ja.md)

2026-12-19。Linux x86-64、Python 3.11 以降、各プロジェクトのビルド環境を使用する。bcon の測定基準は d7afa02。再生ツールは調査時に追加した。外部の出力記録やベンチ用の変更は配布バイナリに含めない。

## コアと表示セル

bcon のリポジトリ直下で実行する。調査用のクローンは新しいディレクトリに作る。依存クレートの取得にはネットワークが必要。

```bash
base="$PWD"
run=$(mktemp -d)
up="$run/alacritty"
probe="$base/tests/automation/alacritty_ref.py"
git clone https://github.com/alacritty/alacritty.git "$up"
git -C "$up" checkout --detach 3eb15387addf2861e07fbc02c3aa628725199333
git -C "$up" diff --stat v0.17.0 HEAD
cargo test --manifest-path "$up/Cargo.toml" --locked -p alacritty_terminal
cargo test --manifest-path "$up/Cargo.toml" --locked -p alacritty
CARGO_TARGET_DIR="$run/bcon-target" python3 "$probe" --checkout "$up"
cargo test --locked --bin bcon quer
```

ツールは bcon の src と Cargo ファイルを一時領域へコピーし、テスト専用の入口を追加してコンパイルする。通常ユーザーで実行する。記録をシェルへ入力せず、端末の出力処理に渡す。各行に試験名、項目ごとの相違セル数、最初の相違の行・列・期待値・実際値を出力する。相違は分析の対象なので終了コードだけで判断しない。バイト分割間の差は失敗として扱う。参照版のグリッド保存順とフラグ名を前提とし、上流の保存形式変更時は変換も見直す。

基準出力の末尾は `cases 45 cells 187962 all fields match 38 text matches 38 chunk invariant 45`。bcon 自身の既存の照会関連テストの中では特に `split_queries_return_once_in_order_without_damage`、`queries_and_deferred_attributes_leave_the_display_unchanged`、`color_queries_mixed_with_changes_still_request_a_frame` を確認する。

## 実端末での応答とイベント

調査では Xvfb の専用 DISPLAY を使った。X11 セッションで Alacritty と xterm を個別に起動する。Wayland が同居する環境ではログのバックエンドも確認する。`--cursor` は試験用ウィンドウ内で画面消去と通常・別画面の切り替えを行う。

```bash
cargo build --manifest-path "$up/Cargo.toml" --locked -p alacritty
app="$up/target/debug/alacritty"
"$app" --config-file /dev/null -o window.dimensions.columns=10 window.dimensions.lines=5 \
    -e python3 "$probe" --cursor "$run/alacritty.txt"
xterm -geometry 10x5 -e python3 "$probe" --cursor "$run/xterm.txt"
paste "$run/xterm.txt" "$run/alacritty.txt"
for q in none size color cursor; do
    "$app" --print-events --config-file /dev/null -o 'cursor.style.blinking="Never"' \
        -e python3 "$probe" --wake "$q" --replies "$run/$q.reply" >"$run/$q.events" 2>&1
    echo "$q"
    grep -c 'Terminal(Wakeup)' "$run/$q.events"
    grep -c 'RedrawRequested' "$run/$q.events"
    wc -l "$run/$q.reply"
done
```

別プロセスのフォーカス移動や露出イベントも数に影響する。試験中は触らず、無入力の対照を毎回取る。応答は読み取りごとに改行区切りで保存する。分割応答が疑われる場合は件数とともに内容を確認する。表示タイミングを測るときはイベントログを無効化する。

## 検索の対照実験

以下は製品コードを変更せずに同じデータを供給するためのテスト断片。bcon は作業用コピーの src/terminal/mod.rs の末尾、Alacritty は調査用クローンの alacritty_terminal/tests/bcon_search.rs に置く。クエリの前処理を含む範囲が異なるため、2 実装間の倍率は求めない。実測の関心点は bcon での一致数と確保量の関係、Alacritty での探索範囲の影響。

```bash
mkdir "$run/bcon"
cp -R src Cargo.toml Cargo.lock "$run/bcon/"
# Add the two Rust snippets to the respective scratch trees before running.
SHELL=/bin/sh CARGO_TARGET_DIR="$run/bcon-target" cargo test --release --locked \
    --manifest-path "$run/bcon/Cargo.toml" --bin bcon alacritty_bcon_search -- --nocapture
cargo test --manifest-path "$up/Cargo.toml" --release --locked \
    -p alacritty_terminal --test bcon_search -- --nocapture
```

### bcon

以下は圧縮後のコード。調査時の d7afa02 で比較する場合は、最後の `s.matches.allocated_bytes()` を `s.matches.capacity() * std::mem::size_of::<(usize, usize, usize, usize)>()` に置き換える。

```rust
#[test]
fn alacritty_bcon_search() {
    let mut t = Terminal::new(100, 37).unwrap();
    let row = "a".repeat(99) + "\r\n";
    for _ in 0..10000 {
        t.read_buf[..row.len()].copy_from_slice(row.as_bytes());
        t.pending_output = 0..row.len();
        while t.has_buffered_output() {
            t.process_pty_output(row.len()).unwrap();
        }
    }
    for (query, regex) in [("missing", false), ("a", false), ("a+", true)] {
        t.start_search();
        t.append_search_text(query);
        t.search.as_mut().unwrap().regex = regex;
        let mut times = vec![];
        for _ in 0..11 {
            let start = std::time::Instant::now();
            t.execute_search();
            times.push(start.elapsed());
        }
        let s = t.search.as_ref().unwrap();
        let first = times.remove(0);
        times.sort();
        eprintln!(
            "{query} first {first:?}, p50 {:?}, {} matches {} bytes",
            times[4],
            s.matches.len(),
            s.matches.allocated_bytes()
        );
        t.end_search();
    }
}

```

### Alacritty

```rust
use alacritty_terminal::{
    event::VoidListener,
    index::{Direction, Point, Side},
    term::{search::RegexSearch, test::TermSize, Config, Term},
    vte::ansi,
};
#[test]
fn next() {
    let mut t = Term::new(
        Config {
            scrolling_history: 10000,
            ..Default::default()
        },
        &TermSize::new(100, 37),
        VoidListener,
    );
    let mut p: ansi::Processor = ansi::Processor::new();
    let row = "a".repeat(99) + "\r\n";
    for _ in 0..10000 {
        p.advance(&mut t, row.as_bytes());
    }
    for (q, limit) in [
        ("missing", None),
        ("missing", Some(1000)),
        ("a", None),
        ("a+", None),
    ] {
        let mut re = RegexSearch::new(q).unwrap();
        let mut times = vec![];
        for _ in 0..11 {
            let start = std::time::Instant::now();
            let m = t.search_next(
                &mut re,
                Point::default(),
                Direction::Right,
                Side::Left,
                limit,
            );
            times.push(start.elapsed());
            assert_eq!(m.is_some(), q != "missing");
        }
        let first = times.remove(0);
        times.sort();
        eprintln!("{q} {limit:?} first {first:?}, lower median {:?}", times[4]);
    }
}

```
