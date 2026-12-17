//! `cgu_optimizer`: クレート内のモジュール・ジェネリクス依存グラフを抽出し、
//! 連続幾何学緩和（4次元単位球面上のPOCS引力・反発射影）により
//! 最適CGU数およびLLVMインライン閾値を算出・換装するモジュール。

use crate::WrapperInvocation;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// 抽出されたクレート依存グラフの統計・幾何学特徴量。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrateGraphMetrics {
    /// 検出されたモジュール（.rsファイル）数
    pub module_count: usize,
    /// モジュール間の依存エッジ総数
    pub edge_count: usize,
    /// ジェネリクス定義（`<T>` 等）の総数
    pub generic_item_count: usize,
    /// POCS幾何学緩和によって収束した平均カット応力（0.0〜1.0）
    pub cut_stress: f64,
    /// 導出された最適 `codegen-units` 数
    pub optimal_cgu: usize,
    /// リリース最適化時の推奨 LLVM inline-threshold
    pub inline_threshold: Option<usize>,
}

struct ModuleNode {
    content: String,
    generic_count: usize,
}

/// ディレクトリ配下の `.rs` ソースファイルを最大256件まで高速再帰収集する。
fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if out.len() >= 256 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 256 {
            break;
        }
        let p = entry.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

/// ソース文字列内のジェネリクス宣言数を軽量スキャンで数える。
fn count_generic_declarations(src: &str) -> usize {
    let keywords = ["fn ", "struct ", "enum ", "impl<", "trait "];
    let mut count = 0usize;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.contains("impl<") {
            count += 1;
            continue;
        }
        for kw in &keywords {
            if let Some(pos) = trimmed.find(kw) {
                let rest = &trimmed[pos + kw.len()..];
                // 関数・型名の直後に `<` が現れるかを検査
                let ident_end = rest
                    .find(|c: char| !c.is_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                if rest[ident_end..].starts_with('<') {
                    count += 1;
                    break;
                }
            }
        }
    }
    count
}

/// エントリポイントのソースファイルからクレート全体の依存グラフを走査し、
/// 4次元球面上のPOCS（凸射影反復）クラスタリングで最適CGUパラメータを計算する。
pub fn analyze_crate_geometry(entry_rs: &Path, host_cores: usize) -> CrateGraphMetrics {
    let base_dir = entry_rs.parent().unwrap_or_else(|| Path::new("."));
    let mut files = Vec::new();
    if base_dir.exists() {
        collect_rs_files(base_dir, &mut files);
    }
    if files.is_empty() && entry_rs.exists() {
        files.push(entry_rs.to_path_buf());
    }
    files.sort();

    let mut raw_modules: Vec<(String, String)> = Vec::with_capacity(files.len());
    for f in &files {
        let content = fs::read_to_string(f).unwrap_or_default();
        let stem = f
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("root")
            .to_string();
        let name = if stem == "mod" {
            f.parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("mod")
                .to_string()
        } else {
            stem
        };
        raw_modules.push((name, content));
    }

    let refs: Vec<(&str, &str)> = raw_modules
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    compute_pocs_geometry_from_sources(&refs, host_cores)
}

