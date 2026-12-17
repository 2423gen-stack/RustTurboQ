# RustTurboQ (`rust-turboq` v0.2.0) 運用仕様 ＆ 使い方ガイド

本ドキュメントは、`RustTurboQ`（バイナリ名: `turboq-wrapper`）の**一般開発者向けの汎用コンパイラとしての使い方**、**意味等価キャッシュ×動的CGU調停エンジンの制御方法**、**組み込み・クロスコンパイル対応**、および**GUI / ゲーム配布ビルド（`Rust + Iced` / `eframe` 等）やコード生成パイプラインへの組み込み仕様**をまとめたリファレンスである。

---

## 1. バイナリと v2 アーキテクチャ概要

- **配置パス例**: `/path/to/turboq-wrapper`（`cargo build --release` 後に生成される `target/release/turboq-wrapper`）
- **v2 デュアル量子高速化エンジン（5層統合）**:
  1. **ゲート式・3値（Qutrit `d=3`）意味等価ゲート指紋キャッシュ (`src/gate_cache.rs`)**:
     - 非 doc コメント・空白変更に対して完全不変、かつ演算子・リテラル・`build.rs`（`OUT_DIR` 生成物）変更に高感度な 256-bit Qutrit 意味指紋を算出。
     - 外部依存クレート（`lib` / `rlib` / `proc-macro`）が意味等価であれば、`rustc` および LLVM を一切起動せずハードリンクで **0ms 即時復元**（クリーンビルドを **約5〜6倍高速化**）。
  2. **アニーリング式・動的並走負荷連動 CGU 調停器 (`src/load_annealer.rs`)**:
     - `/dev/shm` 上のロックフリー実行スロット（`SlotPool`）で Cargo が同時起動中の `rustc` プロセス数 $K$ をリアルタイム計測。
     - 物理エネルギー関数 $E(c)$ の最小化により、高並列フェーズ（$K=16$）では外部クレートを `codegen-units=1` に自動収束させて **16倍のジェネリクス重複単相化爆発を根絶**し、終盤のボトルネック単一クレート（$K=1$）では全コア（`8〜16`）へ動的開放する。
     - プライマリパッケージの4次元球面 POCS 幾何学クラスタリング結果も `mtime` キャッシュで再走査を 0ms 化。
  3. **非ブロッキング透過ストリーミング実行 (`src/stream_exec.rs`)**:
     - `rustc` の `stdout` / `stderr` を行単位で即座に親 Cargo へ中継しつつ診断バッファへ複製することで、Cargo の **Pipelined Compilation（`.rmeta` 先行完了通知による後続クレート早期並列着火）** を100%維持。
  4. **高速リンカ ＆ デバッグ分割自動注入 (`src/linker_boost.rs`)**:
     - ホスト Linux ネイティブ環境で `mold`（または `lld`）を自動検出し `-C link-arg=-fuse-ld=mold` を注入。
     - デバッグリンク対象には `-C split-debuginfo=unpacked` を自動付与し、巨大 DWARF コピー負荷を排除（クロスコンパイル・Wasm・ベアメタル組み込み・明示リンカ指定時は完全保護）。
  5. **機密ゼロ漏洩・UDS 量子ソルバーブリッジ (`src/uds_solver.rs`, `scripts/quantum_bridge_daemon.py`)**:
     - ローカル専用 UNIX ドメインソケット（権限 `0600`）経由で、実機のゲート式（`GateEngine`）およびアニーリング式（`TernaryQuantumSolver`）と連携。デーモン未起動時は 0ms で内蔵純粋 Rust エンジンへ自動フォールバックし、完全ポータブル性を維持。

---

## 2. 一般利用（普段使いの汎用 Rust コンパイラとして）

### 2.1 一時的に `cargo` で使う
任意の Rust プロジェクトで `RUSTC_WRAPPER` を指定するだけで有効化される。

```bash
RUSTC_WRAPPER="/path/to/turboq-wrapper" cargo build
RUSTC_WRAPPER="/path/to/turboq-wrapper" cargo test
```

### 2.2 マシン全体のデフォルトコンパイラにする
`~/.cargo/config.toml` に以下を追記すると、すべての Rust プロジェクト（CLI / Web / GUI 等）で自動的に `TurboQ v2` と共有ゲートキャッシュが使われる。

```toml
[build]
rustc-wrapper = "/path/to/turboq-wrapper"
```

### 2.3 ローカル外部ソルバー UDS デーモンと接続する（任意・上級者向け）
ローカル環境で任意の外部制約検証ソルバー（環境変数 `TURBOQ_SOLVER_DIR` / `TURBOQ_GATE_SOLVER_DIR` で指定）を UDS 経由で接続する場合は、別ターミナルでブリッジデーモンを起動する。

```bash
python3 scripts/quantum_bridge_daemon.py
```

### 2.4 組み込み（`no_std` / ベアメタル）＆ Wasm 対応
`--target` に組み込み系トリプル（`thumbv*`, `riscv32*`, `avr*`, `msp430*`, `xtensa*`, `bpf*`, `*-none*`）や `wasm32-*` が指定された場合、ホスト専用フラグ（`-fuse-ld=mold`, `split-debuginfo`, `strip`）の注入を完全抑止し、フラッシュ容量保護向けの低 CGU（`1〜2`）で安全にビルドする。

