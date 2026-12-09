//! Cek trace Cloudflare setelah connect (F14). Untuk mode Proxy request
//! wajib lewat SOCKS lokal agar yang terukur egress WARP, bukan IP asli.
//! Untuk mode TUN route default sudah lewat tunnel, jadi request
//! langsung (tanpa SOCKS) yang mengukur egress WARP.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use usque_logic::{parse_trace, TraceInfo};

pub const TRACE_URL: &str = "https://www.cloudflare.com/cdn-cgi/trace";

fn fetch_trace(agent: ureq::Agent) -> Result<TraceInfo, String> {
    let body = agent
        .get(TRACE_URL)
        .call()
        .map_err(|e| format!("cek trace gagal: {e}"))?
        .into_string()
        .map_err(|e| format!("baca trace gagal: {e}"))?;
    Ok(parse_trace(&body))
}

pub fn fetch_trace_via_socks(port: u16) -> Receiver<Result<TraceInfo, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<TraceInfo, String> {
            let proxy = ureq::Proxy::new(format!("socks5://127.0.0.1:{port}"))
                .map_err(|e| format!("proxy tidak valid: {e}"))?;
            let agent = ureq::AgentBuilder::new()
                .proxy(proxy)
                .timeout(Duration::from_secs(15))
                .build();
            fetch_trace(agent)
        })();
        let _ = tx.send(result);
    });
    rx
}

/// Cek trace langsung untuk mode TUN: tanpa proxy, karena egress
/// jaringan sudah diarahkan lewat tunnel oleh helper.
pub fn fetch_trace_direct() -> Receiver<Result<TraceInfo, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(15))
            .build();
        let _ = tx.send(fetch_trace(agent));
    });
    rx
}