/// インメモリの `(モジュール名, ソースコード)` スライスから直接 POCS 幾何学クラスタリングを実行する。
pub fn compute_pocs_geometry_from_sources(
    modules: &[(&str, &str)],
    host_cores: usize,
) -> CrateGraphMetrics {
    let mut nodes: Vec<ModuleNode> = Vec::with_capacity(modules.len());
    let mut name_to_idx: HashMap<String, usize> = HashMap::new();

    for &(name, src) in modules {
        let generic_count = count_generic_declarations(src);
        let idx = nodes.len();
        name_to_idx.entry(name.to_string()).or_insert(idx);
        nodes.push(ModuleNode {
            content: src.to_string(),
            generic_count,
        });
    }

    let n = nodes.len();
    if n == 0 {
        return CrateGraphMetrics {
            module_count: 1,
            edge_count: 0,
            generic_item_count: 0,
            cut_stress: 0.0,
            optimal_cgu: 1,
            inline_threshold: Some(225),
        };
    }

    // モジュール間の参照エッジ行列を構築
    let mut adj = vec![vec![0.0f64; n]; n];
    let mut edge_count = 0usize;
    let total_generics: usize = nodes.iter().map(|nd| nd.generic_count).sum();

    for i in 0..n {
        for (target_name, &j) in &name_to_idx {
            if i == j || target_name == "lib" || target_name == "main" {
                continue;
            }
            let p_crate = format!("crate::{}", target_name);
            let p_super = format!("super::{}", target_name);
            let p_mod = format!("mod {};", target_name);
            let p_path = format!("{}::", target_name);

            let mut weight = 0.0;
            if nodes[i].content.contains(&p_crate) || nodes[i].content.contains(&p_super) {
                weight += 2.0;
            }
            if nodes[i].content.contains(&p_path) {
                weight += 1.5;
            }
            if nodes[i].content.contains(&p_mod) {
                // 単なる `pub mod m0;` 宣言のみの場合は弱い構造リンク（0.25）に留め、相互importと区別する
                weight += 0.25;
            }

            if weight > 0.0 {
                edge_count += 1;
                // ジェネリクスを持つモジュールへの参照は単相化重複コストが高いため結合引力を強化
                let generic_boost = 1.0 + 0.5 * (nodes[i].generic_count + nodes[j].generic_count) as f64;
                let w = weight * generic_boost;
                adj[i][j] += w;
                adj[j][i] += w;
            }
        }
    }

    // 4次元単位球面 S^3 上への決定的初期配置と POCS 反復（引力＋反発＋球面正規化射影）
    let mut pos = vec![[0.0f64; 4]; n];
    for (i, p) in pos.iter_mut().enumerate() {
        let theta = (i as f64 + 1.0) * 2.399963229728653; // 黄金角分散
        let phi = (i as f64 + 0.5) / (n as f64);
        p[0] = theta.cos() * (1.0 - phi * phi).sqrt();
        p[1] = theta.sin() * (1.0 - phi * phi).sqrt();
        p[2] = phi;
        p[3] = ((i * 7 + 3) % 11) as f64 * 0.09 - 0.45;
        normalize4(p);
    }

    for _iter in 0..16 {
        let prev = pos.clone();
        for i in 0..n {
            let mut force = [0.0f64; 4];
            for j in 0..n {
                if i == j {
                    continue;
                }
                let w = adj[i][j];
                if w > 0.5 {
                    // 強い相互参照・ジェネリクス共有は同一CGUへ引き寄せる引力
                    for d in 0..4 {
                        force[d] += 0.18 * w * (prev[j][d] - prev[i][d]);
                    }
                } else {
                    // 疎結合モジュール同士は並列コンパイルのため球面上で反発分散させる
                    for d in 0..4 {
                        force[d] -= 0.06 * (prev[j][d] - prev[i][d]);
                    }
                }
            }
            for d in 0..4 {
                pos[i][d] = prev[i][d] + force[d];
            }
            normalize4(&mut pos[i]);
        }
    }

    // 球面上のコサイン類似度 > 0.72 のノード同士を同一CGUクラスタに凝縮（Union-Find的貪欲クラスタリング）
    let mut cluster_id: Vec<Option<usize>> = vec![None; n];
    let mut cluster_count = 0usize;
    for i in 0..n {
        if cluster_id[i].is_none() {
            let cid = cluster_count;
            cluster_count += 1;
            cluster_id[i] = Some(cid);
            for j in (i + 1)..n {
                if cluster_id[j].is_none() && dot4(&pos[i], &pos[j]) > 0.72 {
                    cluster_id[j] = Some(cid);
                }
            }
        }
    }

    // クラスタ境界を跨ぐエッジ応力（Cut Stress）を算出
    let mut total_weight = 0.0f64;
    let mut cut_weight = 0.0f64;
    for i in 0..n {
        for j in (i + 1)..n {
            let w = adj[i][j];
            total_weight += w;
            if cluster_id[i] != cluster_id[j] {
                cut_weight += w;
            }
        }
    }
    let cut_stress = if total_weight > 0.0 {
        (cut_weight / total_weight).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let max_parallel = host_cores.clamp(1, 16);
    // ジェネリクス密度が非常に高い場合は重複単相化を抑えるためさらに上限を絞る
    let generic_density = total_generics as f64 / (n as f64);
    let raw_cgu = if generic_density >= 1.5 && cut_stress < 0.5 {
        cluster_count.min(2)
    } else {
        cluster_count
    };
    let optimal_cgu = raw_cgu.clamp(1, max_parallel);

    let inline_threshold = Some(if generic_density >= 1.5 { 275 } else { 225 });

    CrateGraphMetrics {
        module_count: n,
        edge_count,
        generic_item_count: total_generics,
        cut_stress,
        optimal_cgu,
        inline_threshold,
    }
}

fn dot4(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

fn normalize4(v: &mut [f64; 4]) {
    let norm = dot4(v, v).sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    } else {
        *v = [1.0, 0.0, 0.0, 0.0];
    }
}

/// `rustc` 呼び出しがバージョン照会・プローブ・ビルドスクリプト等の非最適化対象かを判定する。
fn should_skip_optimization(args: &[OsString]) -> bool {
    if std::env::var_os("TURBOQ_DISABLE_CGU").is_some() {
        return true;
    }
    let mut is_build_script = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy();
        if s == "-vV" || s == "--version" || s == "-V" || s == "--help" || s == "-h" {
            return true;
        }
        if s == "--print" || s.starts_with("--print=") {
            return true;
        }
        if s == "--crate-name"
            && let Some(name) = iter.next()
            && name.to_string_lossy().starts_with("build_script_")
        {
            is_build_script = true;
        }
        if s == "--crate-type"
            && let Some(ct) = iter.next()
            && ct.to_string_lossy() == "proc-macro"
        {
            return true;
        }
    }
    is_build_script
}

