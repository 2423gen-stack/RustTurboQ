//! `stream_exec`: 子プロセス（`rustc`）の stdout / stderr をブロックせずリアルタイム透過転送し、
//! Cargo の Pipelined Compilation を維持したままエラー診断用控えバッファも取得するモジュール。

use crate::WrapperInvocation;
use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;

/// ストリーミング実行完了後のステータスおよび控え出力。
#[derive(Debug, Clone)]
pub struct StreamingOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn pump_and_tee<R: Read, W: Write>(mut reader: R, mut sink: W) -> io::Result<Vec<u8>> {
    let mut captured = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        captured.extend_from_slice(&buf[..n]);
        let _ = sink.write_all(&buf[..n]);
        let _ = sink.flush();
    }
    Ok(captured)
}

/// 任意の出力シンクへリアルタイム転送しつつ、完了後に全出力の控えを返す。
pub fn execute_rustc_streaming<W1: Write + Send, W2: Write + Send>(
    inv: &WrapperInvocation,
    out_sink: W1,
    err_sink: W2,
) -> io::Result<StreamingOutput> {
    let mut child = Command::new(&inv.rustc_bin)
        .args(&inv.rustc_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let child_out = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout pipe unavailable"))?;
    let child_err = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("stderr pipe unavailable"))?;

    let (stdout_res, stderr_res) = thread::scope(|s| {
        let out_handle = s.spawn(move || pump_and_tee(child_out, out_sink));
        let err_handle = s.spawn(move || pump_and_tee(child_err, err_sink));
        let out_vec = out_handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stdout thread panicked")));
        let err_vec = err_handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stderr thread panicked")));
        (out_vec, err_vec)
    });

    let status = child.wait()?;
    Ok(StreamingOutput {
        status,
        stdout: stdout_res?,
        stderr: stderr_res?,
    })
}

/// 標準出力・標準エラー出力へ直接リアルタイム転送する本番エントリポイント。
pub fn execute_rustc_live(inv: &WrapperInvocation) -> io::Result<StreamingOutput> {
    execute_rustc_streaming(inv, io::stdout(), io::stderr())
}
