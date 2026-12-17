//! `gate_cache`: ゲート式量子ソルバーの3値（Qutrit `d=3`）状態遷移モデルに基づく
//! 意味等価ソース指紋（コメント・空白不変、ロジック変更高感度）と、
//! 外部依存クレートの `rustc` / LLVM 起動を 0ms で完全スキップする共有ビルドキャッシュ。

use crate::WrapperInvocation;
use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const OUT_DIR_PLACEHOLDER: &str = "__TURBOQ_OUT_DIR__";
const BUILD_OUT_DIR_PLACEHOLDER: &str = "__TURBOQ_BUILD_OUT_DIR__";

/// Qutrit 3基底分類（構造ゲート / 制御・演算ゲート / 識別子・リテラル）。
#[derive(Clone, Copy)]
enum QutritGate {
    Structure = 0,
    Operator = 1,
    SymbolOrLiteral = 2,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedArtifactEntry {
    file_name: String,
    is_dep_info: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheManifest {
    crate_name: String,
    artifacts: Vec<CachedArtifactEntry>,
    stderr_template: String,
}

/// キャッシュ参照コンテキスト。
#[derive(Debug, Clone)]
pub struct GateCacheContext {
    pub cache_key_hex: String,
    pub crate_name: String,
    pub extra_filename: String,
    pub out_dir: PathBuf,
    pub build_out_dir: Option<PathBuf>,
    pub cache_entry_dir: PathBuf,
}

fn mix256(state: &mut [u64; 4], gate: QutritGate, byte: u8) {
    let g = gate as usize;
    let b = byte as u64;
    // 非可換な Qutrit 3ワイヤ巡回ゲート＋全体位相干渉
    state[g] = state[g]
        .wrapping_add(b.wrapping_mul(0x9e3779b97f4a7c15))
        .rotate_left(13)
        ^ state[(g + 1) % 3];
    state[(g + 2) % 3] = state[(g + 2) % 3]
        .wrapping_mul(0xbf58476d1ce4e5b9)
        .wrapping_add(state[g]);
    state[3] = state[3]
        .rotate_left(7)
        .wrapping_add(state[0] ^ state[1].rotate_left(21) ^ state[2].rotate_left(42))
        ^ (g as u64 + 1).wrapping_mul(0x94d049bb133111eb);
}

fn mix_bytes(state: &mut [u64; 4], gate: QutritGate, bytes: &[u8]) {
    for &b in bytes {
        mix256(state, gate, b);
    }
    mix256(state, QutritGate::Structure, 0xff);
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn is_structure_punct(b: u8) -> bool {
    matches!(b, b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b',')
}

/// Rust ソースコードから非 doc コメント（`//`, `/* */`）と余分な空白を除去しつつ、
/// 文字列リテラルや識別子境界を厳密に保持した 256-bit Qutrit 意味指紋を計算する。
pub fn compute_qutrit_semantic_signature(src: &str) -> String {
    let mut state: [u64; 4] = [
        0x243f6a8885a308d3,
        0x13198a2e03707344,
        0xa4093822299f31d0,
        0x082efa98ec4e6c89,
    ];

    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut prev_was_ident = false;

    while i < len {
        let b = bytes[i];

        // 空白・改行の正規化（識別子同士が隣接していた場合のみ単一境界を入れる）
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // 行コメント `//` 検査（Doc コメント `///` および `//!` は `#[doc]` 属性等価のため保持）
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let is_doc = i + 2 < len
                && ((bytes[i + 2] == b'/' && (i + 3 >= len || bytes[i + 3] != b'/'))
                    || bytes[i + 2] == b'!');
            if !is_doc {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
        }

        // ブロックコメント `/* ... */` 検査（ネスト対応、Doc コメント `/**`, `/*!` は保持）
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let is_doc = i + 2 < len
                && ((bytes[i + 2] == b'*' && (i + 3 >= len || bytes[i + 3] != b'*'))
                    || bytes[i + 2] == b'!');
            if !is_doc {
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
        }

        // Raw 文字列リテラル `r#"..."#` / `br#"..."#` / `cr#"..."#`
        if (b == b'r' || ((b == b'b' || b == b'c') && i + 1 < len && bytes[i + 1] == b'r')) && {
            let r_pos = if b == b'r' { i } else { i + 1 };
            let mut hashes = 0usize;
            let mut k = r_pos + 1;
            while k < len && bytes[k] == b'#' {
                hashes += 1;
                k += 1;
            }
            if k < len && bytes[k] == b'"' {
                // Raw 文字列全体を1バイトも変えずそのままハッシュ化
                let start = i;
                k += 1;
                while k < len {
                    if bytes[k] == b'"' {
                        let mut close_hashes = 0usize;
                        let mut m = k + 1;
                        while m < len && bytes[m] == b'#' && close_hashes < hashes {
                            close_hashes += 1;
                            m += 1;
                        }
                        if close_hashes == hashes {
                            k = m;
                            break;
                        }
                    }
                    k += 1;
                }
                mix_bytes(&mut state, QutritGate::SymbolOrLiteral, &bytes[start..k]);
                i = k;
                prev_was_ident = false;
                true
            } else {
                false
            }
        } {
            continue;
        }

        // 通常文字列リテラル `"..."`
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(len);
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            mix_bytes(&mut state, QutritGate::SymbolOrLiteral, &bytes[start..i]);
            prev_was_ident = false;
            continue;
        }

        // 文字リテラル `'x'` / `'\n'`（ライフタイム `'a` と区別）
        if b == b'\'' && i + 2 < len {
            if bytes[i + 1] == b'\\' {
                let mut k = i + 2;
                while k < len && k < i + 12 && bytes[k] != b'\'' && !bytes[k].is_ascii_whitespace()
                {
                    k += 1;
                }
                if k < len && bytes[k] == b'\'' {
                    mix_bytes(&mut state, QutritGate::SymbolOrLiteral, &bytes[i..=k]);
                    i = k + 1;
                    prev_was_ident = false;
                    continue;
                }
            } else if bytes[i + 2] == b'\'' {
                mix_bytes(&mut state, QutritGate::SymbolOrLiteral, &bytes[i..=i + 2]);
                i += 3;
                prev_was_ident = false;
                continue;
            }
        }

        // 識別子・数値トークン
        if is_ident_char(b) {
            if prev_was_ident {
                mix256(&mut state, QutritGate::Structure, b' ');
            }
            let start = i;
            while i < len && is_ident_char(bytes[i]) {
                i += 1;
            }
            let tok = &bytes[start..i];
            let gate = match tok {
                b"fn" | b"let" | b"mut" | b"if" | b"else" | b"match" | b"loop" | b"while"
                | b"for" | b"return" | b"impl" | b"trait" | b"struct" | b"enum" | b"pub"
                | b"use" | b"mod" | b"where" | b"async" | b"await" | b"unsafe" => {
                    QutritGate::Operator
                }
                _ => QutritGate::SymbolOrLiteral,
            };
            mix_bytes(&mut state, gate, tok);
            prev_was_ident = true;
            continue;
        }

        // 構造区切りまたは演算子1文字
        prev_was_ident = false;
        let gate = if is_structure_punct(b) {
            QutritGate::Structure
        } else {
            QutritGate::Operator
        };
        mix256(&mut state, gate, b);
        i += 1;
    }

    format!(
        "{:016x}{:016x}{:016x}{:016x}",
        state[0], state[1], state[2], state[3]
    )
}

pub fn default_gate_cache_dir() -> PathBuf {
    if let Some(custom) = env::var_os("TURBOQ_CACHE_DIR") {
        return PathBuf::from(custom);
    }
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home).join(".cache/turboq/v2_gate_cache");
    }
    std::env::temp_dir().join("turboq_v2_gate_cache")
}

