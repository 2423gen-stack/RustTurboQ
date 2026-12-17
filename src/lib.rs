//! RustCompiler-TurboQ コアライブラリ。
//! `RUSTC_WRAPPER` 透過パススルー、エラーJSON診断、CGU幾何学クラスタリングを提供する。

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

pub mod a2a;
pub mod cgu_optimizer;
pub mod diag;
pub mod gate_cache;
pub mod linker_boost;
pub mod load_annealer;
pub mod stream_exec;
pub mod uds_solver;

/// ラッパー起動時の引数解決結果を表す構造体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperInvocation {
    /// 実行すべき本物の `rustc` バイナリパスまたはコマンド名
    pub rustc_bin: OsString,
    /// `rustc` に引き渡す引数リスト
    pub rustc_args: Vec<OsString>,
}

/// 先頭引数が `rustc` 本体バイナリを指しているかを判定する。
fn looks_like_rustc_binary(arg: &OsString) -> bool {
    let path = Path::new(arg);
    match path.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => stem == "rustc" || stem.starts_with("rustc-"),
        None => false,
    }
}

/// 先頭引数が `clippy-driver` や `miri` などの外部コンパイラドライバを指しているかを判定する。
fn looks_like_external_driver_binary(arg: &OsString) -> bool {
    let raw = arg.to_string_lossy();
    if raw.is_empty() || raw.starts_with('-') || raw.ends_with(".rs") {
        return false;
    }
    let path = Path::new(arg);
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && matches!(
            stem,
            "clippy-driver"
                | "cargo-clippy"
                | "miri"
                | "cargo-miri"
                | "rustdoc"
                | "rustc_driver"
                | "sccache"
        )
    {
        return true;
    }
    // 既知リスト外でも、`.rs` 以外の実在するバイナリパスが第1引数に渡された場合はドライバとみなす
    path.is_file()
}

impl WrapperInvocation {
    /// 実行対象が `rustc` 本体ではなく `clippy-driver` / `miri` 等の外部ドライバであるかを返す。
    pub fn is_external_driver(&self) -> bool {
        !looks_like_rustc_binary(&self.rustc_bin)
    }
}

/// コマンドライン引数（プログラム名自身を除いたスライス）を解析し、
/// Cargo経由（先頭が `rustc` または `clippy-driver` / `miri` 等のドライバパス）と直接呼び出しを透過的に解決する。
pub fn parse_wrapper_args(args: &[OsString]) -> WrapperInvocation {
    if let Some((first, rest)) = args.split_first()
        && (looks_like_rustc_binary(first) || looks_like_external_driver_binary(first))
    {
        return WrapperInvocation {
            rustc_bin: first.clone(),
            rustc_args: rest.to_vec(),
        };
    }

    WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: args.to_vec(),
    }
}

/// 指定された呼び出し情報に基づき本物の `rustc` を実行し、生の出力を返す。
pub fn execute_rustc(inv: &WrapperInvocation) -> std::io::Result<Output> {
    Command::new(&inv.rustc_bin).args(&inv.rustc_args).output()
}
