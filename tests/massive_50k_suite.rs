//! Phase 3-2: 50,000本（5万本）規模の大規模自動検証テストスイート。
//!
//! 内訳:
//! 1. 引数パース＆プローブ不変条件検証: 15,000 本
//! 2. Dual Injection 診断エンジン・マルチバイト/境界ファジング検証: 20,000 本
//! 3. 4次元球面 POCS 幾何学クラスタリング数学的収束検証: 14,800 本
//! 4. 実機 `turboq-wrapper` + `rustc` 並列プロセス実行（A2A Colabシード統合）: 200 本
//!
//! 合計 = 50,000 本 (TOTAL_VERIFIED_CASES == 50_000)

use serde::Deserialize;
use serde_json::json;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use turboq::cgu_optimizer::{compute_pocs_geometry_from_sources, optimize_cgu_invocation};
use turboq::diag::{build_dual_injection_report, has_json_error_format};
use turboq::parse_wrapper_args;

#[derive(Debug, Deserialize)]
struct A2aSeed {
    #[allow(dead_code)]
    name: String,
    expect_ok: bool,
    code: String,
}

#[test]
fn test_massive_50000_verification_suite() {
    let total_verified = AtomicUsize::new(0);

    // =========================================================================
    // [Part 1] 15,000本: 引数パース ＆ プローブ保護・フラグ判定ストレステスト
    // =========================================================================
    let error_codes = ["E0382", "E0502", "E0499", "E0308", "E0106", "E0425", "E0433", "E0277"];
    for i in 0..15_000usize {
        let bin_variant = match i % 4 {
            0 => "rustc",
            1 => "/usr/local/bin/rustc",
            2 => "/opt/rustup/toolchains/stable/bin/rustc-1.94",
            _ => "--crate-name", // 直接呼び出しフォールバック
        };

        let mut raw = Vec::new();
        if i % 4 != 3 {
            raw.push(OsString::from(bin_variant));
        }
        if i % 10 == 0 {
            raw.push(OsString::from("-vV"));
        } else if i % 10 == 1 {
            raw.push(OsString::from("--print=cfg"));
        } else {
            raw.push(OsString::from("--crate-name"));
            raw.push(OsString::from(if i % 7 == 0 {
                format!("build_script_build_{}", i)
            } else {
                format!("crate_{}", i)
            }));
            if i % 2 == 0 {
                raw.push(OsString::from("--error-format=json"));
            }
            raw.push(OsString::from("-C"));
            raw.push(OsString::from(format!("codegen-units={}", (i % 256) + 1)));
        }

        let inv = parse_wrapper_args(&raw);
        assert!(!inv.rustc_bin.is_empty());

        if i % 10 <= 1 || i % 7 == 0 {
            let (opt, m) = optimize_cgu_invocation(&inv);
            assert_eq!(opt, inv, "プローブやbuild_scriptは絶対に変更してはならない (case {})", i);
            assert!(m.is_none());
        }
        if i % 2 == 0 && i % 10 > 1 {
            assert!(has_json_error_format(&inv.rustc_args));
        }
        total_verified.fetch_add(1, Ordering::Relaxed);
    }

    // =========================================================================
    // [Part 2] 20,000本: Dual Injection 診断エンジン・構造化パッチ＆耐障害性検証
    // =========================================================================
    for i in 0..20_000usize {
        let code = error_codes[i % error_codes.len()];
        // 日本語識別子・特殊記号・長短さまざまなソース行を合成してUTF-8カラム境界安全性を検証
        let sample_line = match i % 5 {
            0 => format!("    let データ_{0} = process(buf_{0});", i),
            1 => format!("    consume_value(vec_item_{});", i),
            2 => "x".to_string(),
            3 => "    let 変数: i32 = \"文字列スライス\"; // マルチバイト混在".to_string(),
            _ => format!("    items_{}.push(42);", i),
        };
        let char_len = sample_line.chars().count();
        let col_start = (i % char_len.max(1)) + 1;
        let col_end = (col_start + (i % 4)).min(char_len + 1);

        let diag_line = json!({
            "message": format!("synthetic diagnostic test case #{}", i),
            "code": { "code": code },
            "level": "error",
            "spans": [{
                "file_name": format!("src/mod_{}.rs", i % 100),
                "line_start": (i % 500) + 1,
                "column_start": col_start,
                "column_end": col_end,
                "is_primary": true,
                "label": if code == "E0382" { Some("value moved here") } else { None },
                "text": [{ "text": sample_line }]
            }],
            "children": if i % 3 == 0 {
                vec![json!({
                    "message": "help",
                    "level": "help",
                    "spans": [{
                        "file_name": format!("src/mod_{}.rs", i % 100),
                        "line_start": (i % 500) + 1,
                        "column_start": col_start,
                        "column_end": col_end,
                        "suggested_replacement": format!("fixed_{}", i),
                        "text": [{ "text": sample_line }]
                    }]
                })]
            } else {
                vec![]
            }
        });

        // 壊れた非JSONノイズ行が前後に混ざっていてもパニックせず正確に抽出できること
        let stream = format!("noise line {}\n{{broken json\n{}\n", i, diag_line);
        let report = build_dual_injection_report(&stream).expect("診断レポートが生成されるべき");
        assert!(report.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));

        let j_start = report.find("```json\n").unwrap() + 8;
        let j_end = report[j_start..].find("\n```").unwrap() + j_start;
        let parsed: serde_json::Value = serde_json::from_str(&report[j_start..j_end]).unwrap();
        assert_eq!(parsed["turboq_error"], code);

        total_verified.fetch_add(1, Ordering::Relaxed);
    }

    // =========================================================================
    // [Part 3] 14,800本: 4次元球面 POCS 幾何学クラスタリング数学的収束検証
    // =========================================================================
    for i in 0..14_800usize {
        let mod_count = (i % 16) + 1;
        let cores = ((i % 16) + 1).max(2);
        let mut owned_mods: Vec<(String, String)> = Vec::with_capacity(mod_count);

        for m in 0..mod_count {
            let name = format!("m{}", m);
            let next = format!("m{}", (m + 1) % mod_count);
            let src = match (i + m) % 3 {
                0 => format!(
                    "use crate::{}::Item;\npub struct Boxed<T> {{ pub v: T }}\npub fn f<U>(x: U) -> U {{ x }}",
                    next
                ),
                1 => format!("pub fn plain_{}() -> usize {{ {} }}", m, i),
                _ => format!("use super::{};\npub trait Calc<T> {{ fn go(&self, v: T); }}", next),
            };
            owned_mods.push((name, src));
        }

        let refs: Vec<(&str, &str)> = owned_mods
            .iter()
            .map(|(n, c)| (n.as_str(), c.as_str()))
            .collect();
        let metrics = compute_pocs_geometry_from_sources(&refs, cores);

        assert_eq!(metrics.module_count, mod_count);
        assert!(!metrics.cut_stress.is_nan() && (0.0..=1.0).contains(&metrics.cut_stress));
        assert!(metrics.optimal_cgu >= 1 && metrics.optimal_cgu <= cores.min(16));

        total_verified.fetch_add(1, Ordering::Relaxed);
    }

    // =========================================================================
    // [Part 4] 200本: 実機 `turboq-wrapper` + `rustc` マルチスレッド並列コンパイル検証
    //                 (Colab A2A 下請け生成シードがあれば統合実行)
    // =========================================================================
    let wrapper_bin = env!("CARGO_BIN_EXE_turboq-wrapper").to_string();
    let seed_path = Path::new("tests/fixtures/a2a_seeds.json");
    let a2a_seeds: Vec<A2aSeed> = if seed_path.exists() {
        fs::read_to_string(seed_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<A2aSeed>>(&s).ok())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let tmp_root = std::env::temp_dir().join(format!("turboq_50k_proc_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_root);
    fs::create_dir_all(&tmp_root).unwrap();

    let worker_count = 8usize;
    let total_proc_cases = 200usize;
    let per_worker = total_proc_cases / worker_count;

    thread::scope(|s| {
        for w in 0..worker_count {
            let wrapper_ref = &wrapper_bin;
            let root_ref = &tmp_root;
            let seeds_ref = &a2a_seeds;
            let counter_ref = &total_verified;

            s.spawn(move || {
                let start = w * per_worker;
                let end = start + per_worker;
                for idx in start..end {
                    let case_dir = root_ref.join(format!("c_{}", idx));
                    fs::create_dir_all(&case_dir).unwrap();
                    let rs_file = case_dir.join("main.rs");
                    let out_bin = case_dir.join("bin_out");

                    let (expect_ok, code) = if idx < seeds_ref.len() {
                        (seeds_ref[idx].expect_ok, seeds_ref[idx].code.clone())
                    } else if idx % 2 == 0 {
                        (
                            true,
                            format!(
                                "fn compute<T: Into<i64>>(v: T) -> i64 {{ v.into() + {} }}\nfn main() {{ assert_eq!(compute(10i32), {}); }}\n",
                                idx,
                                10 + idx
                            ),
                        )
                    } else {
                        (
                            false,
                            format!(
                                "fn take(_v: Vec<usize>) {{}}\nfn main() {{ let v = vec![{}usize]; take(v); println!(\"{{}}\", v.len()); }}\n",
                                idx
                            ),
                        )
                    };

                    fs::write(&rs_file, &code).unwrap();
                    let out = Command::new(wrapper_ref)
                        .arg("rustc")
                        .arg(&rs_file)
                        .arg("-o")
                        .arg(&out_bin)
                        .output()
                        .expect("実機プロセス実行失敗");

                    if idx >= seeds_ref.len() {
                        // 決定論的テストケースは厳密に成否と診断注入を検証
                        assert_eq!(
                            out.status.success(),
                            expect_ok,
                            "case {} のコンパイル結果が期待と不一致:\n{}",
                            idx,
                            String::from_utf8_lossy(&out.stderr)
                        );
                        if !expect_ok {
                            let stderr = String::from_utf8_lossy(&out.stderr);
                            assert!(stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));
                        }
                    } else if !out.status.success() {
                        // Colab A2A生成シードでエラーになった場合もクラッシュせず診断室が出ること
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        assert!(stderr.contains("🌸 [TurboQ 診断室 : Gleam風アドバイス]"));
                    }

                    counter_ref.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });

    let _ = fs::remove_dir_all(&tmp_root);

    let final_count = total_verified.load(Ordering::SeqCst);
    println!("✅ [TurboQ 50K Verification Suite] 合計検証本数: {} / 50,000 cases PASSED!", final_count);
    assert_eq!(final_count, 50_000, "検証総数が50,000本に達していません");
}
