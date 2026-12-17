//! Phase 3-1 & Task 5: A2A v1.0 プロトコル・M2Mサニタイザーおよび
//! UDS（UNIXドメインソケット）量子ソルバー常駐ブリッジ＋透過フォールバックのTDDテスト。

use serde_json::json;
use std::fs;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
use turboq::a2a::{build_a2a_send_message_request, extract_clean_artifact_from_a2a_response};
use turboq::uds_solver::query_uds_quantum_solver;

#[test]
fn test_build_a2a_v1_send_message_jsonrpc() {
    let req = build_a2a_send_message_request("req-001", "Generate 10 Rust borrow check snippets");
    assert_eq!(req["jsonrpc"], "2.0");
    assert_eq!(req["id"], "req-001");
    assert_eq!(req["method"], "message/send");
    assert_eq!(req["params"]["message"]["role"], "ROLE_USER");
    assert_eq!(
        req["params"]["message"]["parts"][0]["text"],
        "Generate 10 Rust borrow check snippets"
    );
}

#[test]
fn test_extract_clean_artifact_strips_markdown_fences() {
    let mock_resp = json!({
        "jsonrpc": "2.0",
        "id": "req-001",
        "result": {
            "message": {
                "message_id": "msg-999",
                "role": "ROLE_AGENT",
                "parts": [
                    {
                        "text": "```rust\nfn main() {\n    println!(\"clean\");\n}\n```"
                    }
                ]
            }
        }
    });

    let code = extract_clean_artifact_from_a2a_response(&mock_resp).expect("抽出失敗");
    assert_eq!(code, "fn main() {\n    println!(\"clean\");\n}");
}

#[test]
fn uds_solver_falls_back_instantly_when_daemon_not_running() {
    let missing_sock =
        std::env::temp_dir().join(format!("turboq_missing_{}.sock", std::process::id()));
    let _ = fs::remove_file(&missing_sock);

    let resp = query_uds_quantum_solver(&missing_sock, &json!({"op": "ping"}));
    assert!(resp.is_none(), "デーモン未起動時は即座に None でフォールバックすべき");
}

#[cfg(unix)]
#[test]
fn uds_solver_roundtrips_with_quantum_bridge_daemon() {
    let sock_path =
        std::env::temp_dir().join(format!("turboq_uds_test_{}.sock", std::process::id()));
    let _ = fs::remove_file(&sock_path);

    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let daemon_script = manifest_dir.join("scripts/quantum_bridge_daemon.py");

    let mut child = Command::new("python3")
        .arg(&daemon_script)
        .arg("--socket")
        .arg(&sock_path)
        .arg("--max-requests")
        .arg("2")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to launch quantum_bridge_daemon.py");

    // ソケット生成を待機（最大 2秒）
    for _ in 0..40 {
        if sock_path.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(sock_path.exists(), "UDS socket was not created by daemon");

    // 1. ゲート封入＆アニーリング充足クエリ (SAT)
    let sat_req = json!({
        "op": "verify_constraints",
        "constraints": [
            {"id": 1, "kind": "TypeEquality", "lhs": "i64", "rhs": "i64"},
            {"id": 2, "kind": "TraitBound", "lhs": "Send", "rhs": "satisfied"}
        ]
    });
    let sat_resp =
        query_uds_quantum_solver(&sock_path, &sat_req).expect("UDS query 1 must return JSON");
    assert_eq!(sat_resp["status"], "SAT");
    assert_eq!(sat_resp["gate_sealed"], true);

    // 2. 型矛盾クエリ (UNSAT)
    let unsat_req = json!({
        "op": "verify_constraints",
        "constraints": [
            {"id": 1, "kind": "TypeEquality", "lhs": "String", "rhs": "&str"}
        ]
    });
    let unsat_resp =
        query_uds_quantum_solver(&sock_path, &unsat_req).expect("UDS query 2 must return JSON");
    assert_eq!(unsat_resp["status"], "UNSAT");

    let _ = child.wait();
    let _ = fs::remove_file(&sock_path);
}