---

## 3. 実機ベンチマーク結果（Standard `rustc` vs `TurboQ v1` vs `TurboQ v2`）

計測環境: Linux x86_64 16 threads (Ubuntu 22.04 LTS / `rustc 1.94.1` / `mold 1.0.3` / [scripts/bench_v1_vs_v2.sh](scripts/bench_v1_vs_v2.sh))

| 対象プロジェクト / ビルド条件 | 標準 `rustc` | `TurboQ v1` | `TurboQ v2` (Cold) | **`TurboQ v2` (Warm GateCache)** | 標準比 / v1比 改善率 |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`linux-keybridge` (5-crate Workspace) Clean Dev** | 4.778 s | 5.181 s | 5.209 s | **1.068 s** | **4.47倍高速 (v1比 4.85倍)** |
| **`ClipOn` (`eframe 0.31` GUI) Clean Dev** | 29.584 s | 33.602 s | 31.841 s | **5.945 s** | **4.98倍高速 (v1比 5.65倍)** |
| **`ClipOn` (`eframe 0.31` GUI) Incremental Dev** | 1.068 s | 1.144 s | **0.924 s** | **0.924 s** | **サブ秒達成 (v1比 ▼19.2%)** |
| **`ClipOn` (`eframe 0.31` GUI) Clean Release** | 52.373 s | 55.073 s | **45.635 s** | **8.751 s** | **5.98倍高速 (v1比 6.29倍)** |
| **`ClipOn` Release 出力バイナリサイズ** | 13.88 MB (`14,556,360 B`) | 10.27 MB (`10,766,760 B`) | **9.29 MB (`9,738,560 B`)** | **9.46 MB (`9,918,784 B`)** | **標準比 ▼33.1% 削減** |

---

## 4. GUI / ゲーム配布ビルド・コード生成パイプライン組み込み（`Rust + Iced` / `eframe` 等）

配布用の超軽量単一バイナリ生成および高速キャッシュビルドは、以下の環境変数で呼び出す。

```bash
RUSTC_WRAPPER="turboq-wrapper" \
TURBOQ_STRIP=symbols \
TURBOQ_COMPACT=1 \
cargo build --release
```

コンパイルエラー発生時は、標準エラー出力末尾に **「🌸 Gleam風アドバイス」** と **「🤖 LLM Context & Quick Patch (JSON)」** が自動注入されるため、AIコーディングエージェントや自動コード生成ツールが機械パースして即座に自動修復ループを回すことができる。

---

## 5. 環境変数オプション一覧

| 環境変数 | 指定値 | 挙動・用途 |
| :--- | :--- | :--- |
| `RUSTC_WRAPPER` | `.../bin/turboq-wrapper` | Cargo のコンパイラ呼び出しを TurboQ v2 経由にする |
| `TURBOQ_CACHE_DIR` | ディレクトリパス | Qutrit 意味等価ゲートキャッシュの保存先（既定: `~/.cache/turboq/v2_gate_cache`） |
| `TURBOQ_NO_CACHE` | `1` | ゲート指紋キャッシュを無効化する |
| `TURBOQ_RUNTIME_DIR` | ディレクトリパス | 並走スロット＆幾何学キャッシュ保存先（既定: `/dev/shm/turboq_v2_runtime`） |
| `TURBOQ_NO_LINKER_BOOST` | `1` | `mold` / `lld` および `split-debuginfo=unpacked` の自動注入を無効化する |
| `TURBOQ_QUANTUM_SOCK` | ソケットパス | UDS 量子ソルバーデーモンの接続先（既定: `/tmp/turboq_v2_quantum_<uid>.sock`） |
| `TURBOQ_STRIP` | `symbols` / `debuginfo` / `none` | リリースバイナリのストリップ水準を制御（配布時は `symbols` 推奨） |
| `TURBOQ_COMPACT` | `1` | リリース時の LLVM `inline-threshold` を `100` に抑え、バイナリサイズを極小化 |
| `TURBOQ_STRICT_OPT` | `1` | 外部依存クレートの `opt-level=3` ➔ `2` 高速化を無効化し、元の最適化レベルを維持 |
| `TURBOQ_TRACE` | `1` | `[TurboQ:GateCache]` および `[TurboQ:CGU]` の稼働トレースを出力 |
| `TURBOQ_DISABLE_CGU` | `1` | CGU/リンカ最適化を完全無効化し、純粋な透過＋診断エンジンとして動作 |

---

## 6. 品質保証エビデンス
- **全ユニット・E2E結合テスト (`cargo test --release`)**: 全テストスイート PASS（コンパイラ警告ゼロ）
- **大規模検証スイート (`tests/massive_50k_suite.rs`)**: **50,000 / 50,000 ケース PASS**
- **量子ソルバー数学的整合性検証 (`quantum_solver_bridge.py` & UDS 実機疎通)**: **SAT（応力 0.0000）**
