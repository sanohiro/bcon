# Windows Terminal の実装から bcon に取り入れるもの

2026-12-19 調査 ・ [VT、入力、画像、シェル連携の詳細](windows-terminal-vt.ja.md) ・ [bcon の実験結果と再現コード](windows-terminal-probes.ja.md) ・ [他端末の調査](implementation-references.ja.md)

## 調査後の実装と計測

下表は調査時点の優先順位。7 項目をその後実装・試験した。検索は影響を受けた論理行以降を失効させ、次の移動時に再検索する。履歴と通常行で字形キャッシュを共有し、キー割り当ての構築を一本化した。Kitty の代替キーと [OSC 133 の出力コピー](configuration.ja.md#直前のコマンド出力をコピーする) も追加。部分描画は試験で全面描画と一致したため消去範囲を広げていない。350 分割のテストに応答列も加え、問い合わせだけで描画を要求しないことを別に検証した。

[GPU の追加比較](performance.md#windows-terminal-rendering-experiments)を経て、静止画像と重ならない連続行の部分描画と、llvmpipe で色が細かく変わる全画面の背景コピーを[実装した](performance.md#dense-backgrounds-and-multiline-preview-edits)。アトラスの一律拡大は見送った。

## 調査時の優先順位

| 順 | 判断 | 根拠 | 実装の完了条件 |
|---|---|---|---|
| 1 | 検索結果が古くなったことを検出する | 検索後の CR 上書きで、消えた文字の位置が一致扱いのまま残った | 消えた文字を選択せず、毎回の出力で全履歴を再検索しない |
| 2 | 履歴表示でも行のシェーピングを保つ | 1 行でも遡ると表示全体の行整形が外れる。Fira Code で文字の並びによるグリフ差を確認 | 同一行の移動前後で字形が一致し、圧縮した履歴を一括展開しない |
| 3 | Kitty キーボードの代替キー情報を実装する | フラグ 4 の有無で Shift+A の送信結果が同じ | 配列を区別し、通常入力と IME、アプリへのパススルーを壊さない |
| 4 | 部分描画と全面描画の差分試験を追加する | WT は行からはみ出した旧・新両方の画素範囲を記録。bcon は行単位の消去が基本 | 消した文字の残像と隣の行の欠けを検出できる。実際に差が出た箇所だけ直す |
| 5 | キー設定の組み立てを共通化する | 起動・再読込に同じ対応表がある | 検査、一覧、起動、再読込で同じ割り当てになる |
| 6 | VT の読み取り境界と副作用をまとめて試験する | 350 通りの二分で比較対象は一致。応答・提示回数は独立に検証する必要あり | 同じ出力なら返答のバイト列と順序も一致し、照会だけの描画はゼロ |
| 7 | OSC 133 から出力範囲を選択する | 既存のプロンプト移動を発展させられる | 同じ行のコマンド、折り返し、履歴欠落でも余計な部分をコピーしない |

GPU についてはアトラス容量、静止画像を含む画面の再描画時間、背景の描画時間を計測した。常設キャッシュや描画スレッドを増やす判断は保留する。過去の bcon の計測で逆効果だった案は後述する。

### 対象と確度

- **W** は [microsoft/terminal 開発版 78f1c0d](https://github.com/microsoft/terminal/tree/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src)、**V** は [公開版 v1.25.3521.0](https://github.com/microsoft/terminal/releases/tag/v1.25.3521.0) の 7468f07、**B** は [sanohiro/bcon ebd7d4c](https://github.com/sanohiro/bcon/tree/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src)。出典は比較したコミットの行に固定した。
- 2 版間で `AtlasEngine.cpp`、`BackendD3D.cpp`、`terminalInput.cpp` の内容は同じ。フォント設定、バッファ管理、パーサなどには差がある。特に OSC 7 は [版別に確認](windows-terminal-vt.ja.md)。開発版にあるコードが全製品構成で有効とは限らない。
- 主対象は Windows Terminal の制御層、共通のコンソール実装、描画エンジン、VT 入出力、接続・設定・ペインと試験。Windows 固有のインストーラ、OS のコンソール API 全体、配布やストア、全 UI 操作の網羅検証は範囲外。
- [公開版の高 CPU 使用率の修正](https://github.com/microsoft/terminal/pull/21063) はコンソール引き継ぎ後の Win32 入力処理に関するもの。AtlasEngine の高速化には数えない。
- 実行したのは Linux 上の bcon 内部実験。Windows Terminal、DirectWrite、D3D の実機速度や見た目は未測定。既存の性能記録の D3D12 は bcon の GL 実験環境を指す。WT の D3D11 と速度順位は付けられない。

## 1. 誰が状態を持ち、いつ描画するか

| 境界 | Windows Terminal | bcon で守ること |
|---|---|---|
| 接続 → 制御 | ConptyConnection で文字列化し ControlCore がモデルをロックして渡す。[W・ConptyConnection.cpp L743–845](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalConnection/ConptyConnection.cpp#L743-L845) [W・ControlCore.cpp L2410–2440](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalControl/ControlCore.cpp#L2410-L2440) | Linux PTY は UTF-8 の途中で切れる。読み込み量と処理予算を分離し、書き込みと入力の機会を維持。[B・mod.rs L1259–1331](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L1259-L1331) |
| 制御 → 端末 | StateMachine が構文、OutputStateMachineEngine が命令、AdaptDispatch がモードと行の変更を担う。[W・stateMachine.cpp L1983–2040](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/parser/stateMachine.cpp#L1983-L2040) [W・OutputStateMachineEngine.cpp L411–463](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/parser/OutputStateMachineEngine.cpp#L411-L463) [W・adaptDispatch.cpp L100–208](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/adapter/adaptDispatch.cpp#L100-L208) | VTE、独自の制御文字列処理、Grid を維持。速い経路と通常経路の結果を照合。[B・mod.rs L4053–4098](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L4053-L4098) |
| 行 → 描画 | Renderer がタイマー、表示範囲、スクロール、旧カーソル・旧 IME、新カーソル・新 IME の順に確認。ロック中に各エンジンに渡し、外して Present。[W・renderer.cpp L428–495](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/base/renderer.cpp#L428-L495) | 入力中に表示待ちが長引く場合は、まず待ちの内訳を見る。描画データに PTY の可変参照を残したまま別スレッド化しない |
| 描画 → 提示 | AtlasEngine は設定変更と無効範囲を整理し、バックエンドが描く。DXGI の待ちと提示は別工程。[W・AtlasEngine.cpp L58–160](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L58-L160) [W・AtlasEngine.r.cpp L448–539](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.r.cpp#L448-L539) | bcon は保持 FBO、直接描画、画像の再利用、DRM 提示が別経路。文字が変わらない場合も前のバッファの有効性を確認。[B・main.rs L5466–5598](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5466-L5598) [B・scanout.rs L395–468](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/drm/scanout.rs#L395-L468) |
| 別の利用者 | UI Automation も描画通知の受け手になり、新規出力をためて Present で通知。[W・UiaRenderer.cpp L147–183](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/uia/UiaRenderer.cpp#L147-L183) [W・UiaRenderer.cpp L220–261](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/uia/UiaRenderer.cpp#L220-L261) | 将来の読み上げやテスト用観測はテキスト更新を直接受ける。点滅、再描画、スクロールコピーを新しい読み上げ対象にしない |

関連する WT の設計図は [AtlasEngine README](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/README.md)。ソース上で特に重要なのは、**端末の変更、行整形のやり直し、GPU が描く量、画面に提示する範囲はすべて別**という点だ。WT の D3D 側は整形データを再利用しながら行全体を走査する。Present1 の矩形が小さくても CPU の全行走査や描画命令まで同じ割合で減るとは言えない。[W・BackendD3D.cpp L1108–1236](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1108-L1236)

## 2. テキスト、フォント、選択

### セル幅を決めるまで

WT は UTF-16 テキストと列オフセットで文字と列を相互変換し、属性は連続範囲で管理する。幅の扱いには書記素、wcswidth、従来コンソールの分岐と曖昧幅の設定がある。文字列を前後からたどる処理も分かれる。[W・Row.cpp L83–164](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/Row.cpp#L83-L164) [W・Row.cpp L544–594](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/Row.cpp#L544-L594) [W・Row.cpp L674–734](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/Row.cpp#L674-L734) [W・CodepointWidthDetector.cpp L777–825](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/types/CodepointWidthDetector.cpp#L777-L825) [W・CodepointWidthDetector.cpp L1000–1029](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/types/CodepointWidthDetector.cpp#L1000-L1029) [W・CodepointWidthDetector.cpp L1258–1269](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/types/CodepointWidthDetector.cpp#L1258-L1269)

bcon は書記素を含むセル、継続セル、簡易表現の行を使い分ける。行の一部を上書きするときやコピーの左右端では継続セルを独立した文字として扱えない。幅判定のモードを増やすと、アプリ側と異なるカーソル列を計算する組み合わせも増える。優先するのは移動・選択・検索・折り返しを同じ列規則で往復する試験。[B・grid.rs L534–622](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L534-L622) [B・grid.rs L778–823](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L778-L823) [B・mod.rs L2778–2845](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L2778-L2845) [W・TerminalSelection.cpp L49–140](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalCore/TerminalSelection.cpp#L49-L140)

試験文は日本語の濁点結合、VS15/16、国旗、家族の ZWJ、肌色、曖昧幅記号、罫線、アイコンを混ぜる。右端に 1 列だけ残す場合と、全角後半セルから選択を始める場合を加える。描画幅、コピー結果、CPR を同時に確認する。グリフのピクセル幅を端末の論理幅の根拠にしない。

### 行の整形とフォールバック

1. WT はフォントの実寸、セル、ベースライン等を解決する。近隣フォントのコレクションを再利用し、ズーム時に毎回収集しない。[W・AtlasEngine.api.cpp L729–905](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.api.cpp#L729-L905) [W・AtlasEngine.api.cpp L906–935](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.api.cpp#L906-L935)
2. 行を貯め、通常の文字と内蔵グリフを分け、対応フォントと複雑さで経路を選ぶ。簡単な部分は複雑な解析を省く。[W・AtlasEngine.cpp L820–965](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L820-L965) [W・AtlasEngine.cpp L987–1039](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L987-L1039)
3. 複雑な部分ではクラスタごとにセルの期待幅とグリフの総送りを求め、差を最後のグリフに足す。内部の位置関係を残して次のセルに揃える。代替文字の処理も別。[W・AtlasEngine.cpp L1040–1208](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L1040-L1208)
4. bcon の通常行は rustybuzz のクラスタを列に戻し、列ごとにグリフ ID と占有幅を記録する。同一クラスタの複数グリフをすべて保持する表現ではない。複数コードポイントのセルは別経路でも処理する。複雑な文字が欠ける場合はその区間だけ複数グリフと位置を持たせる試作が候補。全面的な双方向組版の解決は別課題。[B・shaper.rs L229–280](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/shaper.rs#L229-L280) [B・lcd_atlas.rs L859–919](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/lcd_atlas.rs#L859-L919) [B・main.rs L7122–7178](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L7122-L7178)
5. フォールバック探索は bcon にもキャッシュと上限がある。追加計測はフォント探索回数、同じ欠字の再探索、太字・斜体の初回使用、サイズ変更後の初フレームに絞る。[B・lcd_atlas.rs L328–426](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/lcd_atlas.rs#L328-L426)

### 1 行遡っても表示を保つ

WT は整形済みの行の参照をスクロール量に合わせて並べ替え、古い画素範囲の座標も移す。bcon は既に文字と幅をキーにする二世代キャッシュと短区間キャッシュを持つ。一方、`scroll_offset > 0` では plain 行と行整形をともに省く。履歴に入っていない画面下部の行も対象になる。[W・AtlasEngine.cpp L162–229](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L162-L229) [B・shaper.rs L101–160](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/shaper.rs#L101-L160) [B・shaper.rs L186–228](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/shaper.rs#L186-L228) [B・main.rs L6132–6174](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L6132-L6174)

**最小の変更案**　画面行と履歴行の両方から、同じ整形用の行を借りられるようにする。ASCII とセル列を区別し、通常画面のキャッシュを共有する。太字や不可視、結合列の区切りも共通にする。選択や検索の色と atlas 座標は整形結果に持たせない。履歴の圧縮行を展開したまま保持し続けないようにする。[B・mod.rs L3114–3139](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L3114-L3139) [B・grid.rs L2885–2955](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L2885-L2955) [B・shaper.rs L16–49](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/shaper.rs#L16-L49)

**検証**　Fira Code で `-> != == => <=`、斜体、全角、検索色を同じ画面に置く。1 行、半画面、全画面遡り、同じ内容を同じ位置に合わせて差分を取る。小数スクロールの途中はサンプリングが変わるので、まず停止時を比較する。幅変更、ズーム、履歴追い出し、別ペイン、フォント再読み込みも含める。[行整形の実測](windows-terminal-probes.ja.md) は調査を進める根拠であり、描画全体の改善量ではない。

### はみ出し、色、カーソル

- **横方向**　WT は大きく隣に出た文字を色境界で分ける。bcon にも選択色などをまたぐ LCD グリフの分割と、アイコンの余白判定がある。隣に色が違うセルがあるだけですべての文字を分割すると描画命令が増える。[W・BackendD3D.cpp L324–349](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L324-L349) [W・BackendD3D.cpp L1247–1326](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1247-L1326) [B・lcd_renderer_instanced.rs L430–484](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/lcd_renderer_instanced.rs#L430-L484) [B・main.rs L7098–7119](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L7098-L7119) [B・main.rs L7178–7214](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L7178-L7214)
- **縦方向**　WT は消去前の行に残る上下端を無効範囲に加え、新しい描画でも上端・下端を更新する。bcon の FBO は連続した dirty 行をまとめて行高単位で消す。上の行から伸びる字の下部を消した場合、上の行からも描き直す必要がある。逆に古い字を消した範囲に別の字があればそれも復元する。[W・AtlasEngine.cpp L231–262](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L231-L262) [W・BackendD3D.cpp L1175–1236](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1175-L1236) [B・main.rs L5794–5836](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5794-L5836)
- **試験を先に行う**　大きなアクセント、下線、下に長い字、異なるフォント、絵文字を隣接行に配置して一方だけを変更・削除する。カーソル移動、点滅、選択解除、IME の旧位置、分割境界、画面回転も追加。全面再描画とのピクセル差が出たら旧・新範囲の和を使い、交差する行を復元する。単純に常時上下 1 行を足すと通常入力の仕事が増え、長いはみ出しには不足する。[W・BackendD3D.cpp L1947–2020](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1947-L2020) [B・main.rs L333–380](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L333-L380) [B・main.rs L8373–8430](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L8373-L8430)

## 3. GPU、描画量、電力

### D3D の実際の処理と移植判断

| 処理 | WT の仕組み | bcon での判断 |
|---|---|---|
| 設定更新 | 世代番号で変更を検知し、フォントと描画先の変更を処理。[W・generational.h L8–51](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/inc/til/generational.h#L8-L51) [W・AtlasEngine.cpp L703–782](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L703-L782) | 画像の revision や有効な FBO の識別を活用する。フォント変更、色変更、選択だけの変更を同じ失効範囲にしない |
| スクロール | 行参照を移し、3 面の色データは移動前に比較して異なる場合だけコピーと世代更新。[W・AtlasEngine.cpp L162–229](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.cpp#L162-L229) | bcon は FBO の行コピー、カラー記号の再描画、dirty が多い場合の打ち切りを実装済み。全行の比較を追加する帯域コストにも注意。[B・grid.rs L1678–1705](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L1678-L1705) [B・fbo.rs L212–229](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/fbo.rs#L212-L229) |
| 背景 | セル単位の色テクスチャを変更世代だけ転送し、画面大の矩形で引く。変更時は行ピッチを考慮して面を転送。[W・BackendD3D.cpp L1072–1107](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1072-L1107) [W・shader_ps.hlsl L20–51](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/shader_ps.hlsl#L20-L51) | 単色や疎な変更では既存の背景矩形が有利になり得る。llvmpipe の密な色付き画面に限定して採用。画像や選択がある場合は矩形で描く。[B・main.rs L5890–6007](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5890-L6007) |
| バッチ | 小さい整数の位置・サイズ・UV・色を持つインスタンスを WRITE_DISCARD で送り、索引付きでまとめて描く。[W・BackendD3D.h L86–103](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.h#L86-L103) [W・BackendD3D.cpp L958–1057](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L958-L1057) | bcon は小数座標、線形色、背景、LCD 混合率を保持。半テクセル UV 圧縮は採用済み。後述の実測から追加の一律圧縮は見送り。[B・lcd_renderer_instanced.rs L810–859](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/lcd_renderer_instanced.rs#L810-L859) |
| 文字品質 | グレースケール、ClearType、色付き、内蔵文字や装飾を分岐。前景の明るさ、コントラスト、ガンマ、色ごとの混合重みを使う。[W・shader_ps.hlsl L31–188](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/shader_ps.hlsl#L31-L188) | GLES の LCD 混合は背景も必要。明暗両方、RGB/BGR、回転、灰色、画像上で比較する。DirectWrite 用係数は持ち込まない。[B・lcd_renderer_instanced.rs L66–162](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/lcd_renderer_instanced.rs#L66-L162) |
| 内蔵字形 | 罫線等を専用生成し、D2D にも専用経路がある。[W・BackendD3D.cpp L1582–1648](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1582-L1648) [W・BackendD2D.cpp L346–388](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD2D.cpp#L346-L388) | bcon の罫線、点字、Powerline、アイコンは欠けや継ぎ目が出る字だけ対象。太さ、セル間隙、小数座標を比較する |
| 描画先と復帰 | アダプタ、WARP、機能レベルに応じたバックエンド選択、フレーム待ち、Present1 の矩形・スクロールヒント。失敗時の Present 再試行にはビルド条件あり。[W・AtlasEngine.r.cpp L171–304](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.r.cpp#L171-L304) [W・AtlasEngine.r.cpp L448–539](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.r.cpp#L448-L539) [W・features.xml L61–70](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/features.xml#L61-L70) | EGL の buffer age と KMS の flip 完了で判断。無効な過去バッファ、出力変更、VT 復帰では全面更新。DXGI の待ち時間を直輸入しない。[B・fbo.rs L328–355](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/fbo.rs#L328-L355) [B・scanout.rs L574–610](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/drm/scanout.rs#L574-L610) |
| 画像 | 行の画像に revision を持ち描画。[W・BackendD3D.cpp L1895–1946](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1895-L1946) | Kitty の画像 ID、複数配置、前後関係は維持。重なりのないテキスト行まで描き直すケースを先に測る。[B・image_renderer.rs L194–209](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/gpu/image_renderer.rs#L194-L209) [B・main.rs L5794–5807](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5794-L5807) |

### アトラスの満杯と再利用

WT の D3D は矩形パッカーが失敗すると、それまでの四角形を描いてからアトラスを再初期化して再試行する。目標面積は ASCII 95 字相当、現在の面積の 2 倍、描画先面積の 2 倍を目安にし、最小面積、デバイス上限、2 のべき乗、要求矩形の寸法で調整する。単純な固定上限や個別グリフの LRU ではない。[W・BackendD3D.cpp L752–825](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L752-L825) [W・BackendD3D.cpp L1706–1726](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L1706-L1726)

bcon の LCD は論理 2048²、GPU 側は必要な高さまで拡張する。通常は変更矩形だけ転送し、拡張時には以前の棚も再転送する。満杯になると描画ループで再利用し、再利用直後の再満杯では際限なく再描画を要求しないようにしている。**一画面分の異なる字形が容量を超える場合**を重点的に調べたい。現時点で表示欠落を実機確認したわけではない。[B・lcd_atlas.rs L24–31](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/lcd_atlas.rs#L24-L31) [B・lcd_atlas.rs L466–524](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/lcd_atlas.rs#L466-L524) [B・lcd_atlas.rs L1051–1088](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/lcd_atlas.rs#L1051-L1088) [B・emoji.rs L1657–1710](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/font/emoji.rs#L1657-L1710) [B・main.rs L5466–5473](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5466-L5473) [B・main.rs L8695–8701](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L8695-L8701)

1. 日本語の異なる字を順に流す場合と、一画面に固定して毎回同じ字を要求する場合を分ける。フォントサイズと解像度、絵文字、異なるスタイル、複数ペインを変える。
2. 要求数、固有グリフ数、使用面積、収納失敗、再利用、同じ字の再生成、転送量、未描画の数を LCD と絵文字別に取る。欠字・フォールバック失敗と収納失敗を区別する。
3. 実害がある場合は、現行、上限付きの追加ページ、バッチ途中の描画確定を比較する。途中確定には古い UV の参照が残らないこと、背景・選択・画像の描画順、保持 FBO、別ペインへの影響の検証が必要。メモリを一律に倍増させない。

### 背景テクスチャの適用条件

240×70 セルの RGBA8 は 67,200 バイトで、56 バイトの矩形インスタンス 1,200 個分に相当する。実装では行内の同色を結合した後も矩形が 2,048 個以上あり、かつセル数の半分以上ある場合に限り、全セルを不透明な色で埋められるか確認する。llvmpipe ではセルごとの色を最近傍補間で拡大する。D3D12 では変換と転送を含めると安定した短縮が見られなかった。部分更新、分割、回転、画像、選択、波線の下線、Powerline の切れ目などがある画面では従来の描画順を保つ。

### 既存実験を踏まえた見送り

[以前の bcon の実測](performance.md#L4862-L4877) と [個別方式の比較](performance.md#L4918-L4927) を再確認した。これらは今回の測定とは別。

| 案 | 観測と判断 |
|---|---|
| インスタンスの追加圧縮 | 64 → 56 バイトを採用済み。32 バイト化は 3,600 字で D3D12 が 0.43 → 2.92 ms、llvmpipe が 3.45 → 3.48 ms。見送り |
| 静的行の GPU 命令を保持 | llvmpipe で全描画 2,751 µs、命令再利用 2,743 µs、保持画素 872 µs。FBO を優先 |
| バッチの前半を強制送出 | D3D12 は 393 → 690 µs、llvmpipe は 2.78 → 3.65 ms。通常フレームでの強制 flush は見送り |
| アトラスの変更矩形 | llvmpipe の転送完了 p50 は 43.5 → 1.1 µs。採用済み。再実装不要 |
| 画面エフェクト | WT はカスタムシェーダと連続描画の経路を持つ。アイドル時の低負荷を重視し、常時描画の演出は見送り。[W・BackendD3D.cpp L212–249](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/BackendD3D.cpp#L212-L249) |

### レスポンスと表示待ち

WT は提示後に frame latency の待機オブジェクトと終了イベントを待つ。同じイベントを二度待たない。提示のない経路には 8 ms の待ちがあり、画面外の出力による空回りを抑える。キーを常に 8 ms 待つ実装ではない。[W・AtlasEngine.r.cpp L448–478](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/atlas/AtlasEngine.r.cpp#L448-L478) [W・renderer.cpp L242–352](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/renderer/base/renderer.cpp#L242-L352)

bcon は `BCON_LATENCY=1` で queue、send、echo、wait、render、swap、flip を分ける。この計測は入力後の最初の可視変化との対応であり、別の画像更新が先に出ることがある。単独の入力と大量出力中の操作を分け、PTY 往復のないローカル選択や履歴移動は入力イベントと画面上の変化を対応させて別測定する。[B・latency.rs L1–24](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/latency.rs#L1-L24) [B・latency.rs L120–230](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/latency.rs#L120-L230) [B・main.rs L5272–5365](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L5272-L5365)

## 4. 履歴、リフロー、検索

### 保存と位置の管理

WT は行本体、文字、列オフセットの領域を予約し、必要に応じてコミットする。循環時は最古行を初期化し、先頭のインデックスを進める。bcon は文字、属性の連続区間、必要になった行のセル展開を利用する。Windows の仮想メモリ予約方式に置き換える前に、空行、ASCII、全角、属性が毎セル変わる行それぞれで RSS と検索後の残留量を見る。[W・textBuffer.cpp L111–192](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/textBuffer.cpp#L111-L192) [W・textBuffer.cpp L811–836](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/textBuffer.cpp#L811-L836) [B・grid.rs L608–623](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L608-L623) [B・grid.rs L2753–2884](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L2753-L2884) [B・mod.rs L4808–4849](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L4808-L4849)

WT のサイズ変更は新バッファを構築し、リフローで得た位置情報、最終文字、カーソル、スクロール位置から表示範囲を再決定する。bcon にも追跡する位置を渡す経路がある。ここは [既存調査](implementation-references.ja.md) を継続する。[W・Terminal.cpp L299–486](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalCore/Terminal.cpp#L299-L486) [W・textBuffer.cpp L2796–2934](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/textBuffer.cpp#L2796-L2934) [B・mod.rs L1157–1228](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L1157-L1228) [B・grid.rs L4149–4279](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/grid.rs#L4149-L4279)

回帰試験では 80 → 41 → 80 列の往復中に、先頭の折り返し、全角を置くための余白、末尾空白、選択両端、コピー位置、検索中の一致、画像アンカー、プロンプトを記録する。履歴追い出しが起きる場合は残っている内容の位置だけ比較する。代替画面を経由し、通常画面に戻ったときの復元も確認する。

### 検索結果の寿命を分ける

WT の Search は検索文字列、フラグ、対象、バッファの変更 ID を照合する。ControlCore は古い結果を退避し、必要な場合だけ再検索し、前後のハイライトを再描画対象にする。ICU の UText アダプタを通じて行にアクセスし、一致位置を列へ戻す。[W・search.cpp L11–48](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/search.cpp#L11-L48) [W・ControlCore.cpp L1905–1953](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalControl/ControlCore.cpp#L1905-L1953) [W・UTextAdapter.cpp L384–433](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/UTextAdapter.cpp#L384-L433) [W・textBuffer.cpp L3145–3199](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/buffer/out/textBuffer.cpp#L3145-L3199)

bcon は折り返しを論理行として検索し、バイト位置からセルの区間を得る。長い正規表現対象には制限がある。一方、現在の `search_generation` は IME の入力先を識別する用途。出力処理では追い出された履歴を除くが、同じ行の文字変更までは検出しない。Enter は再検索し、n / N は保存済みの位置に移動する。[B・mod.rs L1306–1317](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L1306-L1317) [B・mod.rs L3239–3264](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L3239-L3264) [B・mod.rs L3430–3503](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/mod.rs#L3430-L3503) [B・main.rs L1183–1236](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L1183-L1236)

[実験](windows-terminal-probes.ja.md) で再現した問題に対する提案は次の通り。

1. 検索の入力先とは独立に、検索対象テキストの変更を記録する。通常の印字、上書き、消去、行移動、折り返し、代替画面、リサイズを対象にする。配色照会、点滅、カーソル移動だけでは変えない。dirty 行は描画後に消えるので変更の記録と兼用しない。
2. 内容が変わった範囲では古い強調を消す。最初は広めの失効を許す。次の n / N と Enter で結果が古ければ再評価し、直前の一致の位置と移動方向から再開する。失効で一致数がゼロになっても n が検索語の追加入力へ誤って切り替わらないよう、検索を一度実行した状態を別に持つ。
3. 新しい出力のたびに履歴全体を走査しない。長いログで移動が遅ければ、追記された論理行と直前の未完行からの再検索を試す。複数行の折り返し、正規表現アンカー、履歴追い出し、バッファ切り替え時は正確さを優先する。
4. 回帰条件は CR 置換後に存在しない一致が消え、追記で新しい一致へ移動でき、照会やカーソル点滅で再検索回数が増えないこと。大きい履歴でキー入力から移動までの p95 も取る。

## 5. 設定、ペイン、セッション

| 観点 | WT | bcon への適用 |
|---|---|---|
| 設定の更新 | ファイル変更をまとめて処理。初回失敗と再読込失敗を区別し、後者は旧設定を保つ。[W・AppLogic.cpp L133–156](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/AppLogic.cpp#L133-L156) [W・AppLogic.cpp L206–243](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/AppLogic.cpp#L206-L243) [W・AppLogic.cpp L349–404](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/AppLogic.cpp#L349-L404) | 失敗時の保持と診断は既にある。エディタの一時ファイル保存で通知が複数回になる場合にだけ、短い待ちと最終変更の再確認を検討。[B・mod.rs L1113–1133](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/config/mod.rs#L1113-L1133) [B・main.rs L3381–3408](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L3381-L3408) |
| キー定義 | ActionMap は継承、明示的な割り当て解除、キーと操作の逆引き、キャッシュ更新を管理。[W・ActionMap.cpp L550–645](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalSettingsModel/ActionMap.cpp#L550-L645) [W・ActionMap.cpp L795–914](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalSettingsModel/ActionMap.cpp#L795-L914) | 起動と再読込の対応表を型付きの構造体の生成にまとめる。空配列、複数候補、交換の前置キーと方向キー、表示切替キーを含める。既存の 3 プリセットを保持。[B・main.rs L1708–1754](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L1708-L1754) [B・main.rs L3404–3465](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/main.rs#L3404-L3465) [B・diagnostics.rs L81–179](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/config/diagnostics.rs#L81-L179) |
| ペイン | 分割木をたどり隣接ペインを求め、交換とサイズの調整を別操作として扱う。セル刻みのサイズ計算も持つ。[W・Pane.cpp L589–674](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/Pane.cpp#L589-L674) [W・Pane.cpp L852–955](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/Pane.cpp#L852-L955) [W・Pane.cpp L2535–2638](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/Pane.cpp#L2535-L2638) | bcon も木と ID がある。非対称な入れ子で移動と交換の相手が一致し、PTY と IME が ID に付随することを試す。端数は分割境界を揃え、隣の画素を消さない。[B・tab.rs L102–168](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/pane/tab.rs#L102-L168) [B・split_tree.rs L138–169](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/pane/split_tree.rs#L138-L169) [B・layout.rs L125–159](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/pane/layout.rs#L125-L159) |
| レイアウト保存 | ウィンドウの配置を再構築できる形で取り出す。[W・TerminalPage.cpp L2322–2391](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalApp/TerminalPage.cpp#L2322-L2391) | 必要になったら分割方向、比率、選択ペインだけを復元する。プロセス、ログイン、入力履歴の再開とは分ける。今回の優先度は低い |
| 接続終了 | 接続を閉じる処理、出力スレッドの終端、疑似コンソールの後処理がある。[W・ConptyConnection.cpp L673–713](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalConnection/ConptyConnection.cpp#L673-L713) [W・ConptyConnection.cpp L813–867](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/TerminalConnection/ConptyConnection.cpp#L813-L867) | bcon は子プロセスの終了、PTY の末尾、リーダーと reaper を個別に管理。出力が残る終了、満杯のリレー、ペイン閉鎖、VT 復帰を維持。[B・pty.rs L868–948](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/pty.rs#L868-L948) [B・pty.rs L1263–1328](https://github.com/sanohiro/bcon/blob/ebd7d4cdb8eaaf058dd7b78dbb84aa526240767d/src/terminal/pty.rs#L1263-L1328) |

設定はファイル → 検証済み設定 → 実行時の派生値 → 適用の順にする。変更の分類はそのまま反映できる操作、フォント・表示資源の再作成、再起動が必要な項目の 3 群で十分。競合検査の対象は bcon の割り当て同士。Emacs、Vim、tmux のユーザー設定の読み取りや競合なしの保証は含めない。

## 6. 試験と今後の調査の終点

WT の ConsoleBench のサイズ別入力 [W・main.cpp L67–114](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/tools/ConsoleBench/main.cpp#L67-L114)、RenderingTests の文字と属性 [W・main.cpp L91–180](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/tools/RenderingTests/main.cpp#L91-L180)、パーサの分割テスト [W・StateMachineTest.cpp L278–329](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/terminal/parser/ut_parser/StateMachineTest.cpp#L278-L329)、[TerminalCore のテスト群](https://github.com/microsoft/terminal/tree/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/cascadia/UnitTests_TerminalCore) はそれぞれ異なる層を検証する。Windows のコンソール API 呼び出し時間と Linux の PTY から表示完了までを同じグラフで比較しない。

| 調べる問題 | 与える負荷 | 採否に使う観測 |
|---|---|---|
| 文字と部分更新 | Fira Code、CJK、結合列、全角、混合背景、半透明画像、点滅 | 停止時の全面描画との差分、描画した行数、整形ヒット率 |
| アトラス | 冷間・温間・満杯、連続ズーム、異なる字形の固定画面と流れる画面 | 転送バイト、再生成、欠落、CPU と GPU のメモリ、表示完了 p95 |
| 入力応答 | 単独のエコー、裏ペインの大量出力、連続同期更新、選択ドラッグ、タッチパッド | イベントから flip までの p50/p95/p99、入力の順序、欠落、空提示数 |
| VT | 1 バイト、各二分点、実 read 相当、同一 read 内の複数フレーム | セル、モード、カーソル、応答バイトと順序、提示回数 |
| 履歴と検索 | 上書き、追記、履歴上限、横幅往復、折り返し正規表現 | コピー内容、移動先、検索回数、RSS、操作の最悪時間 |
| 管理と復帰 | 不正な設定から修正、連続保存、ペイン交換、終了直前の大量出力、画面切替 | 旧設定保持、同一 ID、未読末尾、最初の表示、アイドル時の wakeup |

実装段階では [bcon の自動試験手順](../tests/automation/README.md) に沿って、機能比較と性能計測を分離し、実機の DRM、内蔵 GPU、ソフトウェア描画で逆転がないか確認する。端末の画像と生データを保持する。長時間の実測なしに p99 の改善を断言しない。

**再調査を始める条件**　異なる字形、残像、入力の欠落などが特定できたときは該当節のソースと試験から再開する。WT の更新時には次の差分だけをまず確認する。設定の既定値と feature の切り替えも対象にする。既に見送った最適化は、対象ドライバや支配的な処理が変わった時に限って再測定する。

```bash
# Run in a microsoft/terminal checkout with both revisions available.
base=78f1c0da18efc3c958f8ad6845db5913bb6751a3
git diff --stat v1.25.3521.0 "$base" -- src
git diff --stat "$base" HEAD -- src/renderer src/buffer src/terminal \
    src/types src/inc/til src/features.xml src/cascadia/TerminalCore \
    src/cascadia/TerminalControl src/cascadia/TerminalConnection \
    src/cascadia/TerminalSettingsModel src/cascadia/TerminalApp
```