fn cached_rustc_version(rustc_bin: &OsString) -> String {
    let rt_dir = crate::load_annealer::default_runtime_dir();
    let _ = fs::create_dir_all(&rt_dir);
    let mut h = [0x1111_2222_3333_4444u64; 4];
    mix_bytes(
        &mut h,
        QutritGate::SymbolOrLiteral,
        rustc_bin.to_string_lossy().as_bytes(),
    );
    if let Ok(meta) = fs::metadata(rustc_bin) {
        mix_bytes(&mut h, QutritGate::Structure, &meta.len().to_le_bytes());
    }
    let key_file = rt_dir.join(format!("rustc_vv_{:016x}.txt", h[3]));
    if let Ok(cached) = fs::read_to_string(&key_file)
        && !cached.is_empty()
    {
        return cached;
    }
    let vv = Command::new(rustc_bin)
        .arg("-vV")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_else(|| "unknown_rustc".to_string());
    let _ = fs::write(&key_file, &vv);
    vv
}

fn collect_all_files_sorted(dir: &Path, out: &mut Vec<PathBuf>) {
    if out.len() >= 1024 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 1024 {
            break;
        }
        let p = entry.path();
        if p.file_name().is_some_and(|n| n == "target" || n == ".git") {
            continue;
        }
        if p.is_dir() {
            collect_all_files_sorted(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn uses_runtime_out_dir_literal(text: &str) -> bool {
    if !text.contains("OUT_DIR") {
        return false;
    }
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let total_env = compact.matches("env!(\"OUT_DIR\")").count();
    let safe_concat = compact.matches("concat!(env!(\"OUT_DIR\")").count();
    total_env > safe_concat
}

fn hash_file_fast(state: &mut [u64; 4], path: &Path, check_runtime_out_dir: bool) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    if path.extension().and_then(|e| e.to_str()) == Some("rs")
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        if check_runtime_out_dir && uses_runtime_out_dir_literal(text) {
            return false;
        }
        let sig = compute_qutrit_semantic_signature(text);
        mix_bytes(state, QutritGate::SymbolOrLiteral, sig.as_bytes());
    } else {
        mix_bytes(state, QutritGate::SymbolOrLiteral, &bytes);
    }
    true
}

/// 外部依存クレートの呼び出しが安全にゲートキャッシュ可能かを判定し、可能であれば `GateCacheContext` を構築する。
pub fn prepare_gate_cache_context(inv: &WrapperInvocation) -> Option<GateCacheContext> {
    if env::var_os("TURBOQ_NO_CACHE").is_some() {
        return None;
    }
    // プライマリパッケージは対象外（外部依存クレートのみ対象）
    if env::var_os("CARGO_PRIMARY_PACKAGE").is_some() || env::var_os("CARGO_PKG_NAME").is_none() {
        return None;
    }
    let build_out_dir = env::var_os("OUT_DIR").map(PathBuf::from);

    let args = &inv.rustc_args;
    let mut crate_name = None::<String>;
    let mut crate_types = Vec::<String>::new();
    let mut out_dir = None::<PathBuf>;
    let mut extra_filename = String::new();
    let mut entry_rs = None::<PathBuf>;
    let mut extern_files = Vec::<(String, PathBuf)>::new();
    let mut norm_args = Vec::<String>::new();

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();

        if s == "--crate-name" && i + 1 < args.len() {
            let name = args[i + 1].to_string_lossy().into_owned();
            if name.starts_with("build_script_") {
                return None;
            }
            crate_name = Some(name.clone());
            norm_args.push(format!("--crate-name={}", name));
            i += 2;
            continue;
        }
        if s == "--crate-type" && i + 1 < args.len() {
            let ct = args[i + 1].to_string_lossy().into_owned();
            for part in ct.split(',') {
                crate_types.push(part.to_string());
            }
            norm_args.push(format!("--crate-type={}", ct));
            i += 2;
            continue;
        }
        if let Some(ct) = s.strip_prefix("--crate-type=") {
            for part in ct.split(',') {
                crate_types.push(part.to_string());
            }
            norm_args.push(s.into_owned());
            i += 1;
            continue;
        }
        if s == "--out-dir" && i + 1 < args.len() {
            out_dir = Some(PathBuf::from(&args[i + 1]));
            i += 2;
            continue;
        }
        if let Some(od) = s.strip_prefix("--out-dir=") {
            out_dir = Some(PathBuf::from(od));
            i += 1;
            continue;
        }
        if s == "-L" && i + 1 < args.len() {
            // 検索パス自体はプロジェクト固有ディレクトリの為キーから除外（実体は --extern でハッシュ化）
            i += 2;
            continue;
        }
        if s.starts_with("-L") && s.len() > 2 {
            i += 1;
            continue;
        }
        if s == "--extern" && i + 1 < args.len() {
            let ext = args[i + 1].to_string_lossy();
            if let Some((alias, path_str)) = ext.split_once('=') {
                extern_files.push((alias.to_string(), PathBuf::from(path_str)));
            } else {
                norm_args.push(format!("--extern={}", ext));
            }
            i += 2;
            continue;
        }
        if let Some(ext) = s.strip_prefix("--extern=") {
            if let Some((alias, path_str)) = ext.split_once('=') {
                extern_files.push((alias.to_string(), PathBuf::from(path_str)));
            } else {
                norm_args.push(s.into_owned());
            }
            i += 1;
            continue;
        }
        if s == "-C" && i + 1 < args.len() {
            let c_opt = args[i + 1].to_string_lossy();
            if c_opt.starts_with("incremental=") || c_opt.starts_with("split-debuginfo=unpacked") {
                return None;
            }
            if let Some(ef) = c_opt.strip_prefix("extra-filename=") {
                extra_filename = ef.to_string();
            }
            // 動的負荷調停で変動する codegen-units は出力 ABI に影響しないためキーから除外
            if !c_opt.starts_with("codegen-units=") {
                norm_args.push(format!("-C{}", c_opt));
            }
            i += 2;
            continue;
        }
        if let Some(c_opt) = s.strip_prefix("-C")
            && !c_opt.is_empty()
        {
            if c_opt.starts_with("incremental=") || c_opt.starts_with("split-debuginfo=unpacked") {
                return None;
            }
            if let Some(ef) = c_opt.strip_prefix("extra-filename=") {
                extra_filename = ef.to_string();
            }
            if !c_opt.starts_with("codegen-units=") {
                norm_args.push(s.into_owned());
            }
            i += 1;
            continue;
        }
        if !s.starts_with('-') && s.ends_with(".rs") {
            entry_rs = Some(PathBuf::from(&args[i]));
            i += 1;
            continue;
        }

        norm_args.push(s.into_owned());
        i += 1;
    }

    let crate_name = crate_name?;
    let out_dir = out_dir?;
    let entry_rs = entry_rs?;
    if !entry_rs.exists() || crate_types.is_empty() {
        return None;
    }
    if !crate_types
        .iter()
        .all(|ct| matches!(ct.as_str(), "lib" | "rlib" | "proc-macro"))
    {
        return None;
    }

    let mut state: [u64; 4] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
    ];

    // 1. コンパイラバージョン
    let vv = cached_rustc_version(&inv.rustc_bin);
    mix_bytes(&mut state, QutritGate::Structure, vv.as_bytes());

    // 2. 正規化済みコンパイル引数
    for na in &norm_args {
        mix_bytes(&mut state, QutritGate::Operator, na.as_bytes());
    }

    // 3. Cargo パッケージ・フィーチャー環境変数
    let mut cargo_envs: Vec<(String, String)> = env::vars()
        .filter(|(k, _)| {
            k.starts_with("CARGO_PKG_")
                || k.starts_with("CARGO_FEATURE_")
                || k.starts_with("CARGO_CFG_")
        })
        .collect();
    cargo_envs.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, v) in &cargo_envs {
        mix_bytes(&mut state, QutritGate::Structure, k.as_bytes());
        mix_bytes(&mut state, QutritGate::SymbolOrLiteral, v.as_bytes());
    }

    // 4. 直接依存 `--extern` 成果物の内容ハッシュ
    extern_files.sort_by(|a, b| a.0.cmp(&b.0));
    for (alias, ext_path) in &extern_files {
        mix_bytes(&mut state, QutritGate::Structure, alias.as_bytes());
        let bytes = fs::read(ext_path).ok()?;
        mix_bytes(&mut state, QutritGate::SymbolOrLiteral, &bytes);
    }

    // 5. クレート内全ソースファイルの Qutrit 意味指紋
    let check_rt_out_dir = build_out_dir.is_some();
    let src_root = entry_rs.parent().unwrap_or_else(|| Path::new("."));
    let mut src_files = Vec::new();
    collect_all_files_sorted(src_root, &mut src_files);
    if src_files.is_empty() {
        src_files.push(entry_rs.clone());
    }
    src_files.sort();
    for f in &src_files {
        let rel = f
            .strip_prefix(src_root)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        mix_bytes(&mut state, QutritGate::Structure, rel.as_bytes());
        if !hash_file_fast(&mut state, f, check_rt_out_dir) {
            return None;
        }
    }

    // 6. build.rs の OUT_DIR 生成物検証・内容指紋（serde/libc等の空OUT_DIRやx11rb等の生成.rsに対応）
    if let Some(ref bod) = build_out_dir {
        mix_bytes(&mut state, QutritGate::Structure, b"__OUT_DIR_FILES__");
        if bod.exists() {
            let mut gen_files = Vec::new();
            collect_all_files_sorted(bod, &mut gen_files);
            if gen_files.len() >= 512 {
                return None;
            }
            gen_files.sort();
            for gf in &gen_files {
                if let Some(ext) = gf.extension().and_then(|e| e.to_str())
                    && matches!(ext, "so" | "dylib" | "dll")
                {
                    return None;
                }
                if gf.metadata().map(|m| m.len() > 8 * 1024 * 1024).unwrap_or(true) {
                    return None;
                }
                let rel = gf
                    .strip_prefix(bod)
                    .unwrap_or(gf)
                    .to_string_lossy()
                    .into_owned();
                mix_bytes(&mut state, QutritGate::Structure, rel.as_bytes());
                if !hash_file_fast(&mut state, gf, true) {
                    return None;
                }
            }
        }
    }

    let cache_key_hex = format!(
        "{:016x}{:016x}{:016x}{:016x}",
        state[0], state[1], state[2], state[3]
    );
    let cache_root = default_gate_cache_dir();
    let shard = &cache_key_hex[..2];
    let cache_entry_dir = cache_root.join(shard).join(&cache_key_hex);

    Some(GateCacheContext {
        cache_key_hex,
        crate_name,
        extra_filename,
        out_dir,
        build_out_dir,
        cache_entry_dir,
    })
}

