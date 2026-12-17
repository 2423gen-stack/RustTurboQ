//! Phase 1-2: エラーJSON解析および Dual Injection 診断エンジン (`qplus-diag`) のTDDテスト。

use std::fs;
use std::process::Command;

/// 一時ファイルにRustコードを書き出し、`turboq-wrapper` 経由でコンパイルした際の stderr を取得するヘルパー。
fn compile_failing_snippet(test_name: &str, code: &str, extra_args: &[&str]) -> String {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_diag_{}_{}", test_name, std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();

    let src_path = tmp_dir.join("main.rs");
    let out_path = tmp_dir.join("out_bin");
    fs::write(&src_path, code).unwrap();

    let mut cmd = Command::new(wrapper_bin);
    cmd.arg("rustc").arg(&src_path).arg("-o").arg(&out_path);
    for a in extra_args {
        cmd.arg(a);
    }

    let out = cmd.output().expect("wrapperの起動に失敗");
    assert!(!out.status.success(), "失敗すべきコードが成功してしまいました");

    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let _ = fs::remove_dir_all(&tmp_dir);
    stderr
}

#[test]
fn test_e0382_borrow_of_moved_value_dual_injection() {
    let code = r#"
fn process_data(_v: Vec<u8>) {}

fn main() {
    let buffer = vec![1u8, 2, 3];
    process_data(buffer);
    println!("{}", buffer.len());
}
"#;
    let stderr = compile_failing_snippet("e0382", code, &[]);

    // 1. Gleam風アドバイスが含まれていること
    assert!(
        stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"),
        "診断室ヘッダがありません:\n{}",
        stderr
    );
    assert!(
        stderr.contains("所有権") && stderr.contains("Move"),
        "所有権Moveに関する解説がありません:\n{}",
        stderr
    );

    // 2. LLM向け構造化JSONパッチが含まれ、パース可能であること
    assert!(
        stderr.contains("🤖 [LLM Context & Quick Patch]:"),
        "LLMパッチヘッダがありません:\n{}",
        stderr
    );

    let json_start = stderr.find("```json\n").expect("```json ブロックがありません") + 8;
    let json_end = stderr[json_start..].find("\n```").expect("JSONブロック終端がありません") + json_start;
    let patch_json: serde_json::Value =
        serde_json::from_str(&stderr[json_start..json_end]).expect("LLMパッチJSONが不正です");

    assert_eq!(patch_json["turboq_error"], "E0382");
    assert!(patch_json["line"].as_u64().unwrap() >= 5);
    assert!(patch_json["confidence"].as_f64().unwrap() > 0.5);
    assert!(
        patch_json["suggested_replacement"]["replacement"]
            .as_str()
            .unwrap()
            .contains("clone()")
            || patch_json["suggested_replacement"]["replacement"]
                .as_str()
                .unwrap()
                .contains("&"),
        "推奨修正案が期待通りではありません: {:?}",
        patch_json
    );
}

#[test]
fn test_e0502_mutable_immutable_borrow_conflict() {
    let code = r#"
fn main() {
    let mut items = vec![1, 2, 3];
    let first = &items[0];
    items.push(4);
    println!("{}", first);
}
"#;
    let stderr = compile_failing_snippet("e0502", code, &[]);
    assert!(stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));
    assert!(stderr.contains("\"turboq_error\": \"E0502\""));
    assert!(stderr.contains("借用"));
}

#[test]
fn test_e0308_mismatched_types() {
    let code = r#"
fn add_one(x: i32) -> i32 {
    x + 1
}
fn main() {
    let _y: i32 = add_one("42");
}
"#;
    let stderr = compile_failing_snippet("e0308", code, &[]);
    assert!(stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));
    assert!(stderr.contains("\"turboq_error\": \"E0308\""));
    assert!(stderr.contains("型"));
}

#[test]
fn test_cargo_json_error_format_mode() {
    // Cargoが渡す `--error-format=json` 付き呼び出しでも二重コンパイルせず即座に診断注入されること
    let code = r#"
fn main() {
    let s = String::from("hello");
    let _s2 = s;
    println!("{}", s);
}
"#;
    let stderr = compile_failing_snippet("cargo_json", code, &["--error-format=json"]);
    assert!(stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));
    assert!(stderr.contains("\"turboq_error\": \"E0382\""));
}
