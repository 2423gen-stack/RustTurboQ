//! 非ブロッキング stdout/stderr リアルタイム透過ストリーミングの検証テスト。
//! Cargo の Pipelined Compilation（`.rmeta` 生成完了通知の即時受信）を阻害しないことを保証する。

use std::ffi::OsString;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use turboq::WrapperInvocation;
use turboq::stream_exec::execute_rustc_streaming;

struct TimestampedSink {
    start: Instant,
    events: Arc<Mutex<Vec<(Duration, String)>>>,
}

impl Write for TimestampedSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let s = String::from_utf8_lossy(buf).into_owned();
        self.events.lock().unwrap().push((self.start.elapsed(), s));
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn streams_stderr_before_child_process_exits_and_captures_buffer() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let start = Instant::now();

    let inv = WrapperInvocation {
        rustc_bin: OsString::from("sh"),
        rustc_args: vec![
            OsString::from("-c"),
            OsString::from(
                "printf '{\"$message_type\":\"artifact\",\"emit\":\"metadata\"}\\n' >&2; sleep 0.35; printf 'done\\n' >&2; printf 'out_ok\\n'",
            ),
        ],
    };

    let err_sink = TimestampedSink {
        start,
        events: Arc::clone(&events),
    };
    let mut out_sink = Vec::<u8>::new();

    let res = execute_rustc_streaming(&inv, &mut out_sink, err_sink)
        .expect("streaming execution must succeed");

    assert!(res.status.success());
    assert_eq!(String::from_utf8_lossy(&res.stdout), "out_ok\n");
    assert_eq!(String::from_utf8_lossy(&out_sink), "out_ok\n");

    let captured_err = String::from_utf8_lossy(&res.stderr);
    assert!(captured_err.contains("\"emit\":\"metadata\""));
    assert!(captured_err.contains("done\n"));

    let recorded = events.lock().unwrap();
    let first_meta = recorded
        .iter()
        .find(|(_, text)| text.contains("\"emit\":\"metadata\""))
        .expect("metadata event must be forwarded to sink");

    // 子プロセス全体の終了には >= 350ms かかるが、先頭の metadata 行は sleep 前に即時到着していなければならない
    assert!(
        first_meta.0 < Duration::from_millis(250),
        "stderr line was buffered until process exit! elapsed={:?}",
        first_meta.0
    );
}