/// キャッシュヒット時に成果物を `--out-dir` へ即時復元し、Cargo 向け JSON 通知を `stderr` に送出する。
pub fn try_restore_from_gate_cache(ctx: &GateCacheContext, trace_enabled: bool) -> bool {
    let manifest_path = ctx.cache_entry_dir.join("manifest.json");
    let Ok(raw_manifest) = fs::read_to_string(&manifest_path) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<CacheManifest>(&raw_manifest) else {
        return false;
    };
    if manifest.artifacts.is_empty() {
        return false;
    }

    let _ = fs::create_dir_all(&ctx.out_dir);
    let out_dir_str = ctx.out_dir.to_string_lossy();

    for art in &manifest.artifacts {
        let src_file = ctx.cache_entry_dir.join(&art.file_name);
        if !src_file.exists() {
            return false;
        }
        let dst_file = ctx.out_dir.join(&art.file_name);
        let _ = fs::remove_file(&dst_file);

        if art.is_dep_info {
            let Ok(dep_txt) = fs::read_to_string(&src_file) else {
                return false;
            };
            let mut rewritten = dep_txt.replace(OUT_DIR_PLACEHOLDER, &out_dir_str);
            if let Some(ref bod) = ctx.build_out_dir {
                rewritten = rewritten.replace(BUILD_OUT_DIR_PLACEHOLDER, &bod.to_string_lossy());
            }
            if fs::write(&dst_file, rewritten).is_err() {
                return false;
            }
        } else if fs::hard_link(&src_file, &dst_file).is_err()
            && fs::copy(&src_file, &dst_file).is_err()
        {
            return false;
        }
    }

    if !manifest.stderr_template.is_empty() {
        let mut restored_stderr = manifest
            .stderr_template
            .replace(OUT_DIR_PLACEHOLDER, &out_dir_str);
        if let Some(ref bod) = ctx.build_out_dir {
            restored_stderr =
                restored_stderr.replace(BUILD_OUT_DIR_PLACEHOLDER, &bod.to_string_lossy());
        }
        let _ = io::stderr().write_all(restored_stderr.as_bytes());
        let _ = io::stderr().flush();
    }

    if trace_enabled {
        let msg = format!(
            "[TurboQ:GateCache] HIT crate={} key={}",
            ctx.crate_name,
            &ctx.cache_key_hex[..12]
        );
        if manifest.stderr_template.trim_start().starts_with('{') {
            let note = serde_json::json!({
                "$message_type": "diagnostic",
                "message": msg,
                "code": null,
                "level": "warning",
                "spans": [],
                "children": [],
                "rendered": format!("note: {}\n", msg),
            });
            let _ = writeln!(io::stderr(), "{}", note);
        } else {
            let _ = writeln!(io::stderr(), "{}", msg);
        }
    }

    true
}

