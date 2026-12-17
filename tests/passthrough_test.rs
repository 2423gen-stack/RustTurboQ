//! Phase 1-1: `RUSTC_WRAPPER` 透過パススルー機能のTDDテストスイート。

use std::ffi::OsString;
use std::fs;
use std::process::Command;
use turboq::parse_wrapper_args;

#[test]
fn test_parse_cargo_rustc_wrapper_invocation() {
    // Cargoは RUSTC_WRAPPER に対し第1引数として rustc のパスを渡す
    let raw = vec![
        OsString::from("/opt/rustup/toolchains/stable/bin/rustc"),
        OsString::from("--crate-name"),
        OsString::from("demo"),
        OsString::from("src/lib.rs"),
    ];
    let inv = parse_wrapper_args(&raw);
    assert_eq!(
        inv.rustc_bin,
        OsString::from("/opt/rustup/toolchains/stable/bin/rustc")
    );
    assert_eq!(
        inv.rustc_args,
        vec![
            OsString::from("--crate-name"),
            OsString::from("demo"),
            OsString::from("src/lib.rs"),
        ]
    );
}

#[test]
fn test_parse_direct_invocation_fallback() {
    // 直接 turboq-wrapper --version のように呼ばれた場合はデフォルトの "rustc" を使う
    let raw = vec![OsString::from("--version")];
    let inv = parse_wrapper_args(&raw);
    assert_eq!(inv.rustc_bin, OsString::from("rustc"));
    assert_eq!(inv.rustc_args, vec![OsString::from("--version")]);
}

#[test]
fn test_rustc_vv_exact_passthrough() {
    // Cargoが初期化時に必ず実行する `rustc -vV` の標準出力が完全一致することを保証する
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");

    let real_out = Command::new("rustc")
        .arg("-vV")
        .output()
        .expect("本物のrustcの実行に失敗");

    let wrap_out = Command::new(wrapper_bin)
        .arg("rustc")
        .arg("-vV")
        .output()
        .expect("turboq-wrapperの実行に失敗");

    assert!(wrap_out.status.success(), "wrapperが非ゼロ終了しました");
    assert_eq!(wrap_out.stdout, real_out.stdout, "-vV のstdoutが一致しません");
    assert!(wrap_out.stderr.is_empty(), "正常時に余計なstderrが出ています");
}

#[test]
fn test_valid_rust_file_compiles_cleanly() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_p1_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();

    let src_path = tmp_dir.join("hello.rs");
    let out_path = tmp_dir.join("hello_bin");
    fs::write(&src_path, "fn main() { let x = 40 + 2; assert_eq!(x, 42); }\n").unwrap();

    let wrap_out = Command::new(wrapper_bin)
        .arg("rustc")
        .arg(&src_path)
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("turboq-wrapperでのコンパイル起動に失敗");

    assert!(wrap_out.status.success(), "正常コードのコンパイルに失敗しました");
    assert!(out_path.exists(), "出力バイナリが生成されていません");
    let stderr_str = String::from_utf8_lossy(&wrap_out.stderr);
    assert!(
        !stderr_str.contains("TurboQ 診断室"),
        "正常終了時に診断メッセージが混入しています"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_parse_clippy_driver_and_miri_passthrough() {
    // cargo clippy は RUSTC_WRAPPER の第1引数に clippy-driver、第2引数に rustc を渡す
    let clippy_raw = vec![
        OsString::from("/usr/local/rustup/toolchains/stable/bin/clippy-driver"),
        OsString::from("/usr/local/rustup/toolchains/stable/bin/rustc"),
        OsString::from("-"),
        OsString::from("--crate-name"),
        OsString::from("___"),
        OsString::from("--print=file-names"),
    ];
    let inv = parse_wrapper_args(&clippy_raw);
    assert_eq!(
        inv.rustc_bin,
        OsString::from("/usr/local/rustup/toolchains/stable/bin/clippy-driver")
    );
    assert_eq!(inv.rustc_args, clippy_raw[1..]);
    assert!(
        inv.is_external_driver(),
        "clippy-driver は外部ドライバ透過モードとして認識されるべきです"
    );

    // miri 等の外部ドライバも同様に第1引数を実行コマンドとして認識する
    let miri_raw = vec![
        OsString::from("miri"),
        OsString::from("--crate-name"),
        OsString::from("demo"),
    ];
    let miri_inv = parse_wrapper_args(&miri_raw);
    assert_eq!(miri_inv.rustc_bin, OsString::from("miri"));
    assert_eq!(miri_inv.rustc_args, miri_raw[1..]);
    assert!(miri_inv.is_external_driver());
}

#[test]
fn test_cargo_clippy_works_with_turboq_wrapper() {
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper");
    let tmp_dir = std::env::temp_dir().join(format!("turboq_clippy_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(tmp_dir.join("src")).unwrap();

    fs::write(
        tmp_dir.join("Cargo.toml"),
        "[package]\nname = \"clippy_smoke\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(tmp_dir.join("src/main.rs"), "fn main() { let _x = 42; }\n").unwrap();

    let out = Command::new("cargo")
        .args(["clippy", "--all-targets", "--", "-D", "warnings"])
        .current_dir(&tmp_dir)
        .env("RUSTC_WRAPPER", wrapper_bin)
        .output()
        .expect("cargo clippy の起動に失敗");

    let _ = fs::remove_dir_all(&tmp_dir);

    assert!(
        out.status.success(),
        "RUSTC_WRAPPER 有効時の cargo clippy が失敗しました:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
