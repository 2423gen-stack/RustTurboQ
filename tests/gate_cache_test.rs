//! `gate_cache`: 3値（Qutrit `d=3`）正規化論理ゲート指紋による意味等価判定と、
//! 外部依存クレートの `rustc` 完全スキップキャッシュ E2E 検証テスト。

use std::fs;
use std::process::Command;
use turboq::gate_cache::compute_qutrit_semantic_signature;

#[test]
fn qutrit_signature_is_invariant_to_comments_and_whitespace_but_sensitive_to_logic() {
    let src_v1 = r#"
        // Header comment
        pub fn compute_energy(x: i64, y: i64) -> i64 {
            /* block comment */
            let sum = x + y;
            sum * 2
        }
    "#;

    let src_v2_reformatted = r#"
        // Completely different comment!
        pub fn compute_energy( x: i64 , y: i64 ) -> i64 {
            let sum=x+y; // inline note
            sum*2
        }
    "#;

    let src_v3_mutated_op = r#"
        pub fn compute_energy(x: i64, y: i64) -> i64 {
            let sum = x - y;
            sum * 2
        }
    "#;

    let src_v4_mutated_str = r#"
        pub fn msg() -> &'static str { "hello   world" }
    "#;
    let src_v5_mutated_str = r#"
        pub fn msg() -> &'static str { "hello world" }
    "#;

    let sig1 = compute_qutrit_semantic_signature(src_v1);
    let sig2 = compute_qutrit_semantic_signature(src_v2_reformatted);
    let sig3 = compute_qutrit_semantic_signature(src_v3_mutated_op);

    assert_eq!(
        sig1, sig2,
        "コメントや空白フォーマットの変更で意味指紋が変わってはいけません"
    );
    assert_ne!(
        sig1, sig3,
        "演算子 (+ -> -) の変更で意味指紋が衝突してはいけません"
    );
    assert_ne!(
        compute_qutrit_semantic_signature(src_v4_mutated_str),
        compute_qutrit_semantic_signature(src_v5_mutated_str),
        "文字列リテラル内の空白差は意味変更として区別されなければなりません"
    );
}

