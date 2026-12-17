//! `qplus-diag`: RustコンパイラのJSON診断出力を解析し、
//! Gleam風の親切解説とLLM向け構造化パッチ（Dual Injection）を生成するモジュール。

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs;
use std::process::Command;

use crate::WrapperInvocation;

/// `rustc --error-format=json` のトップレベル診断オブジェクト（必要最小限フィールド）。
#[derive(Debug, Deserialize)]
struct RustcDiagnostic {
    #[serde(default)]
    message: String,
    #[serde(default)]
    code: Option<DiagnosticCode>,
    #[serde(default)]
    level: String,
    #[serde(default)]
    spans: Vec<DiagnosticSpan>,
    #[serde(default)]
    children: Vec<RustcDiagnostic>,
}

#[derive(Debug, Deserialize)]
struct DiagnosticCode {
    code: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DiagnosticSpan {
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    line_start: usize,
    #[serde(default)]
    column_start: usize,
    #[serde(default)]
    column_end: usize,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    suggested_replacement: Option<String>,
    #[serde(default)]
    text: Vec<SpanText>,
}

#[derive(Debug, Clone, Deserialize)]
struct SpanText {
    #[serde(default)]
    text: String,
}

/// LLM向けにシリアライズして出力するクイックパッチ構造体。
#[derive(Debug, Serialize)]
pub struct LlmQuickPatch {
    pub turboq_error: String,
    pub message: String,
    pub target_file: String,
    pub line: usize,
    pub confidence: f64,
    pub suggested_replacement: ReplacementPair,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantum_solver_engine: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ReplacementPair {
    pub original: String,
    pub replacement: String,
}

/// 引数リストに `--error-format=json` 相当が含まれているかを判定する。
pub fn has_json_error_format(args: &[OsString]) -> bool {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy();
        if s.starts_with("--error-format=") && s.contains("json") {
            return true;
        }
        if s == "--error-format"
            && let Some(next_val) = iter.next()
            && next_val.to_string_lossy().contains("json")
        {
            return true;
        }
    }
    false
}

/// `--error-format=json` でのメタデータ再検査用に、競合する `-o` / `--out-dir` / `--error-format` / `--emit` を安全に除去し、`--emit=metadata` を付与する。
pub fn sanitize_args_for_metadata_diag(args: &[OsString]) -> Vec<OsString> {
    let mut filtered: Vec<OsString> = Vec::with_capacity(args.len() + 4);
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = arg.to_string_lossy();
        if s == "-o" || s == "--out-dir" || s == "--error-format" || s == "--emit" {
            skip_next = true;
            continue;
        }
        if s.starts_with("--error-format=")
            || s.starts_with("--out-dir=")
            || s.starts_with("--emit=")
        {
            continue;
        }
        filtered.push(arg.clone());
    }
    filtered.push(OsString::from("--error-format=json"));
    filtered.push(OsString::from("--emit=metadata"));
    filtered
}

/// `--error-format=json` が未指定の単体呼び出し失敗時に、JSON診断のみを高速再取得する。
pub fn fetch_json_diagnostics(inv: &WrapperInvocation) -> Option<String> {
    let tmp_dir = std::env::temp_dir().join(format!("turboq_diag_meta_{}", std::process::id()));
    let _ = fs::create_dir_all(&tmp_dir);

    let mut filtered = sanitize_args_for_metadata_diag(&inv.rustc_args);
    filtered.push(OsString::from("--out-dir"));
    filtered.push(tmp_dir.as_os_str().to_os_string());

    let output = Command::new(&inv.rustc_bin).args(&filtered).output().ok()?;
    let _ = fs::remove_dir_all(&tmp_dir);
    Some(String::from_utf8_lossy(&output.stderr).into_owned())
}

/// JSON Lines 形式の stderr 文字列から Dual Injection 診断テキストを構築する。
pub fn build_dual_injection_report(json_lines: &str) -> Option<String> {
    let mut blocks = Vec::new();

    for line in json_lines.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(diag) = serde_json::from_str::<RustcDiagnostic>(trimmed) else {
            continue;
        };
        if diag.level != "error" {
            continue;
        }
        // "aborting due to N previous errors" 等のサマリ行は除外する
        if diag.code.is_none() && diag.spans.is_empty() {
            continue;
        }

        if let Some(rendered_block) = format_single_diagnostic(&diag) {
            blocks.push(rendered_block);
        }
    }

    if blocks.is_empty() {
        None
    } else {
        Some(blocks.join("\n"))
    }
}

