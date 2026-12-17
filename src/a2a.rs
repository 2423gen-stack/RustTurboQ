//! `a2a`: Agent2Agent (A2A v1.0.1) JSON-RPC 2.0 メッセージ構築・応答解析、
//! および Colab ローカルLLM下請け用 M2M 出力サニタイザーモジュール。

use serde_json::{Value, json};

/// A2A v1.0.1 準拠の `message/send` JSON-RPC 2.0 リクエストペイロードを構築する。
pub fn build_a2a_send_message_request(req_id: &str, prompt: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "message/send",
        "params": {
            "message": {
                "message_id": format!("msg-{}", req_id),
                "role": "ROLE_USER",
                "parts": [
                    {
                        "text": prompt
                    }
                ]
            },
            "metadata": {
                "protocol": "M2M_PROTOCOL",
                "caller": "cecilia-turboq"
            }
        }
    })
}

/// Markdown コードフェンスが含まれている場合に中身だけを取り出すサニタイザー。
pub fn strip_markdown_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after_open) = trimmed.strip_prefix("```") {
        // 最初の改行まで（言語タグ `rust` 等）を読み飛ばす
        let body = match after_open.find('\n') {
            Some(idx) => &after_open[idx + 1..],
            None => after_open,
        };
        let without_close = body.trim_end().strip_suffix("```").unwrap_or(body);
        return without_close.trim().to_string();
    }
    trimmed.to_string()
}

/// A2A JSON-RPC 2.0 レスポンスからエージェントの返答テキストを抽出し、
/// M2Mプロトコル違反の Markdown コードフェンスが含まれていれば自動除去する。
pub fn extract_clean_artifact_from_a2a_response(resp: &Value) -> Option<String> {
    let parts = resp
        .pointer("/result/message/parts")
        .or_else(|| resp.pointer("/result/status/message/parts"))?
        .as_array()?;

    let mut combined = String::new();
    for p in parts {
        if let Some(txt) = p.get("text").and_then(|v| v.as_str()) {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(txt);
        }
    }

    if combined.is_empty() {
        None
    } else {
        Some(strip_markdown_fences(&combined))
    }
}