#[test]
fn gate_cache_skips_rustc_for_dependency_crate_across_clean_rebuilds() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let root = std::env::temp_dir().join(format!("turboq_gate_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let cache_dir = root.join("shared_gate_cache");
    let dep_dir = root.join("heavy_dep");
    let app_dir = root.join("app");
    fs::create_dir_all(dep_dir.join("src")).unwrap();
    fs::create_dir_all(app_dir.join("src")).unwrap();

    fs::write(
        dep_dir.join("Cargo.toml"),
        r#"[package]
name = "heavy_dep"
version = "0.1.0"
edition = "2024"
"#,
    )
    .unwrap();
    fs::write(
        dep_dir.join("src/lib.rs"),
        r#"// Initial comment
pub fn magic_calc(v: i64) -> i64 {
    v * 3 + 7
}
"#,
    )
    .unwrap();

    fs::write(
        app_dir.join("Cargo.toml"),
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[dependencies]
heavy_dep = { path = "../heavy_dep" }
"#,
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.rs"),
        r#"fn main() { assert_eq!(heavy_dep::magic_calc(10), 37); }"#,
    )
    .unwrap();

    // 1回目: コールドビルド (キャッシュ格納)
    let out1 = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&app_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .env("TURBOQ_CACHE_DIR", &cache_dir)
        .env("TURBOQ_TRACE", "1")
        .output()
        .expect("1st cargo build failed");
    assert!(
        out1.status.success(),
        "1st build failed:\n{}",
        String::from_utf8_lossy(&out1.stderr)
    );

    // 依存クレートにコメントと空白変更だけを加え、`cargo clean` でターゲットを完全消去する
    fs::write(
        dep_dir.join("src/lib.rs"),
        r#"// Added extra comments after clean!
pub fn magic_calc( v: i64 ) -> i64 {
    /* semantic logic is 100% identical */
    v * 3 + 7
}
"#,
    )
    .unwrap();

    let _ = Command::new("cargo")
        .arg("clean")
        .current_dir(&app_dir)
        .output();

    // 2回目: クリーン状態からの再ビルド -> 意味等価ゲートキャッシュに HIT して rustc スキップされること
    let out2 = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&app_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .env("TURBOQ_CACHE_DIR", &cache_dir)
        .env("TURBOQ_TRACE", "1")
        .output()
        .expect("2nd cargo build failed");
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(out2.status.success(), "2nd build failed:\n{}", stderr2);
    assert!(
        stderr2.contains("[TurboQ:GateCache] HIT"),
        "Expected GateCache HIT on semantically identical dependency crate after clean:\n{}",
        stderr2
    );

    // 生成された実行バイナリが正常動作すること
    let run_out = Command::new(app_dir.join("target/release/app"))
        .output()
        .expect("built binary must execute");
    assert!(run_out.status.success());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn gate_cache_hits_for_build_rs_out_dir_dependency_across_distinct_target_dirs() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let root = std::env::temp_dir().join(format!("turboq_gate_outdir_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let cache_dir = root.join("shared_gate_cache");
    let dep_dir = root.join("gen_dep");
    let app_dir = root.join("app");
    fs::create_dir_all(dep_dir.join("src")).unwrap();
    fs::create_dir_all(app_dir.join("src")).unwrap();

    fs::write(
        dep_dir.join("Cargo.toml"),
        r#"[package]
name = "gen_dep"
version = "0.1.0"
edition = "2024"
"#,
    )
    .unwrap();
    // serde / x11rb / gl_generator 型: build.rs が cfg 送出と OUT_DIR コード生成を行う
    fs::write(
        dep_dir.join("build.rs"),
        r#"fn main() {
    println!("cargo:rustc-cfg=has_quantum_table");
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(
        std::path::Path::new(&out).join("table.rs"),
        "pub const QUANTUM_MAGIC: i64 = 777;\n",
    ).unwrap();
}
"#,
    )
    .unwrap();
    fs::write(
        dep_dir.join("src/lib.rs"),
        r#"include!(concat!(env!("OUT_DIR"), "/table.rs"));
pub fn read_magic() -> i64 { QUANTUM_MAGIC }
"#,
    )
    .unwrap();

    fs::write(
        app_dir.join("Cargo.toml"),
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[dependencies]
gen_dep = { path = "../gen_dep" }
"#,
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.rs"),
        r#"fn main() { assert_eq!(gen_dep::read_magic(), 777); }"#,
    )
    .unwrap();

    let tgt1 = root.join("tgt_one");
    let tgt2 = root.join("tgt_two");

    let out1 = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&app_dir)
        .env("CARGO_TARGET_DIR", &tgt1)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .env("TURBOQ_CACHE_DIR", &cache_dir)
        .env("TURBOQ_TRACE", "1")
        .output()
        .expect("1st cargo build failed");
    assert!(
        out1.status.success(),
        "1st build failed:\n{}",
        String::from_utf8_lossy(&out1.stderr)
    );

    // 完全に別の CARGO_TARGET_DIR でのクリーンビルドでも OUT_DIR 生成物を検証した上で HIT すること
    let out2 = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&app_dir)
        .env("CARGO_TARGET_DIR", &tgt2)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .env("TURBOQ_CACHE_DIR", &cache_dir)
        .env("TURBOQ_TRACE", "1")
        .output()
        .expect("2nd cargo build failed");
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(out2.status.success(), "2nd build failed:\n{}", stderr2);
    assert!(
        stderr2.contains("[TurboQ:GateCache] HIT crate=gen_dep"),
        "Expected GateCache HIT on build.rs dependency crate across distinct target dirs:\n{}",
        stderr2
    );

    let run_out = Command::new(tgt2.join("release/app"))
        .output()
        .expect("built binary must execute");
    assert!(run_out.status.success());

    let _ = fs::remove_dir_all(&root);
}
