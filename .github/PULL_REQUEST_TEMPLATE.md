## 概要 / Summary

<!-- 変更の目的と内容を簡潔に記述してください / Briefly describe what this PR changes and why. -->

## 安全性・互換性チェックリスト / Security & Compatibility Checklist

- [ ] 新規の外部依存クレート（`Cargo.toml`）や `build.rs` を追加していない（必要な場合は理由と監査根拠を明記） / No new external crate dependencies or `build.rs` scripts added without explicit justification.
- [ ] `clippy-driver` / `miri` / クロスコンパイル（Wasm・組み込み `--target`）の透過動作を壊していない / Preserves passthrough safety for external drivers and cross/embedded targets.
- [ ] `RUSTC_WRAPPER="" cargo test --release` および `cargo clippy --all-targets -- -D warnings` がすべて PASS している / All tests and clippy checks pass locally.