/// 引数リストからエントリ `.rs` ファイルパスを特定する。
fn find_entry_rs_path(args: &[OsString]) -> Option<PathBuf> {
    for arg in args {
        let s = arg.to_string_lossy();
        if !s.starts_with('-') && s.ends_with(".rs") {
            let p = PathBuf::from(arg);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// `--target` 引数からクロスコンパイル／組み込みベアメタルターゲットかを判定する。
fn is_embedded_target(args: &[OsString]) -> bool {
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
            if t.contains("-none")
                || t.starts_with("thumbv")
                || t.starts_with("avr")
                || t.starts_with("msp430")
                || t.starts_with("xtensa")
                || t.starts_with("riscv32")
                || t.starts_with("bpf")
            {
                return true;
            }
        }
    }
    false
}

/// 現在のプロセスがプライマリパッケージ（または単体 `rustc` 直接呼び出し）かを OS 非依存で判定する。
fn detect_is_primary_package() -> bool {
    if std::env::var_os("CARGO_PRIMARY_PACKAGE").is_some() {
        return true;
    }
    // Cargo 管理外（単体 rustc 呼び出しやテスト直実行）もプライマリ扱い
    std::env::var_os("CARGO_PKG_NAME").is_none()
}

/// `WrapperInvocation` を検査し、最適化対象であればポータブルな幾何学最適化で `rustc` 引数を換装する。
pub fn optimize_cgu_invocation(
    inv: &WrapperInvocation,
) -> (WrapperInvocation, Option<CrateGraphMetrics>) {
    optimize_cgu_invocation_for_active_jobs(inv, 1)
}

/// 現在の並走 `rustc` ジョブ数を指定して最適化する本番エントリポイント。
pub fn optimize_cgu_invocation_for_active_jobs(
    inv: &WrapperInvocation,
    active_jobs: usize,
) -> (WrapperInvocation, Option<CrateGraphMetrics>) {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let is_primary = detect_is_primary_package();
    optimize_cgu_invocation_with_load(inv, is_primary, cores, active_jobs)
}

/// プライマリ判定およびコア数を明示指定して最適化を行う互換エントリポイント（単独走行 `active_jobs=1`）。
pub fn optimize_cgu_invocation_with_context(
    inv: &WrapperInvocation,
    is_primary_package: bool,
    host_cores: usize,
) -> (WrapperInvocation, Option<CrateGraphMetrics>) {
    optimize_cgu_invocation_with_load(inv, is_primary_package, host_cores, 1)
}

/// プライマリ判定・コア数・現在並走数を明示指定して最適化を行う純粋エントリポイント。
pub fn optimize_cgu_invocation_with_load(
    inv: &WrapperInvocation,
    is_primary_package: bool,
    host_cores: usize,
    active_jobs: usize,
) -> (WrapperInvocation, Option<CrateGraphMetrics>) {
    if should_skip_optimization(&inv.rustc_args) {
        return (inv.clone(), None);
    }

    let embedded = is_embedded_target(&inv.rustc_args);
    let strict_opt = std::env::var_os("TURBOQ_STRICT_OPT").is_some();
    let mut is_release_opt = false;
    let mut has_any_crate_type = false;
    let mut is_bin_crate = false;
    let mut has_lto = false;
    let mut has_embed_bitcode = false;
    let mut has_debuginfo = false;
    let mut has_strip = false;
    let mut has_llvm_args = false;

    let mut new_args: Vec<OsString> = Vec::with_capacity(inv.rustc_args.len() + 8);
    let mut i = 0;
    while i < inv.rustc_args.len() {
        let s = inv.rustc_args[i].to_string_lossy();

        if s == "--crate-type" && i + 1 < inv.rustc_args.len() {
            has_any_crate_type = true;
            if inv.rustc_args[i + 1].to_string_lossy() == "bin" {
                is_bin_crate = true;
            }
        } else if let Some(ct) = s.strip_prefix("--crate-type=") {
            has_any_crate_type = true;
            if ct == "bin" {
                is_bin_crate = true;
            }
        } else if s == "-g" {
            has_debuginfo = true;
        }

        // `-C <opt>` (2トークン形式) の検査と換装
        if s == "-C" && i + 1 < inv.rustc_args.len() {
            let next_s = inv.rustc_args[i + 1].to_string_lossy();
            if next_s.starts_with("codegen-units=") {
                i += 2;
                continue;
            }
            if matches!(
                next_s.as_ref(),
                "opt-level=2" | "opt-level=3" | "opt-level=s" | "opt-level=z"
            ) {
                is_release_opt = true;
                // 外部依存クレートの過剰な opt-level=3（重たいループ展開・バイナリ肥大化）を
                // ポータブルかつ実行性能を維持できる opt-level=2 へ最適化（TURBOQ_STRICT_OPT時は無効）
                if !is_primary_package && !embedded && !strict_opt && next_s == "opt-level=3" {
                    new_args.push(OsString::from("-C"));
                    new_args.push(OsString::from("opt-level=2"));
                    i += 2;
                    continue;
                }
            }
            if next_s == "lto"
                || (next_s.starts_with("lto=") && next_s != "lto=off" && next_s != "lto=no" && next_s != "lto=false")
                || next_s.starts_with("linker-plugin-lto")
            {
                has_lto = true;
            }
            if next_s.starts_with("embed-bitcode=") {
                has_embed_bitcode = true;
            }
            if next_s.starts_with("debuginfo=") && next_s != "debuginfo=0" && next_s != "debuginfo=none" {
                has_debuginfo = true;
            }
            if next_s.starts_with("strip=") {
                has_strip = true;
            }
            if next_s.starts_with("llvm-args=") {
                has_llvm_args = true;
            }
        }

        // `-C<opt>` (1トークン形式) の検査と換装
        if s.starts_with("-Ccodegen-units=") {
            i += 1;
            continue;
        }
        if matches!(
            s.as_ref(),
            "-Copt-level=2" | "-Copt-level=3" | "-Copt-level=s" | "-Copt-level=z"
        ) {
            is_release_opt = true;
            if !is_primary_package && !embedded && !strict_opt && s == "-Copt-level=3" {
                new_args.push(OsString::from("-Copt-level=2"));
                i += 1;
                continue;
            }
        }
        if s == "-Clto"
            || (s.starts_with("-Clto=") && s != "-Clto=off" && s != "-Clto=no" && s != "-Clto=false")
            || s.starts_with("-Clinker-plugin-lto")
        {
            has_lto = true;
        }
        if s.starts_with("-Cembed-bitcode=") {
            has_embed_bitcode = true;
        }
        if s.starts_with("-Cdebuginfo=") && s != "-Cdebuginfo=0" && s != "-Cdebuginfo=none" {
            has_debuginfo = true;
        }
        if s.starts_with("-Cstrip=") {
            has_strip = true;
        }
        if s.starts_with("-Cllvm-args=") {
            has_llvm_args = true;
        }

        new_args.push(inv.rustc_args[i].clone());
        i += 1;
    }

    // rustc の仕様上 --crate-type 未指定時のデフォルトは bin クレート
    let effective_is_bin = is_bin_crate || !has_any_crate_type;

    // 1. 外部依存クレート高速パス: 並走負荷連動アニーリングで単相化重複爆発を抑止し bitcode 省略を適用
    let mut metrics = if !is_primary_package {
        let base_cgu = if embedded {
            host_cores.clamp(1, 2)
        } else {
            host_cores.clamp(1, 16)
        };
        let annealed_cgu = if embedded {
            base_cgu
        } else {
            crate::load_annealer::anneal_cgu_under_load(base_cgu, active_jobs, host_cores, 0.0)
        };
        CrateGraphMetrics {
            module_count: 0,
            edge_count: 0,
            generic_item_count: 0,
            cut_stress: 0.0,
            optimal_cgu: annealed_cgu,
            inline_threshold: if embedded { Some(100) } else { None },
        }
    } else {
        // 2. プライマリパッケージ: mtimeキャッシュ付き4次元球面POCS幾何学クラスタリング＋負荷調停
        let Some(entry_rs) = find_entry_rs_path(&inv.rustc_args) else {
            return (inv.clone(), None);
        };
        let geom_cache_dir = crate::load_annealer::default_runtime_dir().join("geom_cache");
        let (mut m, _hit) =
            crate::load_annealer::analyze_crate_geometry_cached(&entry_rs, host_cores, &geom_cache_dir);
        if !embedded && m.module_count >= 6 {
            let min_parallel = (host_cores / 2).clamp(2, 8);
            if m.optimal_cgu < min_parallel {
                m.optimal_cgu = min_parallel;
            }
        }
        if !embedded && active_jobs > 1 {
            let gd = m.generic_item_count as f64 / (m.module_count.max(1) as f64);
            m.optimal_cgu =
                crate::load_annealer::anneal_cgu_under_load(m.optimal_cgu, active_jobs, host_cores, gd);
        }
        m
    };

    // 組み込みベアメタルターゲットはコードサイズ・フラッシュ制約保護を最優先
    if embedded {
        metrics.optimal_cgu = metrics.optimal_cgu.clamp(1, 2);
        metrics.inline_threshold = Some(100);
    } else if std::env::var_os("TURBOQ_COMPACT").is_some() {
        metrics.inline_threshold = Some(100);
    } else {
        // 一般利用デフォルトではLLVM最適化時間とバイナリ肥大化を防ぐため過剰なインライン引き上げを行わない
        metrics.inline_threshold = None;
    }

    // 最適 codegen-units を注入
    new_args.push(OsString::from("-C"));
    new_args.push(OsString::from(format!("codegen-units={}", metrics.optimal_cgu)));

    // LTO未指定かつ明示指定がない場合、不要なLLVMビットコード書き出しを省略してビルド高速化
    if !has_lto && !has_embed_bitcode {
        new_args.push(OsString::from("-C"));
        new_args.push(OsString::from("embed-bitcode=no"));
    }

    // 組み込みまたはコンパクト指定時かつ既存 llvm-args がない場合、インライン閾値を注入
    if is_release_opt
        && !has_llvm_args
        && let Some(thresh) = metrics.inline_threshold
    {
        new_args.push(OsString::from("-C"));
        new_args.push(OsString::from(format!(
            "llvm-args=-inline-threshold={}",
            thresh
        )));
    }

    // 一般利用のリリースバイナリ（非組み込み・デバッグ情報未指定）:
    // TURBOQ_STRIP が明示指定された場合は既存の strip 設定を上書き、未指定時は既存 strip を尊重する
    if is_release_opt && effective_is_bin && !embedded && !has_debuginfo {
        if let Ok(explicit_strip) = std::env::var("TURBOQ_STRIP") {
            let mode = explicit_strip.trim();
            if matches!(mode, "symbols" | "debuginfo" | "none") {
                new_args.push(OsString::from("-C"));
                new_args.push(OsString::from(format!("strip={}", mode)));
            }
        } else if !has_strip {
            new_args.push(OsString::from("-C"));
            new_args.push(OsString::from("strip=debuginfo"));
        }
    }

    let final_args = crate::linker_boost::inject_linker_and_debug_boosts(
        &new_args,
        crate::linker_boost::detect_host_fast_linker(),
        is_release_opt,
        cfg!(target_os = "linux"),
    );

    (
        WrapperInvocation {
            rustc_bin: inv.rustc_bin.clone(),
            rustc_args: final_args,
        },
        Some(metrics),
    )
}

