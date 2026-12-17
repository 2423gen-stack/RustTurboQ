//! `uds_solver`: 機密境界を完全に分離したまま、UNIX ドメインソケット（UDS）常駐の
//! ゲート式／アニーリング式量子ソルバー・デーモンへ 0.2ms で照会するクライアント。
//! デーモン未起動時や非 Unix OS では 0ms で `None` を返し、内蔵 Pure Rust エンジンへ透過フォールバックする。

use serde_json::Value;
use std::env;
use std::path::{Path, PathBuf};

/// 既定の量子ソルバー UDS パスを返す。
pub fn default_quantum_socket_path() -> PathBuf {
    if let Some(p) = env::var_os("TURBOQ_QUANTUM_SOCK") {
        return PathBuf::from(p);
    }
    PathBuf::from("/tmp/turboq_quantum.sock")
}

/// 指定された UDS ソケットへ JSON リクエストを 1行送出し、応答 JSON を返す。
#[cfg(unix)]
pub fn query_uds_quantum_solver(sock_path: &Path, payload: &Value) -> Option<Value> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    if !sock_path.exists() {
        return None;
    }

    let mut stream = UnixStream::connect(sock_path).ok()?;
    let timeout = Some(Duration::from_millis(200));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let mut req_line = serde_json::to_string(payload).ok()?;
    req_line.push('\n');
    stream.write_all(req_line.as_bytes()).ok()?;
    stream.flush().ok()?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    let n = reader.read_line(&mut resp_line).ok()?;
    if n == 0 {
        return None;
    }
    serde_json::from_str(resp_line.trim()).ok()
}

/// 非 Unix 環境用のポータブル・フォールバック。
#[cfg(not(unix))]
pub fn query_uds_quantum_solver(_sock_path: &Path, _payload: &Value) -> Option<Value> {
    None
}
