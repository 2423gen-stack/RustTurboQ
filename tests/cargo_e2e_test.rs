//! Phase 1-3: 本物の `cargo build` + `RUSTC_WRAPPER` E2E結合テストおよびQuick Patch自動修復検証。

use std::fs;
use std::process::Command;

#[test]
fn test_cargo_build_with_build_script_succeeds_transparently() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_e2e_ok_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(tmp_dir.join("src")).unwrap();

    fs::write(
        tmp_dir.join("Cargo.toml"),
        r#"[package]
name = "sample_ok_app"
version = "0.1.0"
edition = "2024"
"#,
    )
    .unwrap();

    // build.rs を含めても RUSTC_WRAPPER が完全に透過動作することを検証
    fs::write(
        tmp_dir.join("build.rs"),
        r#"fn main() { println!("cargo::rustc-cfg=turboq_verified"); }"#,
    )
    .unwrap();

    fs::write(
        tmp_dir.join("src/main.rs"),
        r#"fn main() { println!("ok"); }"#,
    )
    .unwrap();

    let out = Command::new("cargo")
        .arg("build")
        .current_dir(&tmp_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .output()
        .expect("cargo build の実行に失敗");

    assert!(
        out.status.success(),
        "RUSTC_WRAPPER 越しの正常 cargo build が失敗:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("TurboQ 診断室"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_cargo_build_error_injects_patch_and_auto_repairs() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_e2e_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(tmp_dir.join("src")).unwrap();

    fs::write(
        tmp_dir.join("Cargo.toml"),
        r#"[package]
name = "sample_broken_app"
version = "0.1.0"
edition = "2024"
"#,
    )
    .unwrap();

    let main_rs = tmp_dir.join("src/main.rs");
    let broken_src = r#"fn consume(_v: Vec<i32>) {}

fn main() {
    let data = vec![10, 20, 30];
    consume(data);
    assert_eq!(data.len(), 3);
}
"#;
    fs::write(&main_rs, broken_src).unwrap();

    // 1. エラー状態で cargo build 実行 -> Dual Injection が出力されること
    let err_out = Command::new("cargo")
        .arg("build")
        .current_dir(&tmp_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .output()
        .expect("cargo build (broken) 起動失敗");

    assert!(!err_out.status.success());
    let stderr = String::from_utf8_lossy(&err_out.stderr);
    assert!(
        stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"),
        "cargo build 経由で診断室が出力されていません:\n{}",
        stderr
    );

    // 2. 出力された LLM Quick Patch JSON を抽出し、実際にソースコードへ自動適用してみる
    let json_start = stderr.find("```json\n").expect("JSONパッチ開始なし") + 8;
    let json_end = stderr[json_start..].find("\n```").expect("JSONパッチ終端なし") + json_start;
    let patch: serde_json::Value = serde_json::from_str(&stderr[json_start..json_end]).unwrap();

    let orig = patch["suggested_replacement"]["original"].as_str().unwrap();
    let repl = patch["suggested_replacement"]["replacement"].as_str().unwrap();
    let repaired_src = broken_src.replacen(orig, repl, 1);
    fs::write(&main_rs, repaired_src).unwrap();

    // 3. パッチ適用後に再ビルド -> 見事に一発成功すること！
    let fixed_out = Command::new("cargo")
        .arg("run")
        .current_dir(&tmp_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .output()
        .expect("cargo run (repaired) 起動失敗");

    assert!(
        fixed_out.status.success(),
        "Quick Patch 適用後の再ビルドに失敗しました:\n{}",
        String::from_utf8_lossy(&fixed_out.stderr)
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}