/// 1件のエラー診断から Gleam風アドバイス＋LLM用JSONパッチを生成する。
fn format_single_diagnostic(diag: &RustcDiagnostic) -> Option<String> {
    let err_code = diag
        .code
        .as_ref()
        .map(|c| c.code.clone())
        .unwrap_or_else(|| "E_SYNTAX".to_string());

    let primary_span = diag
        .spans
        .iter()
        .find(|s| s.is_primary)
        .or_else(|| diag.spans.first())?;

    let (target_file, target_line, orig_line, repl_line, confidence) =
        extract_best_patch(&err_code, diag, primary_span);

    let advice = generate_gleam_style_advice(&err_code, &diag.message, primary_span, &repl_line);

    let quantum_solver_engine = crate::uds_solver::query_uds_quantum_solver(
        &crate::uds_solver::default_quantum_socket_path(),
        &serde_json::json!({
            "op": "verify_constraints",
            "constraints": [{
                "id": 1,
                "kind": "TypeEquality",
                "lhs": &orig_line,
                "rhs": &repl_line
            }]
        }),
    )
    .and_then(|v| v.get("solver_engine").and_then(|s| s.as_str()).map(String::from));

    let patch = LlmQuickPatch {
        turboq_error: err_code,
        message: diag.message.clone(),
        target_file,
        line: target_line,
        confidence,
        suggested_replacement: ReplacementPair {
            original: orig_line,
            replacement: repl_line.clone(),
        },
        quantum_solver_engine,
    };

    let patch_json = serde_json::to_string_pretty(&patch).ok()?;

    let mut out = String::new();
    out.push_str("\n────────────────────────────────────────────────────────────────────────\n");
    out.push_str("🌸 [TurboQ 診断室 : Gleam風アドバイス]\n");
    out.push_str(&advice);
    if !repl_line.is_empty() {
        out.push_str(&format!("\n  👉 おすすめの修正案: `{}`\n", repl_line.trim()));
    }
    out.push_str("\n🤖 [LLM Context & Quick Patch]:\n```json\n");
    out.push_str(&patch_json);
    out.push_str("\n```\n");
    out.push_str("────────────────────────────────────────────────────────────────────────\n");
    Some(out)
}

/// `children` のコンパイラ提案、またはエラー種別ごとのヒューリスティックから最適な置換ペアを導出する。
fn extract_best_patch(
    err_code: &str,
    diag: &RustcDiagnostic,
    primary: &DiagnosticSpan,
) -> (String, usize, String, String, f64) {
    // 1. まず rustc の children 内に suggested_replacement を持つスパンがあれば最優先採用
    for child in &diag.children {
        for sp in &child.spans {
            if let Some(ref sug) = sp.suggested_replacement
                && let Some(first_text) = sp.text.first()
            {
                let line_str = &first_text.text;
                if let Some(reconstructed) =
                    apply_column_replacement(line_str, sp.column_start, sp.column_end, sug)
                {
                    return (
                        sp.file_name.clone(),
                        sp.line_start,
                        line_str.trim().to_string(),
                        reconstructed.trim().to_string(),
                        0.98,
                    );
                }
            }
        }
    }

    // 2. フォールバック：E0382 では "value moved here" ラベルのスパンを探して .clone() / & を提案
    if err_code == "E0382" {
        for sp in &diag.spans {
            if let Some(ref label) = sp.label
                && label.contains("moved here")
                && let Some(first_text) = sp.text.first()
            {
                let line_str = &first_text.text;
                let moved_expr = slice_columns(line_str, sp.column_start, sp.column_end);
                if !moved_expr.is_empty()
                    && let Some(reconstructed) = apply_column_replacement(
                        line_str,
                        sp.column_start,
                        sp.column_end,
                        &format!("&{}", moved_expr),
                    )
                {
                    return (
                        sp.file_name.clone(),
                        sp.line_start,
                        line_str.trim().to_string(),
                        reconstructed.trim().to_string(),
                        0.85,
                    );
                }
            }
        }
    }

    // 3. 一般フォールバック：プライマリスパンの行をそのまま提示
    let orig = primary
        .text
        .first()
        .map(|t| t.text.trim().to_string())
        .unwrap_or_default();
    let fallback_repl = if err_code == "E0382" && !orig.is_empty() {
        format!("{} /* consider borrowing with `&` or `.clone()` */", orig)
    } else {
        orig.clone()
    };

    (
        primary.file_name.clone(),
        primary.line_start,
        orig,
        fallback_repl,
        0.70,
    )
}