/// 正常コンパイル完了後に成果物と `stderr` 通知テンプレートをアトミックにゲートキャッシュへ格納する。
pub fn store_into_gate_cache(ctx: &GateCacheContext, raw_stderr: &[u8]) {
    let Ok(entries) = fs::read_dir(&ctx.out_dir) else {
        return;
    };

    let stem_plain = format!("{}{}", ctx.crate_name, ctx.extra_filename);
    let stem_lib = format!("lib{}{}", ctx.crate_name, ctx.extra_filename);

    let stage_dir = ctx
        .cache_entry_dir
        .with_extension(format!("tmp_{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    if fs::create_dir_all(&stage_dir).is_err() {
        return;
    }

    let out_dir_str = ctx.out_dir.to_string_lossy();
    let mut artifacts = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let matches_crate = fname.starts_with(&format!("{}.", stem_plain))
            || fname.starts_with(&format!("{}.", stem_lib));
        if !matches_crate {
            continue;
        }

        let is_dep_info = fname.ends_with(".d");
        let dst = stage_dir.join(fname);

        if is_dep_info {
            let Ok(dep_txt) = fs::read_to_string(&path) else {
                let _ = fs::remove_dir_all(&stage_dir);
                return;
            };
            let mut templated = dep_txt.replace(out_dir_str.as_ref(), OUT_DIR_PLACEHOLDER);
            if let Some(ref bod) = ctx.build_out_dir {
                let bod_str = bod.to_string_lossy();
                if !bod_str.is_empty() {
                    templated = templated.replace(bod_str.as_ref(), BUILD_OUT_DIR_PLACEHOLDER);
                }
            }
            if fs::write(&dst, templated).is_err() {
                let _ = fs::remove_dir_all(&stage_dir);
                return;
            }
        } else if fs::copy(&path, &dst).is_err() {
            let _ = fs::remove_dir_all(&stage_dir);
            return;
        }

        artifacts.push(CachedArtifactEntry {
            file_name: fname.to_string(),
            is_dep_info,
        });
    }

    if artifacts.is_empty() {
        let _ = fs::remove_dir_all(&stage_dir);
        return;
    }

    let stderr_str = String::from_utf8_lossy(raw_stderr);
    let mut stderr_template = stderr_str.replace(out_dir_str.as_ref(), OUT_DIR_PLACEHOLDER);
    if let Some(ref bod) = ctx.build_out_dir {
        let bod_str = bod.to_string_lossy();
        if !bod_str.is_empty() {
            stderr_template = stderr_template.replace(bod_str.as_ref(), BUILD_OUT_DIR_PLACEHOLDER);
        }
    }

    let manifest = CacheManifest {
        crate_name: ctx.crate_name.clone(),
        artifacts,
        stderr_template,
    };

    if let Ok(json_bytes) = serde_json::to_vec(&manifest)
        && fs::write(stage_dir.join("manifest.json"), json_bytes).is_ok()
    {
        if let Some(parent) = ctx.cache_entry_dir.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if ctx.cache_entry_dir.exists() || fs::rename(&stage_dir, &ctx.cache_entry_dir).is_err() {
            let _ = fs::remove_dir_all(&stage_dir);
        }
    } else {
        let _ = fs::remove_dir_all(&stage_dir);
    }
}
