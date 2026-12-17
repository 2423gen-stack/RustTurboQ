# RustTurboQ (`rust-turboq`)

**🇯🇵 日本語** | **[🇬🇧 English](README.en.md)**

公式 `rustc` / `cargo` の互換性・安全性を 100% 維持したまま、**意味等価ビルドキャッシュ ＋ 並走負荷連動 CGU 調停 ＋ 高速リンカ自動注入 ＋ エラー時 Human/AI 診断パッチ** を単一バイナリで提供するドロップイン `RUSTC_WRAPPER` アクセラレーターです。

---

## 最短 1 分での導入方法

### 1. インストール
```bash
cargo install --git https://github.com/2423gen-stack/RustTurboQ.git
```
（`~/.cargo/bin/turboq-wrapper` に単一バイナリがインストールされます）

### 2. 有効化（どちらかを選択）

**A. 単発のコマンドで試す**
```bash
RUSTC_WRAPPER="turboq-wrapper" cargo build --release
RUSTC_WRAPPER="turboq-wrapper" cargo clippy --all-targets -- -D warnings
```

**B. マシン全体のデフォルトにする（推奨: `~/.cargo/config.toml` に追記）**
```toml
[build]
rustc-wrapper = "turboq-wrapper"
```

**C. 配布用の超軽量バイナリを出力する（GUI / ゲーム配布向け）**
```bash
RUSTC_WRAPPER="turboq-wrapper" TURBOQ_STRIP=symbols TURBOQ_COMPACT=1 cargo build --release
```

---

## 既存コンパイラ・キャッシュツールとの比較

### 1. 実測ビルド速度・バイナリサイズ比較（標準 `rustc` 対比）

測定環境: Linux x86_64 (16 threads) / `rustc 1.94.1` / `mold`
- **Cold**: 初回ビルド（共有キャッシュ未生成。動的 CGU 調停・パイプライン維持・リンカ最適化のみの純粋効果）
- **Warm**: キャッシュヒット時（`cargo clean` 後や別プロジェクト間での同一外部依存クレート再利用時）

| 対象プロジェクト / ビルド条件 | 標準 `rustc` | `RustTurboQ` (Cold) | **`RustTurboQ` (Warm)** | 標準 `rustc` 比 |
| :--- | :---: | :---: | :---: | :--- |
| **5-crate Workspace (`Clean Dev`)** | 4.78 s | 5.21 s | **1.07 s** | **4.47倍 高速** |
| **GUI App (`eframe 0.31`, `Clean Dev`)** | 29.58 s | 31.84 s | **5.95 s** | **4.98倍 高速** |
| **GUI App (`eframe 0.31`, `Incremental Dev`)** | 1.07 s | **0.92 s** | **0.92 s** | **サブ秒達成** |
| **GUI App (`eframe 0.31`, `Clean Release`)** | 52.37 s | **45.64 s** | **8.75 s** | **5.98倍 高速 (Cold ▼12.9%)** |
| **Release バイナリサイズ (`STRIP=symbols` + `COMPACT=1`)** | 13.88 MB | **9.29 MB** | **9.46 MB** | **▼33.1% 削減** |

### 2. 機能アプローチ比較（標準 `rustc` / `sccache` / `RustTurboQ`）

| 機能・特性 | 標準 `rustc` | `sccache` | **`RustTurboQ`** |
| :--- | :---: | :---: | :---: |
| **導入の手軽さ** | 標準 | 単一バイナリ | **単一バイナリ（外部依存クレート `serde` のみ）** |
| **依存クレートのキャッシュ条件** | なし（プロジェクト内のみ） | 生ソース・フラグの完全一致ハッシュ | **意味等価指紋（非docコメント・空白変更に不変、`OUT_DIR` 検証付）** |
| **並走ジョブ数に応じた動的 CGU 調停** | 固定（高並列時に単相化重複） | なし | **あり（高並列時は `CGU=1` に絞り、終盤単一クレートで全コア開放）** |
| **高速リンカ (`mold`/`lld`) 安全自動注入** | 手動設定が必要 | なし | **あり（ネイティブ Linux のみ自動適用、Wasm/組込は自動保護）** |
| **`cargo clippy` / `miri` / `rustdoc` 透過** | 標準 | 対応 | **完全透過パススルー（キャッシュ・フラグ干渉ゼロ）** |
| **エラー時の診断拡張** | 標準エラー出力のみ | なし | **標準出力 ＋ 人間向け解説 ＋ AI/LLM 自動修復用 JSON パッチ** |

---

## 仕組みの要点（5層パイプライン）

1. **外部ドライバ完全透過 (`lib.rs`)**: `clippy-driver` や `miri` 等の呼び出しを即座に判別し、無改変で委譲します。
2. **意味等価ゲート指紋キャッシュ (`gate_cache.rs`)**: Qutrit（3値基底: 構造 / 演算子 / 識別子・リテラル）に着想を得た 256-bit 指紋と `build.rs`（`OUT_DIR`）生成物を照合し、ヒット時は `rustc` 起動ゼロ（ハードリンク）で復元します。
3. **負荷連動・動的 CGU 調停 (`load_annealer.rs` / `cgu_optimizer.rs`)**: 同時稼働中の `rustc` プロセス数を計測し、スレッド飽和による重複単相化とコンテキストスイッチ過負荷を抑制します。
4. **安全リンカ＆デバッグ分割注入 (`linker_boost.rs`)**: ホスト Linux ネイティブ環境で `mold` / `lld` と `-C split-debuginfo=unpacked` を安全に自動適用します（クロスビルドや組み込み `--target`、ユーザー明示指定は上書きしません）。
5. **非ブロッキング中継 ＆ Dual Injection 診断 (`stream_exec.rs` / `diag.rs`)**: Cargo の Pipelined Compilation（`.rmeta` 先行通知）を阻害せずリアルタイム出力し、コンパイル失敗時のみ末尾へ人間向けヒントと AI 自動修復用の JSON Quick Patch を追記します。

詳細なアーキテクチャと運用ガイドは [SPECIFICATION.md](SPECIFICATION.md) および [USAGE_AND_SPEC.md](USAGE_AND_SPEC.md) を参照してください。

---

## 主な環境変数オプション

| 環境変数 | 指定値 | 説明 |
| :--- | :--- | :--- |
| `RUSTC_WRAPPER` | `turboq-wrapper` | Cargo のコンパイララッパーとして有効化 |
| `TURBOQ_CACHE_DIR` | パス | 共有キャッシュ保存先（既定: `~/.cache/turboq/v2_gate_cache`） |
| `TURBOQ_NO_CACHE` | `1` | ゲート指紋キャッシュを無効化 |
| `TURBOQ_NO_LINKER_BOOST` | `1` | `mold` / `lld` および `split-debuginfo` の自動注入を無効化 |
| `TURBOQ_STRIP` | `symbols` / `debuginfo` / `none` | リリースバイナリのストリップ水準を制御 |
| `TURBOQ_COMPACT` | `1` | リリース時の LLVM `inline-threshold` を `100` に抑えバイナリを小型化 |
| `TURBOQ_DISABLE_CGU` | `1` | CGU/フラグ最適化を無効化し、透過＋エラー診断のみ有効化 |
| `TURBOQ_TRACE` | `1` | `[TurboQ:GateCache]` / `[TurboQ:CGU]` の稼働トレースを表示 |

---

## 開発・テスト実行

```bash
git clone https://github.com/2423gen-stack/RustTurboQ.git
cd RustTurboQ
RUSTC_WRAPPER="" cargo test --release
```

## ライセンス

[MIT License](LICENSE)