/// 1始まりの文字カラム位置を用いて行内の該当範囲を置換する。
fn apply_column_replacement(
    line: &str,
    col_start: usize,
    col_end: usize,
    replacement: &str,
) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let start_idx = col_start.checked_sub(1)?;
    let end_idx = col_end.checked_sub(1)?;
    if start_idx > chars.len() || end_idx > chars.len() || start_idx > end_idx {
        return None;
    }
    let prefix: String = chars[..start_idx].iter().collect();
    let suffix: String = chars[end_idx..].iter().collect();
    Some(format!("{}{}{}", prefix, replacement, suffix))
}

/// 1始まりの文字カラム位置から部分文字列を切り出す。
fn slice_columns(line: &str, col_start: usize, col_end: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    let s = col_start.saturating_sub(1).min(chars.len());
    let e = col_end.saturating_sub(1).min(chars.len());
    if s <= e {
        chars[s..e].iter().collect()
    } else {
        String::new()
    }
}

/// エラーコードに応じた人間向けの親しみやすいGleam（セシリア）風解説文を生成する。
fn generate_gleam_style_advice(
    err_code: &str,
    message: &str,
    primary: &DiagnosticSpan,
    suggested_line: &str,
) -> String {
    match err_code {
        "E0382" => format!(
            "値の所有権が前の行でお引越し（Move）してしまっているわ！（{}行目）\n\
             Rustでは一度Moveした値をそのままもう一度使うことはできないの。\n\
             💡 解決への道しるべ:\n\
               1. 渡す先の関数が読むだけでいいなら、参照（`&`）で貸してあげてみて！\n\
               2. 両方で所有権が必要なら、渡す手前で `.clone()` して複製を作ると綺麗に動くわよ。",
            primary.line_start
        ),
        "E0502" | "E0499" => format!(
            "借用（Borrow）のルールが衝突してしまっているわ！（{}行目）\n\
             不変の参照（読むだけ）が生きている間に、可変の操作（書き換え）を同時に行うことはできないの。\n\
             💡 解決への道しるべ:\n\
               1. 先に借りた参照を使い終わってから、書き換え処理（`push` や変更）を呼ぶように順番を整えてみて！\n\
               2. どうしても両方保持したい場合は、先に値を `.clone()` して切り離すのも有効だわ。",
            primary.line_start
        ),
        "E0308" => format!(
            "型（Type）の組み合わせが食い違っているみたいだわ！（{}行目: {}）\n\
             関数や変数が期待している型と、実際に渡された値の型が一致していないのね。\n\
             💡 解決への道しるべ:\n\
               1. 文字列と数値の違いなら `.parse()` や `.to_string()` での変換を試してみて！\n\
               2. 参照の違いなら `&` を付けるか `*` で外すだけでピタリと合うことが多いわよ。",
            primary.line_start, message
        ),
        "E0106" => format!(
            "参照の寿命（ライフタイム `'a`）のヒントが足りていないわ！（{}行目）\n\
             返り値の参照がどの引数から借りてきたものなのか、コンパイラが迷っている状態なの。\n\
             💡 解決への道しるべ:\n\
               1. 構造体や関数シグネチャに `<'a>` と `&'a` を添えるか、所有型（`String` や `Vec<T>`）にして返すとスッキリ解決するわ！",
            primary.line_start
        ),
        "E0425" | "E0433" => format!(
            "指定された名前（変数・関数・モジュール）が見つからないみたいだわ！（{}行目: {}）\n\
             💡 解決への道しるべ:\n\
               1. スペルミスやスコープ外で定義された変数でないか確認してみて！\n\
               2. 外部クレートや標準ライブラリの型なら、ファイル先頭の `use` 宣言を足せば認識されるわよ。",
            primary.line_start, message
        ),
        _ => {
            let extra = if !suggested_line.is_empty() {
                "下のクイックパッチも参考にしてみてね。"
            } else {
                "エラー箇所の型とスコープを一度確認してみてね。"
            };
            format!(
                "コンパイラから `{}` の指摘が届いているわ！（{}行目: {}）\n💡 {}",
                err_code, primary.line_start, message, extra
            )
        }
    }
}
