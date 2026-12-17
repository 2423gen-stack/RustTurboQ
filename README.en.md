# RustTurboQ (`rust-turboq`)

**[🇯🇵 日本語](README.md)** | **🇬🇧 English**

A lightweight, drop-in `RUSTC_WRAPPER` accelerator that preserves 100% of official `rustc` / `cargo` compatibility while delivering **semantic-equivalence build caching, load-aware dynamic CGU scheduling, safe fast-linker injection, and dual human/LLM error diagnostics** in a single binary.

---

## 1-Minute Quick Start

### 1. Install
```bash
cargo install --git https://github.com/2423gen-stack/RustTurboQ.git
```
*(Installs the standalone `turboq-wrapper` binary into `~/.cargo/bin/turboq-wrapper`.)*

### 2. Enable (Choose One)

**A. One-off command**
```bash
RUSTC_WRAPPER="turboq-wrapper" cargo build --release
RUSTC_WRAPPER="turboq-wrapper" cargo clippy --all-targets -- -D warnings
```

**B. Global default for all projects (Recommended: add to `~/.cargo/config.toml`)**
```toml
[build]
rustc-wrapper = "turboq-wrapper"
```

**C. Compact distribution build (for GUI / game binary distribution)**
```bash
RUSTC_WRAPPER="turboq-wrapper" TURBOQ_STRIP=symbols TURBOQ_COMPACT=1 cargo build --release
```

---

## Comparison with Stock `rustc` and Existing Tools

### 1. Measured Build Speed & Binary Size (vs. Stock `rustc`)

Test Environment: Linux x86_64 (16 threads) / `rustc 1.94.1` / `mold`
- **Cold**: First clean build with an empty cache (pure effect of dynamic CGU scheduling, pipelined streaming, and linker boost).
- **Warm**: Clean build with cache hits (rebuilding after `cargo clean` or sharing dependencies across workspaces).

| Target Project / Build Profile | Stock `rustc` | `RustTurboQ` (Cold) | **`RustTurboQ` (Warm)** | Improvement vs. Stock |
| :--- | :---: | :---: | :---: | :--- |
| **5-crate Workspace (`Clean Dev`)** | 4.78 s | 5.21 s | **1.07 s** | **4.47x faster** |
| **GUI App (`eframe 0.31`, `Clean Dev`)** | 29.58 s | 31.84 s | **5.95 s** | **4.98x faster** |
| **GUI App (`eframe 0.31`, `Incremental Dev`)** | 1.07 s | **0.92 s** | **0.92 s** | **Sub-second** |
| **GUI App (`eframe 0.31`, `Clean Release`)** | 52.37 s | **45.64 s** | **8.75 s** | **5.98x faster (Cold -12.9%)** |
| **Release Binary Size (`STRIP=symbols` + `COMPACT=1`)** | 13.88 MB | **9.29 MB** | **9.46 MB** | **-33.1% smaller** |

### 2. Feature Matrix (Stock `rustc` vs. `sccache` vs. `RustTurboQ`)

| Feature / Capability | Stock `rustc` | `sccache` | **`RustTurboQ`** |
| :--- | :---: | :---: | :---: |
| **Deployment Footprint** | Built-in | Single binary | **Single binary (minimal Rust deps: `serde` only)** |
| **Dependency Cache Keying** | Per-target dir only | Exact raw file/flag hash | **Semantic fingerprint (ignores non-doc comments & whitespace; validates `OUT_DIR`)** |
| **Load-Aware Dynamic CGU Tuning** | Static (causes duplicate monomorphization under high parallelism) | No | **Yes (`CGU=1` during heavy crate parallelism; expands to full cores for final bottlenecks)** |
| **Safe Native Linker Boost (`mold`/`lld`)** | Manual setup required | No | **Automatic on native Linux (auto-disabled on Wasm, bare-metal embedded, or user overrides)** |
| **`cargo clippy` / `miri` / `rustdoc` Support** | Native | Supported | **Zero-interference transparent passthrough** |
| **Compile Error Diagnostics** | Standard `rustc` output | Standard | **Standard output + friendly human hints + structured JSON Quick Patch for AI agents** |

---

## How It Works (5-Layer Pipeline)

1. **External Driver Passthrough (`lib.rs`)**: Automatically detects `clippy-driver`, `miri`, `rustdoc`, and other external drivers, delegating immediately without flag mutation or cache interference.
2. **Semantic Gate Cache (`gate_cache.rs`)**: Computes a 256-bit ternary-inspired token fingerprint (Structure / Operator / Symbol-or-Literal) combined with compiler version, normalized flags, and `build.rs` (`OUT_DIR`) outputs. On a hit, artifacts are restored via hard links in 0 ms without spawning `rustc` or LLVM.
3. **Load-Aware CGU Annealer (`load_annealer.rs` / `cgu_optimizer.rs`)**: Tracks active concurrent `rustc` processes via `/dev/shm` slots and dynamically chooses optimal `codegen-units` to eliminate thread thrashing and redundant generic monomorphization.
4. **Safe Linker & Split-Debuginfo Boost (`linker_boost.rs`)**: Injects `-fuse-ld=mold` (or `lld`) and `-C split-debuginfo=unpacked` only on native Linux targets when no custom linker or embedded/cross `--target` is present.
5. **Live Pipelined Streaming & Dual Diagnostics (`stream_exec.rs` / `diag.rs`)**: Streams `stdout`/`stderr` line-by-line so Cargo's pipelined `.rmeta` compilation never stalls. When compilation fails, appends human-friendly guidance and machine-readable JSON patches (zero overhead on clean builds).

---

## Environment Variables

| Variable | Values | Description |
| :--- | :--- | :--- |
| `RUSTC_WRAPPER` | `turboq-wrapper` | Enables RustTurboQ in Cargo |
| `TURBOQ_CACHE_DIR` | Directory path | Shared cache location (default: `~/.cache/turboq/v2_gate_cache`) |
| `TURBOQ_NO_CACHE` | `1` | Disables the semantic dependency cache |
| `TURBOQ_NO_LINKER_BOOST` | `1` | Disables automatic `mold`/`lld` and `split-debuginfo` injection |
| `TURBOQ_STRIP` | `symbols` / `debuginfo` / `none` | Controls stripping on release binary targets |
| `TURBOQ_COMPACT` | `1` | Sets LLVM `inline-threshold=100` on release builds for smaller binaries |
| `TURBOQ_DISABLE_CGU` | `1` | Disables CGU/flag tuning (passthrough + error diagnostics only) |
| `TURBOQ_TRACE` | `1` | Prints `[TurboQ:GateCache]` and `[TurboQ:CGU]` diagnostic traces |

---

## Building & Running Tests

```bash
git clone https://github.com/2423gen-stack/RustTurboQ.git
cd RustTurboQ
RUSTC_WRAPPER="" cargo test --release
```

## License

[MIT License](LICENSE)
