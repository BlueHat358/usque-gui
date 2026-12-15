//! Cek trace Cloudflare setelah connect (F14). Untuk mode Proxy request
//! wajib lewat SOCKS lokal agar yang terukur egress WARP, bukan IP asli.
//! Untuk mode TUN route default sudah lewat tunnel, jadi request
//! langsung (tanpa SOCKS) yang mengukur egress WARP.

use crate::core_proc::WakeTx;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use usque_logic::{parse_trace, ProxyType, TraceInfo};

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

/// Satu percobaan trace lewat SOCKS (sinkron, timeout pendek).
/// Request ini sendiri adalah outbound activity yang memicu core
/// membangun tunnel (core connect secara lazy).
/// Satu percobaan trace lewat proxy lokal sesuai tipe (sinkron,
/// timeout pendek). Request ini sendiri adalah outbound activity
/// yang memicu core membangun tunnel (core connect secara lazy).
pub fn trace_via_proxy_once(
    proxy_type: ProxyType,
    port: u16,
    timeout: Duration,
) -> Result<TraceInfo, String> {
    let url = match proxy_type {
        ProxyType::Socks5 => format!("socks5://127.0.0.1:{port}"),
        ProxyType::Http => format!("http://127.0.0.1:{port}"),
    };
    let proxy = ureq::Proxy::new(url).map_err(|e| format!("proxy tidak valid: {e}"))?;
    let agent = ureq::AgentBuilder::new()
        .proxy(proxy)
        .timeout(timeout)
        .build();
    fetch_trace(agent)
}

pub fn trace_via_socks_once(port: u16, timeout: Duration) -> Result<TraceInfo, String> {
    trace_via_proxy_once(ProxyType::Socks5, port, timeout)
}

/// Cek trace lewat SOCKS dengan retry: tunnel core baru terbentuk
/// setelah ada traffic, jadi percobaan pertama bisa gagal/timeout
/// selagi handshake berjalan. Berhenti pada warp aktif pertama;
/// percobaan habis -> error terakhir.
pub fn fetch_trace_via_proxy_retry(
    proxy_type: ProxyType,
    port: u16,
    ctx: Option<eframe::egui::Context>,
) -> Receiver<Result<TraceInfo, String>> {
    let (tx, rx) = mpsc::channel();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let mut last_err = String::from("cek trace belum dicoba");
        for attempt in 0..8 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            match trace_via_proxy_once(proxy_type, port, Duration::from_secs(12)) {
                Ok(info) if info.warp.is_warp() => {
                    tx.send(Ok(info));
                    return;
                }
                Ok(info) => {
                    last_err = format!(
                        "trace menunjukkan warp tidak aktif (egress {})",
                        info.ip.as_deref().unwrap_or("?")
                    );
                }
                Err(e) => last_err = e,
            }
        }
        tx.send(Err(last_err));
    });
    rx
}

/// Cek trace satu kali lewat proxy lokal sesuai tipe.
pub fn fetch_trace_via_proxy(
    proxy_type: ProxyType,
    port: u16,
    ctx: Option<eframe::egui::Context>,
) -> Receiver<Result<TraceInfo, String>> {
    let (tx, rx) = mpsc::channel();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        tx.send(trace_via_proxy_once(
            proxy_type,
            port,
            Duration::from_secs(15),
        ));
    });
    rx
}

/// Cek trace berkala untuk indikator aktivitas mode Proxy (F23):
/// mengembalikan info trace + latensi request (ms). Kegagalan di
/// sini tidak pernah memutus sesi; pemanggil hanya mencatatnya.
pub fn fetch_trace_latency(
    proxy_type: ProxyType,
    port: u16,
    ctx: Option<eframe::egui::Context>,
) -> Receiver<Result<(TraceInfo, u64), String>> {
    let (tx, rx) = mpsc::channel();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let result = trace_via_proxy_once(proxy_type, port, Duration::from_secs(10))
            .map(|info| (info, started.elapsed().as_millis() as u64));
        tx.send(result);
    });
    rx
}

/// Satu percobaan trace langsung sinkron (watchdog TUN, timeout
/// pendek dari pemanggil).
pub fn trace_direct_once(timeout: Duration) -> Result<TraceInfo, String> {
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();
    fetch_trace(agent)
}

/// Cek trace langsung untuk mode TUN: tanpa proxy, karena egress
/// jaringan sudah diarahkan lewat tunnel oleh helper.
pub fn fetch_trace_direct(
    ctx: Option<eframe::egui::Context>,
) -> Receiver<Result<TraceInfo, String>> {
    let (tx, rx) = mpsc::channel();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(15))
            .build();
        tx.send(fetch_trace(agent));
    });
    rx
}
