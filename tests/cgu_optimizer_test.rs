//! Phase 2: クレート依存グラフ抽出およびCGU幾何学クラスタリング換装のTDDテスト。

use std::ffi::OsString;
use std::fs;
use std::process::Command;
use turboq::WrapperInvocation;
use turboq::cgu_optimizer::{analyze_crate_geometry, optimize_cgu_invocation};

#[test]
fn test_tight_generic_crate_converges_to_low_cgu() {
    let tmp_dir = std::env::temp_dir().join(format!("turboq_cgu_tight_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    let src = tmp_dir.join("src");
    fs::create_dir_all(&src).unwrap();

    // 相互にジェネリクスを密結合で共有する3モジュール構成
    fs::write(
        src.join("lib.rs"),
        r#"
pub mod alpha;
pub mod beta;
use crate::alpha::Matrix;
use crate::beta::Solver;
pub fn run<T: Copy>(m: Matrix<T>, s: Solver<T>) -> usize { m.len() + s.dim() }
"#,
    )
    .unwrap();
    fs::write(
        src.join("alpha.rs"),
        r#"
use crate::beta::Solver;
pub struct Matrix<T> { pub data: Vec<T> }
impl<T: Copy> Matrix<T> {
    pub fn len(&self) -> usize { self.data.len() }
    pub fn bind<U>(&self, _s: &Solver<U>) -> usize { 1 }
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("beta.rs"),
        r#"
use crate::alpha::Matrix;
pub struct Solver<T> { pub item: T }
impl<T> Solver<T> {
    pub fn dim(&self) -> usize { 1 }
    pub fn apply<V: Copy>(&self, m: &Matrix<V>) -> usize { m.len() }
}
"#,
    )
    .unwrap();

    let metrics_tight = analyze_crate_geometry(&src.join("lib.rs"), 16);
    assert_eq!(metrics_tight.module_count, 3);
    assert!(metrics_tight.edge_count >= 4, "相互参照エッジが検出されていません");
    assert!(metrics_tight.generic_item_count >= 5, "ジェネリクス定義が検出されていません");
    assert!(
        metrics_tight.optimal_cgu <= 3,
        "密結合ジェネリクスクレートは過分割を避け低CGUに収束すべきです: got {}",
        metrics_tight.optimal_cgu
    );

    // 比較用：独立した12個の疎結合モジュールを持つクレート
    let loose_dir = std::env::temp_dir().join(format!("turboq_cgu_loose_{}", std::process::id()));
    let _ = fs::remove_dir_all(&loose_dir);
    let loose_src = loose_dir.join("src");
    fs::create_dir_all(&loose_src).unwrap();

    let mut lib_content = String::new();
    for i in 0..12 {
        lib_content.push_str(&format!("pub mod m{};\n", i));
        fs::write(
            loose_src.join(format!("m{}.rs", i)),
            format!("pub fn work_{}() -> i64 {{ {} }}\n", i, i * 10),
        )
        .unwrap();
    }
    fs::write(loose_src.join("lib.rs"), lib_content).unwrap();

    let metrics_loose = analyze_crate_geometry(&loose_src.join("lib.rs"), 16);
    assert_eq!(metrics_loose.module_count, 13);
    assert!(
        metrics_loose.optimal_cgu > metrics_tight.optimal_cgu,
        "疎結合マルチモジュールクレートは並列CGU数が増えるべきです: loose={} vs tight={}",
        metrics_loose.optimal_cgu,
        metrics_tight.optimal_cgu
    );

    let _ = fs::remove_dir_all(&tmp_dir);
    let _ = fs::remove_dir_all(&loose_dir);
}

#[test]
fn test_probe_invocation_is_never_mutated() {
    let probe = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: vec![OsString::from("-vV")],
    };
    let (rewritten, metrics) = optimize_cgu_invocation(&probe);
    assert_eq!(rewritten, probe);
    assert!(metrics.is_none());
}

#[test]
fn test_cargo_default_cgu_256_is_surgically_replaced() {
    let tmp_dir = std::env::temp_dir().join(format!("turboq_cgu_replace_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    let src = tmp_dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();

    let inv = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: vec![
            OsString::from("--crate-name"),
            OsString::from("demo_app"),
            OsString::from("--edition=2024"),
            src.join("main.rs").into_os_string(),
            OsString::from("-C"),
            OsString::from("codegen-units=256"),
            OsString::from("-C"),
            OsString::from("opt-level=3"),
        ],
    };

    let (optimized, metrics) = optimize_cgu_invocation(&inv);
    assert!(metrics.is_some());
    let args_str: Vec<String> = optimized
        .rustc_args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    assert!(
        !args_str.iter().any(|a| a.contains("codegen-units=256")),
        "非効率なデフォルト codegen-units=256 が残っています: {:?}",
        args_str
    );
    assert!(
        args_str.iter().any(|a| a.starts_with("codegen-units=")),
        "幾何学最適 codegen-units が注入されていません: {:?}",
        args_str
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_release_build_with_turboq_trace_succeeds() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_cgu_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(tmp_dir.join("src")).unwrap();

    fs::write(
        tmp_dir.join("Cargo.toml"),
        r#"[package]
name = "cgu_trace_demo"
version = "0.1.0"
edition = "2024"
"#,
    )
    .unwrap();
    fs::write(
        tmp_dir.join("src/main.rs"),
        r#"mod sub;
fn main() { assert_eq!(sub::calc(21), 42); }
"#,
    )
    .unwrap();
    fs::write(
        tmp_dir.join("src/sub.rs"),
        r#"pub fn calc<T: Into<i64>>(v: T) -> i64 { v.into() * 2 }"#,
    )
    .unwrap();

    let out = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(&tmp_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .env("TURBOQ_TRACE", "1")
        .output()
        .expect("cargo build --release 失敗");

    assert!(
        out.status.success(),
        "CGU換装後のリリースビルドに失敗:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[TurboQ:CGU]"),
        "TURBOQ_TRACE=1 時の幾何学クラスタリングトレースが出力されていません:\n{}",
        stderr
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_dependency_crate_uses_parallel_cgu_and_no_bitcode() {
    use turboq::cgu_optimizer::optimize_cgu_invocation_with_context;

    let inv = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: vec![
            OsString::from("--crate-name"),
            OsString::from("external_gui_dep"),
            OsString::from("--crate-type"),
            OsString::from("lib"),
            OsString::from("-C"),
            OsString::from("opt-level=3"),
            OsString::from("-C"),
            OsString::from("codegen-units=16"),
            OsString::from("/nonexistent/registry/lib.rs"),
        ],
    };

    // 外部依存クレート (is_primary = false, 16コア環境)
    let (opt, metrics) = optimize_cgu_invocation_with_context(&inv, false, 16);
    assert!(metrics.is_some());
    let args_str: Vec<String> = opt
        .rustc_args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    assert!(
        args_str.iter().any(|a| a == "embed-bitcode=no"),
        "LTO無しの外部依存クレートには embed-bitcode=no が注入されるべきです: {:?}",
        args_str
    );
    assert!(
        args_str.iter().any(|a| a == "codegen-units=16"),
        "外部依存クレートは並列CGUを維持すべきです: {:?}",
        args_str
    );
}

#[test]
fn test_lto_enabled_never_disables_embed_bitcode() {
    use turboq::cgu_optimizer::optimize_cgu_invocation_with_context;

    let inv = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: vec![
            OsString::from("--crate-name"),
            OsString::from("external_lto_dep"),
            OsString::from("--crate-type"),
            OsString::from("lib"),
            OsString::from("-C"),
            OsString::from("opt-level=3"),
            OsString::from("-C"),
            OsString::from("lto=thin"),
            OsString::from("/nonexistent/registry/lib.rs"),
        ],
    };

    let (opt, _) = optimize_cgu_invocation_with_context(&inv, false, 16);
    let args_str: Vec<String> = opt
        .rustc_args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    assert!(
        !args_str.iter().any(|a| a.contains("embed-bitcode=no")),
        "LTO有効時に embed-bitcode=no を注入してはいけません: {:?}",
        args_str
    );
}

#[test]
fn test_embedded_bare_metal_target_uses_compact_safe_tuning() {
    use turboq::cgu_optimizer::optimize_cgu_invocation_with_context;

    let tmp_dir = std::env::temp_dir().join(format!("turboq_emb_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();
    let main_rs = tmp_dir.join("main.rs");
    fs::write(&main_rs, "#![no_std]\n#![no_main]\npub fn tick() {}\n").unwrap();

    let inv = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: vec![
            OsString::from("--crate-name"),
            OsString::from("firmware_core"),
            OsString::from("--crate-type"),
            OsString::from("bin"),
            OsString::from("--target"),
            OsString::from("thumbv7em-none-eabihf"),
            OsString::from("-C"),
            OsString::from("opt-level=3"),
            main_rs.into_os_string(),
        ],
    };

    let (opt, metrics) = optimize_cgu_invocation_with_context(&inv, true, 16);
    let m = metrics.expect("組み込みターゲットでもメトリクスが計算されるべき");
    assert!(
        m.optimal_cgu <= 2,
        "組み込みベアメタルターゲットはコードサイズ保護のため低CGUにすべき: got {}",
        m.optimal_cgu
    );
    assert!(
        m.inline_threshold.unwrap_or(999) <= 125,
        "組み込みターゲットは過大なインライン展開を避けるべき: {:?}",
        m.inline_threshold
    );

    let args_str: Vec<String> = opt
        .rustc_args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert!(
        !args_str.iter().any(|a| a.contains("strip=")),
        "組み込みターゲットのリンカセクション保護のため勝手に strip を注入してはいけません: {:?}",
        args_str
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

