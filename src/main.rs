//! `turboq-wrapper` エントリポイント。
//! Cargo の `RUSTC_WRAPPER` として動作し、
//! ① ゲート式意味等価キャッシュ ➔ ② アニーリング式負荷連動CGU調停 ➔ ③ 高速リンカ注入
//! ➔ ④ 非ブロッキング透過実行 ➔ ⑤ エラー時 Dual Injection 診断 を統合実行する。

use serde_json::json;
use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use turboq::cgu_optimizer::optimize_cgu_invocation_for_active_jobs;
use turboq::diag::{build_dual_injection_report, fetch_json_diagnostics, has_json_error_format};
use turboq::gate_cache::{
    prepare_gate_cache_context, store_into_gate_cache, try_restore_from_gate_cache,
};
use turboq::load_annealer::SlotPool;
use turboq::parse_wrapper_args;
use turboq::stream_exec::execute_rustc_live;

fn main() -> ExitCode {
    let raw_args: Vec<OsString> = env::args_os().skip(1).collect();
    let parsed_inv = parse_wrapper_args(&raw_args);
    let trace_enabled = env::var_os("TURBOQ_TRACE").is_some_and(|v| v == "1" || v == "true");

    // 0. `clippy-driver` / `miri` 等 rustc 以外の外部ドライバは一切のフラグ改変・キャッシュをせず完全透過パススルー
    if parsed_inv.is_external_driver() {
        return match execute_rustc_live(&parsed_inv) {
            Ok(out) => match out.status.code() {
                Some(code) => ExitCode::from((code & 0xff) as u8),
                None => ExitCode::from(1),
            },
            Err(err) => {
                let _ = writeln!(
                    io::stderr(),
                    "[turboq-wrapper] 外部ドライバの起動に失敗しました ({:?}): {}",
                    parsed_inv.rustc_bin,
                    err
                );
                ExitCode::from(1)
            }
        };
    }

    // 1. ゲート式・意味等価 Qutrit ゲート指紋キャッシュ判定（HIT時は rustc 起動ゼロで即時完了）
    let gate_ctx = prepare_gate_cache_context(&parsed_inv);
    if let Some(ref ctx) = gate_ctx
        && try_restore_from_gate_cache(ctx, trace_enabled)
    {
        return ExitCode::SUCCESS;
    }

    // 2. 実行スロット獲得 ＆ アニーリング式負荷連動 CGU 調停 ＋ 高速リンカ注入
    let slot_guard = SlotPool::default().acquire();
    let (inv, cgu_metrics) =
        optimize_cgu_invocation_for_active_jobs(&parsed_inv, slot_guard.active_count());

    let json_mode = has_json_error_format(&inv.rustc_args);

    // 3. 非ブロッキング透過ストリーミング実行（Cargo パイプライン並列を維持）
    match execute_rustc_live(&inv) {
        Ok(out) => {
            if trace_enabled && let Some(ref m) = cgu_metrics {
                let msg = format!(
                    "[TurboQ:CGU] active_jobs={} modules={} edges={} generics={} stress={:.3} -> optimal codegen-units={}",
                    slot_guard.active_count(),
                    m.module_count,
                    m.edge_count,
                    m.generic_item_count,
                    m.cut_stress,
                    m.optimal_cgu
                );
                if json_mode {
                    let diag_json = json!({
                        "$message_type": "diagnostic",
                        "message": msg,
                        "code": null,
                        "level": "warning",
                        "spans": [],
                        "children": [],
                        "rendered": format!("note: {}\n", msg),
                    });
                    let _ = writeln!(io::stderr(), "{}", diag_json);
                } else {
                    let _ = writeln!(io::stderr(), "{}", msg);
                }
            }

            if out.status.success() {
                // 4a. 正常ビルド完了時: 外部依存クレートの成果物をゲート指紋キャッシュへ格納
                if let Some(ref ctx) = gate_ctx {
                    store_into_gate_cache(ctx, &out.stderr);
                }
            } else {
                // 4b. コンパイル失敗時: Dual Injection 診断エンジンを起動
                let json_source = if json_mode {
                    Some(String::from_utf8_lossy(&out.stderr).into_owned())
                } else {
                    fetch_json_diagnostics(&inv)
                };

                if let Some(ref json_lines) = json_source
                    && let Some(report) = build_dual_injection_report(json_lines)
                {
                    let _ = io::stderr().write_all(report.as_bytes());
                }
            }

            match out.status.code() {
                Some(code) => ExitCode::from((code & 0xff) as u8),
                None => ExitCode::from(1),
            }
        }
        Err(err) => {
            let _ = writeln!(
                io::stderr(),
                "[turboq-wrapper] rustc の起動に失敗しました ({:?}): {}",
                inv.rustc_bin,
                err
            );
            ExitCode::from(1)
        }
    }
}
