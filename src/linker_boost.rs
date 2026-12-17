//! `linker_boost`: ホスト上の高速リンカ（`mold` / `lld`）およびデバッグビルド向け
//! `-C split-debuginfo=unpacked` を、汎用性（クロスコンパイル・Wasm・組み込み・明示指定）を
//! 一切損なわずに安全自動注入するモジュール。

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;

/// 利用可能な高速リンカ種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastLinker {
    Mold,
    Lld,
    None,
}

fn command_exists_in_path(bin_name: &str) -> bool {
    if Path::new(&format!("/usr/bin/{}", bin_name)).is_file() {
        return true;
    }
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| dir.join(bin_name).is_file())
}

/// ホスト環境で利用可能な最速リンカを一度だけ検出しキャッシュする。
pub fn detect_host_fast_linker() -> FastLinker {
    if env::var_os("TURBOQ_NO_LINKER_BOOST").is_some() {
        return FastLinker::None;
    }
    static DETECTED: OnceLock<FastLinker> = OnceLock::new();
    *DETECTED.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return FastLinker::None;
        }
        if command_exists_in_path("ld.mold") && command_exists_in_path("mold") {
            FastLinker::Mold
        } else if command_exists_in_path("ld.lld") {
            FastLinker::Lld
        } else {
            FastLinker::None
        }
    })
}

/// 引数リストから、対象がホスト Linux ネイティブターゲットであるかを判定する。
/// `--target` が明示され、かつ現在の Linux アーキテクチャ以外のトリプル（Wasm・組み込み・Windows等）である場合は false。
pub fn is_native_linux_target(args: &[OsString], host_is_linux: bool) -> bool {
    if !host_is_linux {
        return false;
    }
    let host_arch = env::consts::ARCH;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy();
        let target_opt = if let Some(val) = s.strip_prefix("--target=") {
            Some(val.to_string())
        } else if s == "--target" {
            iter.next().map(|v| v.to_string_lossy().into_owned())
        } else {
            None
        };

        if let Some(triple) = target_opt {
            let t = triple.to_ascii_lowercase();
            let is_matching_linux = t.starts_with(host_arch)
                && (t.contains("-unknown-linux-gnu") || t.contains("-unknown-linux-musl"));
            if !is_matching_linux {
                return false;
            }
        }
    }
    true
}

/// リンク処理を伴う呼び出しか、またはユーザーによる明示リンカ／split-debuginfo指定があるかを検査し、
/// 安全な場合のみ高速リンカと `split-debuginfo=unpacked` を注入する。
pub fn inject_linker_and_debug_boosts(
    args: &[OsString],
    linker: FastLinker,
    is_release_opt: bool,
    host_is_linux: bool,
) -> Vec<OsString> {
    if !is_native_linux_target(args, host_is_linux) {
        return args.to_vec();
    }

    let mut has_user_linker = false;
    let mut has_split_debuginfo = false;
    let mut has_any_crate_type = false;
    let mut needs_linking = false;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();

        if s == "--test" {
            needs_linking = true;
        } else if s == "--crate-type" && i + 1 < args.len() {
            has_any_crate_type = true;
            let ct = args[i + 1].to_string_lossy();
            if matches!(ct.as_ref(), "bin" | "cdylib" | "dylib" | "proc-macro") {
                needs_linking = true;
            }
        } else if let Some(ct_list) = s.strip_prefix("--crate-type=") {
            has_any_crate_type = true;
            for ct in ct_list.split(',') {
                if matches!(ct, "bin" | "cdylib" | "dylib" | "proc-macro") {
                    needs_linking = true;
                }
            }
        }

        if s == "-C" && i + 1 < args.len() {
            let next_s = args[i + 1].to_string_lossy();
            if next_s.starts_with("linker=") || next_s.contains("-fuse-ld=") {
                has_user_linker = true;
            }
            if next_s.starts_with("split-debuginfo=") {
                has_split_debuginfo = true;
            }
        } else if s.starts_with("-Clinker=") || s.contains("-fuse-ld=") {
            has_user_linker = true;
        } else if s.starts_with("-Csplit-debuginfo=") {
            has_split_debuginfo = true;
        }

        i += 1;
    }

    if !has_any_crate_type {
        needs_linking = true;
    }

    let mut out = Vec::with_capacity(args.len() + 4);
    out.extend_from_slice(args);

    if needs_linking && !has_user_linker {
        match linker {
            FastLinker::Mold => {
                out.push(OsString::from("-C"));
                out.push(OsString::from("link-arg=-fuse-ld=mold"));
            }
            FastLinker::Lld => {
                out.push(OsString::from("-C"));
                out.push(OsString::from("link-arg=-fuse-ld=lld"));
            }
            FastLinker::None => {}
        }
    }

    if needs_linking && !is_release_opt && !has_split_debuginfo {
        out.push(OsString::from("-C"));
        out.push(OsString::from("split-debuginfo=unpacked"));
    }

    out
}
