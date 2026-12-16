//! Daemon helper M2 (PRD §6.3): proses privileged yang memasang route/DNS
//! untuk mode TUN. GUI berbicara lewat Unix stream socket, JSON per baris.
//!
//! Kontrak protokol (tetap — GUI dibangun mengikuti ini persis):
//! - Request: `{"cmd":"start_tun","core_path":"/abs/usque","config_path":"/abs/config.json","transport":"http2","sni":"io.ruangguru.com","connect_port":443,"endpoint":"162.159.198.2","dns":["1.1.1.1","1.0.0.1"]}`
//! - `{"cmd":"stop_tun"}` dan `{"cmd":"status"}`.
//! - Response satu baris: `{"ok":true,"state":"connected","stage":"apply","message":"..."}`;
//!   state ∈ disconnected|starting|connected|stopping|error|cleanup_failed.
//!
//! Keamanan: socket di-chmod 0666 agar user lokal mana pun bisa *connect*,
//! tetapi otorisasi tidak bergantung pada izin file socket — setiap koneksi
//! dicek peer credentials-nya (SO_PEERCRED) dan start/stop TUN wajib lolos
//! polkit (`pkcheck`). Interface TUN selalu `usque0`, tidak pernah dari
//! request. Semua perintah sistem dieksekusi lewat [`Runner`] dan core
//! di-spawn lewat [`CoreSpawner`] agar test memakai mock (tidak ada route
//! sungguhan yang disentuh di CI).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::IpAddr;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Nama interface TUN selalu tetap; request tidak boleh menentukannya.
pub const IFACE: &str = "usque0";

/// Action polkit untuk start/stop TUN (PRD §6.3).
pub const POLKIT_ACTION: &str = "id.bluehat.usque-gui.helper";

// ---------------------------------------------------------------------------
// Protokol socket
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transport {
    #[serde(rename = "quic")]
    Quic,
    #[serde(rename = "http2")]
    Http2,
}

/// Request tertutup dari GUI ke helper (JSON per baris).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HelperCommand {
    StartTun {
        core_path: String,
        config_path: String,
        transport: Transport,
        #[serde(default)]
        sni: String,
        connect_port: u32,
        endpoint: String,
        dns: Vec<String>,
    },
    StopTun,
    Status,
}

/// Response satu baris JSON untuk setiap request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub state: String,
    pub stage: String,
    pub message: String,
    /// Versi helper terpasang (F27): GUI membandingkannya dengan
    /// versi paket berjalan agar beda versi tidak diam-diam.
    /// Helper lama tidak mengirim field ini; GUI membaca default
    /// kosong = versi tidak tercatat.
    #[serde(default)]
    pub version: String,
}

impl Response {
    pub fn new(ok: bool, state: &State, stage: &str, message: impl Into<String>) -> Response {
        Response {
            ok,
            state: state.as_str().to_string(),
            stage: stage.to_string(),
            message: message.into(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
    pub fn to_json_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            "{\"ok\":false,\"state\":\"error\",\"stage\":\"internal\",\"message\":\"gagal serialisasi response\"}".to_string()
        })
    }
}

// ---------------------------------------------------------------------------
// State machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Disconnected,
    Starting,
    Connected,
    Stopping,
    Error { stage: String },
    CleanupFailed { stage: String },
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Disconnected => "disconnected",
            State::Starting => "starting",
            State::Connected => "connected",
            State::Stopping => "stopping",
            State::Error { .. } => "error",
            State::CleanupFailed { .. } => "cleanup_failed",
        }
    }
    pub fn stage(&self) -> &str {
        match self {
            State::Error { stage } | State::CleanupFailed { stage } => stage,
            State::Disconnected => "disconnected",
            State::Starting => "starting",
            State::Connected => "apply",
            State::Stopping => "stopping",
        }
    }
}

// ---------------------------------------------------------------------------
// Runner perintah sistem
// ---------------------------------------------------------------------------

/// Eksekusi perintah sistem (`ip`, `resolvectl`). Implementasi nyata memakai
/// std::process; test dan `--dry-run` memakai [`MockRunner`].
pub trait Runner: Send {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String>;
}

pub struct SystemRunner;

/// Batas eksekusi satu perintah sistem: `ip`/`resolvectl` yang
/// menggantung tidak boleh mengunci thread start/stop selamanya
/// (stop wajib terbatas — temuan lapangan 11 Desember 2026).
const RUN_TIMEOUT: Duration = Duration::from_secs(5);

impl Runner for SystemRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
        let mut child = std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("gagal menjalankan {program}: {e}"))?;
        let deadline = Instant::now() + RUN_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!(
                            "{program} {} tidak selesai dalam {} detik (dibunuh)",
                            args.join(" "),
                            RUN_TIMEOUT.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(format!("gagal memeriksa {program}: {e}")),
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("gagal membaca output {program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            Err(format!(
                "{program} {} gagal: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// Perilaku `ip link show usque0` pada mock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usque0Mode {
    /// Cek konflik pertama gagal (belum ada), sesudah spawn berhasil.
    AppearsAfterFirstCheck,
    /// Selalu ada (kasus konflik).
    AlwaysExists,
    /// Tidak pernah muncul (kasus timeout).
    NeverAppears,
}

/// State bersama [`MockRunner`] agar test bisa mengubah skenario di tengah
/// jalan (mis. route sisa muncul setelah start berhasil).
#[derive(Debug)]
pub struct MockState {
    pub calls: Vec<String>,
    pub fail_on: Option<String>,
    pub link_d_output: String,
    pub route_v4: String,
    pub route_v6: String,
    pub route_get_endpoint: String,
    pub route_get_verify: String,
    pub usque0_mode: Usque0Mode,
    pub usque0_link_calls: usize,
    /// Bila true, `ip route` melaporkan route `dev usque0` (simulasi sisa).
    pub route_has_usque0: bool,
    pub journal_path: Option<PathBuf>,
    pub journal_seen_before_apply: bool,
    /// Simulasi `ip link show usque0` lambat: thread start tertahan
    /// di runner (uji stop paksa terbatas).
    pub link_show_delay: Option<Duration>,
}

impl MockState {
    /// Skenario dry-run: jaringan fisik eth0 bersih, usque0 muncul setelah
    /// spawn, verifikasi route menunjuk usque0.
    pub fn dry_run() -> MockState {
        MockState {
            calls: Vec::new(),
            fail_on: None,
            link_d_output: "1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN mode DEFAULT group default qlen 1000\\    link/loopback 00:00:00:00:00:00 brd 00:00:00:00:00:00\n2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP mode DEFAULT group default qlen 1000\\    link/ether 52:54:00:12:34:56 brd ff:ff:ff:ff:ff:ff\n".into(),
            route_v4: "default via 192.168.1.1 dev eth0 proto dhcp metric 100\n192.168.1.0/24 dev eth0 proto kernel scope link src 192.168.1.10\n".into(),
            route_v6: "fe80::/64 dev eth0 proto kernel metric 256\n".into(),
            route_get_endpoint: "162.159.198.2 via 192.168.1.1 dev eth0 src 192.168.1.10 uid 0\n".into(),
            route_get_verify: "1.1.1.1 dev usque0 src 172.16.0.2 uid 0\n".into(),
            usque0_mode: Usque0Mode::AppearsAfterFirstCheck,
            usque0_link_calls: 0,
            route_has_usque0: false,
            journal_path: None,
            journal_seen_before_apply: false,
            link_show_delay: None,
        }
    }
}

/// Runner mock untuk test dan `--dry-run`: hanya mencatat perintah, tidak
/// pernah menyentuh route sungguhan.
pub struct MockRunner {
    pub state: Arc<Mutex<MockState>>,
}

impl MockRunner {
    pub fn new(state: MockState) -> MockRunner {
        MockRunner {
            state: Arc::new(Mutex::new(state)),
        }
    }
    pub fn dry_run() -> MockRunner {
        MockRunner::new(MockState::dry_run())
    }
}

impl Runner for MockRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
        let line = format!("{program} {}", args.join(" "));
        // Simulasi perintah lambat: tidur SEBELUM mengunci state
        // agar lock runner engine tetap tertahan seperti perintah
        // sistem yang menggantung.
        let delay = if line == "ip link show usque0" {
            self.state.lock().unwrap().link_show_delay
        } else {
            None
        };
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        let mut st = self.state.lock().unwrap();
        st.calls.push(line.clone());
        if line.contains("route replace") {
            if let Some(jp) = &st.journal_path {
                if jp.exists() {
                    st.journal_seen_before_apply = true;
                }
            }
        }
        if st.fail_on.as_deref() == Some(line.as_str()) {
            return Err("mock gagal".into());
        }
        let out = match (program, args) {
            ("ip", ["link", "show", "usque0"]) => {
                st.usque0_link_calls += 1;
                let exists = match st.usque0_mode {
                    Usque0Mode::AppearsAfterFirstCheck => st.usque0_link_calls > 1,
                    Usque0Mode::AlwaysExists => true,
                    Usque0Mode::NeverAppears => false,
                };
                if exists {
                    "5: usque0: <POINTOPOINT,MULTICAST,NOARP,UP,LOWER_UP> mtu 1280\n".to_string()
                } else {
                    return Err("Device \"usque0\" does not exist.".into());
                }
            }
            ("ip", ["-d", "-o", "link", "show"]) => st.link_d_output.clone(),
            ("ip", ["route"]) => {
                if st.route_has_usque0 {
                    format!("{}default dev usque0 metric 1\n", st.route_v4)
                } else {
                    st.route_v4.clone()
                }
            }
            ("ip", ["-6", "route"]) => st.route_v6.clone(),
            ("ip", ["route", "get", "1.1.1.1"]) => st.route_get_verify.clone(),
            ("ip", ["route", "get", _]) => st.route_get_endpoint.clone(),
            ("resolvectl", ["status"]) => "Global\n  Protocols: -LLMNR -mDNS\n".to_string(),
            _ => String::new(),
        };
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Snapshot & journal (dipertahankan dari scaffold M1, dikembangkan)
// ---------------------------------------------------------------------------

/// Snapshot keadaan jaringan sebelum helper mengubah apa pun.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub route_v4: String,
    pub route_v6: String,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub resolvectl_status: String,
}

/// Journal pemulihan: ditulis atomik SEBELUM perubahan apa pun, dibaca saat
/// cleanup/recovery. `dns`/`core_pid`/`owner_uid` ditambah di M2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub endpoint: String,
    pub iface: String,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub snapshot: Snapshot,
    pub applied: Vec<String>,
    #[serde(default)]
    pub dns: Vec<String>,
    #[serde(default)]
    pub core_pid: Option<u32>,
    #[serde(default)]
    pub owner_uid: Option<u32>,
}

impl Journal {
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
    pub fn from_json(s: &str) -> Result<Journal, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }
}

/// Tulis journal secara atomik (tmp + rename di direktori yang sama).
pub fn write_journal_atomic(path: &Path, journal: &Journal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("gagal membuat direktori journal: {e}"))?;
        }
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, journal.to_json()?)
        .map_err(|e| format!("gagal menulis journal sementara: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("gagal memindahkan journal: {e}"))
}

pub fn take_snapshot(runner: &mut dyn Runner, endpoint: &str) -> Result<Snapshot, String> {
    let route_v4 = runner.run("ip", &["route"])?;
    let route_v6 = runner.run("ip", &["-6", "route"]).unwrap_or_default();
    let get = runner.run("ip", &["route", "get", endpoint])?;
    let resolvectl_status = runner.run("resolvectl", &["status"]).unwrap_or_default();
    let (gateway, dev) = parse_route_get(&get);
    Ok(Snapshot {
        route_v4,
        route_v6,
        gateway,
        dev,
        resolvectl_status,
    })
}

/// Parse `ip route get <ep>`: ambil gateway (sesudah "via") dan dev.
pub fn parse_route_get(line: &str) -> (Option<String>, Option<String>) {
    let mut gateway = None;
    let mut dev = None;
    let mut it = line.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        match tok {
            "via" => gateway = it.next().map(str::to_string),
            "dev" => dev = it.next().map(str::to_string),
            _ => {}
        }
    }
    (gateway, dev)
}

/// Prefix host-route endpoint: /32 untuk v4, /128 untuk v6.
pub fn endpoint_prefix(endpoint: &str) -> String {
    match endpoint.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) => format!("{endpoint}/128"),
        _ => format!("{endpoint}/32"),
    }
}

fn endpoint_route_args(verb: &str, journal: &Journal) -> Option<Vec<String>> {
    let ep = endpoint_prefix(&journal.endpoint);
    match (&journal.gateway, &journal.dev) {
        (Some(gw), Some(dev)) => Some(vec![
            "route".into(),
            verb.into(),
            ep,
            "via".into(),
            gw.clone(),
            "dev".into(),
            dev.clone(),
        ]),
        (_, Some(dev)) => Some(vec![
            "route".into(),
            verb.into(),
            ep,
            "dev".into(),
            dev.clone(),
        ]),
        _ => None,
    }
}

/// Rencana apply (PRD §6.3 langkah 2): route endpoint lebih dulu (agar
/// koneksi MASQUE tidak ikut masuk tunnel), lalu default v4+v6 metric 1,
/// lalu DNS per-link. Murni data agar bisa diuji tanpa route sungguhan.
pub fn plan_apply(journal: &Journal, dns: &[String]) -> Vec<(String, Vec<String>)> {
    let mut cmds = Vec::new();
    if let Some(args) = endpoint_route_args("replace", journal) {
        cmds.push(("ip".to_string(), args));
    }
    cmds.push((
        "ip".to_string(),
        vec![
            "route".into(),
            "replace".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    cmds.push((
        "ip".to_string(),
        vec![
            "-6".into(),
            "route".into(),
            "replace".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    let mut dns_args = vec!["dns".to_string(), journal.iface.clone()];
    dns_args.extend(dns.iter().cloned());
    cmds.push(("resolvectl".to_string(), dns_args));
    cmds.push((
        "resolvectl".to_string(),
        vec!["domain".into(), journal.iface.clone(), "~.".into()],
    ));
    cmds.push((
        "resolvectl".to_string(),
        vec!["default-route".into(), journal.iface.clone(), "true".into()],
    ));
    cmds
}

/// Rencana cleanup: kebalikan apply — revert DNS, hapus default v4/v6,
/// hapus route endpoint.
pub fn plan_cleanup(journal: &Journal) -> Vec<(String, Vec<String>)> {
    let mut cmds = vec![(
        "resolvectl".to_string(),
        vec!["revert".into(), journal.iface.clone()],
    )];
    cmds.push((
        "ip".to_string(),
        vec![
            "route".into(),
            "del".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    cmds.push((
        "ip".to_string(),
        vec![
            "-6".into(),
            "route".into(),
            "del".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    if let Some(args) = endpoint_route_args("del", journal) {
        cmds.push(("ip".to_string(), args));
    }
    cmds
}

pub fn execute_plan(
    runner: &mut dyn Runner,
    plan: &[(String, Vec<String>)],
) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    for (program, args) in plan {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        runner.run(program, &refs)?;
        done.push(format!("{program} {}", args.join(" ")));
    }
    Ok(done)
}

/// Eksekusi idempotent untuk cleanup: perintah yang gagal (mis. route sudah
/// tidak ada) dicatat sebagai catatan, tidak menggagalkan cleanup.
pub fn execute_plan_idempotent(
    runner: &mut dyn Runner,
    plan: &[(String, Vec<String>)],
) -> Vec<String> {
    let mut notes = Vec::new();
    for (program, args) in plan {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        match runner.run(program, &refs) {
            Ok(_) => notes.push(format!("ok: {program} {}", args.join(" "))),
            Err(e) => notes.push(format!(
                "diabaikan (idempotent): {program} {} — {e}",
                args.join(" ")
            )),
        }
    }
    notes
}

// ---------------------------------------------------------------------------
// Deteksi konflik TUN generik
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub name: String,
    pub up: bool,
    pub tun_like: bool,
}

/// Parse output `ip -d -o link show`.
///
/// Pendekatan deteksi TUN (generik, tanpa nama produk tertentu): interface
/// dianggap TUN-like bila detail `-d` memuat penanda tipe tun/tap
/// ("tun type"/"tap type") atau "wireguard", ATAU nama interface cocok pola
/// fallback tun*/tap*/wg*. UP dibaca dari token `UP` persis di dalam
/// `<...>` (bukan substring dari LOWER_UP).
pub fn parse_link_show_d(output: &str) -> Vec<LinkInfo> {
    let mut links = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Format: "2: eth0: <FLAGS> mtu ..." (nama bisa "eth0@if3").
        let mut parts = line.splitn(3, ':');
        let _idx = parts.next();
        let name_raw = match parts.next() {
            Some(n) => n.trim(),
            None => continue,
        };
        let name = name_raw.split('@').next().unwrap_or(name_raw).to_string();
        if name.is_empty() {
            continue;
        }
        let up = match (line.find('<'), line.find('>')) {
            (Some(a), Some(b)) if b > a => line[a + 1..b].split(',').any(|f| f == "UP"),
            _ => false,
        };
        let lower = line.to_lowercase();
        let tun_like = lower.contains("tun type")
            || lower.contains("tap type")
            || lower.contains("wireguard")
            || name.starts_with("tun")
            || name.starts_with("tap")
            || name.starts_with("wg");
        links.push(LinkInfo { name, up, tun_like });
    }
    links
}

/// Device dari baris-baris default route pada output `ip route`.
pub fn parse_default_devs(route_output: &str) -> Vec<String> {
    let mut devs = Vec::new();
    for line in route_output.lines() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.first() == Some(&"default") {
            if let Some(pos) = toks.iter().position(|t| *t == "dev") {
                if let Some(dev) = toks.get(pos + 1) {
                    devs.push(dev.to_string());
                }
            }
        }
    }
    devs
}

// ---------------------------------------------------------------------------
// Validasi StartTun
// ---------------------------------------------------------------------------

/// StartTun yang sudah lolos validasi; engine hanya menerima bentuk ini.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedStart {
    pub core_path: PathBuf,
    /// Catatan bila core_path request diganti core terpasang
    /// (fallback pertahanan berlapis); pemanggil mencatatnya di
    /// stage validasi agar terlihat di log GUI.
    pub core_note: Option<String>,
    pub config_path: PathBuf,
    pub transport: Transport,
    pub sni: String,
    pub connect_port: u16,
    pub endpoint: IpAddr,
    pub dns: Vec<IpAddr>,
}

/// UID yang wajib memiliki core yang di-spawn helper: euid proses
/// helper sendiri (root di produksi). Core milik user biasa tidak
/// pernah di-spawn sebagai root.
fn core_owner_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// Apakah path di bawah mount FUSE AppImage (/tmp/.mount*)? Mount
/// itu privat untuk user pemasang: root tidak bisa membacanya dan
/// path berubah tiap run.
pub fn is_appimage_mount_path(path: &Path) -> bool {
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next()),
        (
            Some(std::path::Component::RootDir),
            Some(std::path::Component::Normal(c))
        ) if c == "tmp"
    ) && matches!(
        comps.next(),
        Some(std::path::Component::Normal(name)) if name.to_string_lossy().starts_with(".mount")
    )
}

/// Periksa satu kandidat core untuk di-spawn root: absolut, file
/// ada, executable, dimiliki `owner_uid`, dan bukan path mount
/// AppImage. Mengembalikan alasan penolakan yang jujur.
pub fn core_usable(path: &Path, owner_uid: u32) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("core_path harus absolut: {path:?}"));
    }
    if is_appimage_mount_path(path) {
        return Err(format!(
            "core_path di mount AppImage tidak terbaca root: {path:?}"
        ));
    }
    let meta = std::fs::metadata(path).map_err(|_| format!("core_path tidak ada: {path:?}"))?;
    if !meta.is_file() {
        return Err(format!("core_path bukan file: {path:?}"));
    }
    if meta.mode() & 0o111 == 0 {
        return Err(format!("core_path tidak executable: {path:?}"));
    }
    if meta.uid() != owner_uid {
        return Err(format!(
            "core_path dimiliki uid {}, bukan uid {} (helper tidak men-spawn core yang tidak root-owned): {path:?}",
            meta.uid(),
            owner_uid
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(format!(
            "core_path bisa ditulis group/other (mode {:04o}): {path:?}",
            meta.mode() & 0o7777
        ));
    }
    Ok(())
}

/// Kandidat core terpasang milik helper: sibling exe helper lebih
/// dulu (instalasi skrip: /usr/lib/usque-gui/usque-core di samping
/// usque-helper), lalu path instalasi baku.
pub fn sibling_core_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("usque-core"));
        }
    }
    out.push(PathBuf::from("/usr/lib/usque-gui/usque-core"));
    out.push(PathBuf::from("/usr/local/bin/usque-core"));
    out
}

/// Resolusi core yang benar-benar di-spawn: core_path request
/// dipakai hanya bila lolos [`core_usable`]; selain itu core
/// terpasang pertama yang lolos dipakai dengan catatan fallback.
/// Bila tidak ada yang lolos, error menyebut alasan request dan
/// ketiadaan core terpasang.
pub fn resolve_core_path(
    requested: &Path,
    candidates: &[PathBuf],
    owner_uid: u32,
) -> Result<(PathBuf, Option<String>), String> {
    match core_usable(requested, owner_uid) {
        Ok(()) => Ok((requested.to_path_buf(), None)),
        Err(reason) => {
            for cand in candidates {
                if cand == requested {
                    continue;
                }
                if core_usable(cand, owner_uid).is_ok() {
                    return Ok((
                        cand.clone(),
                        Some(format!(
                            "core_path GUI tidak terbaca root ({reason}); memakai core terpasang {}",
                            cand.display()
                        )),
                    ));
                }
            }
            Err(format!(
                "{reason}; core terpasang tidak ditemukan; pasang ulang helper"
            ))
        }
    }
}

/// SNI kosong (default core) atau hostname valid: charset [a-zA-Z0-9.-],
/// label tidak kosong dan tidak diawali/diakhiri '-', total ≤ 253.
pub fn validate_sni(sni: &str) -> Result<(), String> {
    if sni.is_empty() {
        return Ok(());
    }
    if sni.len() > 253 {
        return Err(format!("sni terlalu panjang ({} > 253)", sni.len()));
    }
    if !sni
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(format!("sni mengandung karakter tidak valid: {sni:?}"));
    }
    for label in sni.split('.') {
        if label.is_empty() {
            return Err(format!("sni punya label kosong: {sni:?}"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!(
                "label sni tidak boleh diawali/diakhiri '-': {sni:?}"
            ));
        }
    }
    Ok(())
}

/// Parameter StartTun mentah dari request, sebelum validasi.
pub struct StartParams<'a> {
    pub core_path: &'a str,
    pub config_path: &'a str,
    pub transport: Transport,
    pub sni: &'a str,
    pub connect_port: u32,
    pub endpoint: &'a str,
    pub dns: &'a [String],
}

/// Validasi lengkap StartTun. Semua penolakan memakai stage "validasi" di
/// pemanggil. `caller_uid` dari peer credentials.
pub fn validate_start(p: &StartParams, caller_uid: u32) -> Result<ValidatedStart, String> {
    let (core_path, config_path, transport, sni, connect_port, endpoint, dns) = (
        p.core_path,
        p.config_path,
        p.transport,
        p.sni,
        p.connect_port,
        p.endpoint,
        p.dns,
    );
    let endpoint_ip: IpAddr = endpoint
        .parse()
        .map_err(|_| format!("endpoint bukan IP literal valid: {endpoint:?}"))?;
    if !(1..=65535).contains(&connect_port) {
        return Err(format!("connect_port di luar 1..=65535: {connect_port}"));
    }
    validate_sni(sni)?;
    if dns.is_empty() || dns.len() > 4 {
        return Err(format!("dns harus 1..=4 entri, dapat {}", dns.len()));
    }
    let mut dns_ips = Vec::new();
    for d in dns {
        let ip: IpAddr = d
            .parse()
            .map_err(|_| format!("entri dns bukan IP valid: {d:?}"))?;
        dns_ips.push(ip);
    }
    // Core yang di-spawn root harus root-owned dan terbaca root:
    // core_path GUI dari mount AppImage (privat user, berubah tiap
    // run) atau milik user biasa diganti core terpasang sibling
    // helper; tanpa core terpasang yang layak start ditolak jujur.
    let (core_path_buf, core_note) = resolve_core_path(
        Path::new(core_path),
        &sibling_core_candidates(),
        core_owner_uid(),
    )?;
    let config = Path::new(config_path);
    if !config.is_absolute() {
        return Err(format!("config_path harus absolut: {config_path:?}"));
    }
    let cfg_meta =
        std::fs::metadata(config).map_err(|_| format!("config_path tidak ada: {config_path:?}"))?;
    if !cfg_meta.is_file() {
        return Err(format!("config_path bukan file: {config_path:?}"));
    }
    if cfg_meta.mode() & 0o7777 != 0o600 {
        return Err(format!(
            "config_path harus mode persis 0600, dapat {:04o}",
            cfg_meta.mode() & 0o7777
        ));
    }
    if cfg_meta.uid() != caller_uid {
        return Err(format!(
            "config_path dimiliki uid {}, bukan pemanggil uid {}",
            cfg_meta.uid(),
            caller_uid
        ));
    }
    Ok(ValidatedStart {
        core_path: core_path_buf,
        core_note,
        config_path: config.to_path_buf(),
        transport,
        sni: sni.to_string(),
        connect_port: connect_port as u16,
        endpoint: endpoint_ip,
        dns: dns_ips,
    })
}

/// Argumen core untuk nativetun (urutan sesuai kontrak): `-c <config>
/// nativetun -n usque0 --status-json [--http2] [--connect-port N bila ≠443]
/// [--sni-address S bila sni≠""]`.
pub fn build_core_args(req: &ValidatedStart) -> Vec<String> {
    let mut args = vec![
        "-c".to_string(),
        req.config_path.display().to_string(),
        "nativetun".to_string(),
        "-n".to_string(),
        IFACE.to_string(),
        "--status-json".to_string(),
    ];
    if req.transport == Transport::Http2 {
        args.push("--http2".to_string());
    }
    if req.connect_port != 443 {
        args.push("--connect-port".to_string());
        args.push(req.connect_port.to_string());
    }
    if !req.sni.is_empty() {
        args.push("--sni-address".to_string());
        args.push(req.sni.clone());
    }
    args
}

// ---------------------------------------------------------------------------
// Core spawner
// ---------------------------------------------------------------------------

/// Event dari core (status JSON per baris di stdout core).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreEvent {
    Connected,
    Disconnected,
    Error(String),
    Exited(String),
}

/// Parse satu baris stdout core menjadi event; baris log biasa diabaikan.
pub fn parse_core_line(line: &str) -> Option<CoreEvent> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    match v.get("event")?.as_str()? {
        "connected" => Some(CoreEvent::Connected),
        "disconnected" => Some(CoreEvent::Disconnected),
        "error" => {
            let code = v.get("code").and_then(|c| c.as_str()).unwrap_or("");
            let msg = v.get("message").and_then(|m| m.as_str()).unwrap_or("");
            Some(CoreEvent::Error(format!("{code} {msg}").trim().to_string()))
        }
        _ => None,
    }
}

pub trait CoreHandle: Send {
    fn events(&self) -> &Receiver<CoreEvent>;
    /// `Some(deskripsi)` bila proses sudah keluar.
    fn try_wait(&mut self) -> Option<String>;
    fn terminate(&mut self);
    fn kill(&mut self);
    fn pid(&self) -> Option<u32>;
}

pub trait CoreSpawner: Send {
    fn spawn(&mut self, core_path: &Path, args: &[String]) -> Result<Box<dyn CoreHandle>, String>;
}

/// Spawner nyata: stdout di-pipe, thread membaca baris status JSON ke
/// channel; terminate = SIGTERM, kill = SIGKILL.
pub struct SystemCoreSpawner;

struct SystemCoreHandle {
    child: std::process::Child,
    rx: Receiver<CoreEvent>,
    exited: Option<String>,
}

impl CoreHandle for SystemCoreHandle {
    fn events(&self) -> &Receiver<CoreEvent> {
        &self.rx
    }
    fn try_wait(&mut self) -> Option<String> {
        if self.exited.is_none() {
            match self.child.try_wait() {
                Ok(Some(status)) => self.exited = Some(format!("core keluar: {status}")),
                Ok(None) => {}
                Err(e) => self.exited = Some(format!("gagal memeriksa core: {e}")),
            }
        }
        self.exited.clone()
    }
    fn terminate(&mut self) {
        let pid = self.child.id() as libc::pid_t;
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    fn kill(&mut self) {
        let _ = self.child.kill();
    }
    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }
}

impl CoreSpawner for SystemCoreSpawner {
    fn spawn(&mut self, core_path: &Path, args: &[String]) -> Result<Box<dyn CoreHandle>, String> {
        let mut child = std::process::Command::new(core_path)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("gagal spawn core {}: {e}", core_path.display()))?;
        let (tx, rx) = channel::<CoreEvent>();
        if let Some(stdout) = child.stdout.take() {
            let tx2 = tx.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(l) => {
                            if let Some(ev) = parse_core_line(&l) {
                                if tx2.send(ev).is_err() {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        if let Some(mut stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                let mut sink = String::new();
                let _ = stderr.read_to_string(&mut sink);
                if !sink.trim().is_empty() {
                    eprintln!("[usque-helper] core stderr: {}", sink.trim());
                }
            });
        }
        Ok(Box::new(SystemCoreHandle {
            child,
            rx,
            exited: None,
        }))
    }
}

/// Skenario core mock untuk test/dry-run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockCoreBehavior {
    /// Langsung mengirim event connected.
    Connect,
    /// Tidak pernah connected (kasus timeout).
    NeverConnect,
    /// Mengirim event error.
    ErrorEvent(String),
    /// Error transien lalu connected (retry internal core).
    ErrorThenConnect(String),
    /// Error identik berulang N kali lalu diam (retry core ZT).
    RepeatedError(String, u32),
    /// Langsung keluar.
    DieImmediately,
    /// Tidak pernah connected dan mengabaikan SIGTERM (hanya
    /// SIGKILL yang menghentikan) — uji stop paksa terbatas.
    IgnoreTerminate,
}

pub struct MockCoreSpawner {
    pub behavior: MockCoreBehavior,
    /// Saklar kematian bersama test: set true → try_wait melaporkan keluar.
    pub kill_switch: Arc<AtomicBool>,
    pub spawn_calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl MockCoreSpawner {
    pub fn new(behavior: MockCoreBehavior) -> MockCoreSpawner {
        MockCoreSpawner {
            behavior,
            kill_switch: Arc::new(AtomicBool::new(false)),
            spawn_calls: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

struct MockCoreHandle {
    rx: Receiver<CoreEvent>,
    kill_switch: Arc<AtomicBool>,
    terminated: bool,
    killed: bool,
    ignore_terminate: bool,
}

impl CoreHandle for MockCoreHandle {
    fn events(&self) -> &Receiver<CoreEvent> {
        &self.rx
    }
    fn try_wait(&mut self) -> Option<String> {
        if self.killed {
            Some("core keluar: signal 9 (mock)".into())
        } else if self.terminated && !self.ignore_terminate {
            Some("core keluar: signal 15 (mock)".into())
        } else if self.kill_switch.load(Ordering::SeqCst) {
            Some("core keluar: exit 1 (mock)".into())
        } else {
            None
        }
    }
    fn terminate(&mut self) {
        self.terminated = true;
    }
    fn kill(&mut self) {
        self.killed = true;
    }
    fn pid(&self) -> Option<u32> {
        Some(4242)
    }
}

impl CoreSpawner for MockCoreSpawner {
    fn spawn(&mut self, _core_path: &Path, args: &[String]) -> Result<Box<dyn CoreHandle>, String> {
        self.spawn_calls.lock().unwrap().push(args.to_vec());
        let (tx, rx): (Sender<CoreEvent>, Receiver<CoreEvent>) = channel();
        match &self.behavior {
            MockCoreBehavior::Connect => {
                let _ = tx.send(CoreEvent::Connected);
            }
            MockCoreBehavior::NeverConnect => {}
            MockCoreBehavior::ErrorEvent(msg) => {
                let _ = tx.send(CoreEvent::Error(msg.clone()));
            }
            MockCoreBehavior::ErrorThenConnect(msg) => {
                let _ = tx.send(CoreEvent::Error(msg.clone()));
                let _ = tx.send(CoreEvent::Connected);
            }
            MockCoreBehavior::RepeatedError(msg, n) => {
                for _ in 0..*n {
                    let _ = tx.send(CoreEvent::Error(msg.clone()));
                }
            }
            MockCoreBehavior::DieImmediately => {
                self.kill_switch.store(true, Ordering::SeqCst);
            }
            MockCoreBehavior::IgnoreTerminate => {}
        }
        Ok(Box::new(MockCoreHandle {
            rx,
            kill_switch: Arc::clone(&self.kill_switch),
            terminated: false,
            killed: false,
            ignore_terminate: matches!(self.behavior, MockCoreBehavior::IgnoreTerminate),
        }))
    }
}

// ---------------------------------------------------------------------------
// Polkit & peer credentials & kontrol akses
// ---------------------------------------------------------------------------

pub trait PolkitChecker: Send {
    /// `starttime` = field 22 /proc/<pid>/stat saat koneksi diterima;
    /// diteruskan ke pkcheck sebagai `--process <pid>,<starttime>` agar
    /// subjek polkit tidak tertukar pid reuse.
    fn authorize(&mut self, pid: u32, starttime: Option<u64>) -> Result<(), String>;
}

/// Argumen `--process` pkcheck: `pid,starttime` bila starttime ada.
pub fn pkcheck_process_arg(pid: u32, starttime: Option<u64>) -> String {
    match starttime {
        Some(st) => format!("{pid},{st}"),
        None => pid.to_string(),
    }
}

/// Start time proses (field 22 /proc/<pid>/stat, clock ticks sejak boot).
/// None bila /proc tidak terbaca (proses sudah mati / format tak dikenal).
pub fn process_starttime(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm di dalam kurung bisa berisi spasi/kurung; field sesudah ") "
    // adalah field 3..; starttime adalah field 22 => indeks 19 sesudah comm.
    let after_comm = stat.rsplit_once(") ")?.1;
    after_comm.split_whitespace().nth(19)?.parse().ok()
}

/// Polkit nyata lewat `pkcheck`. Exit 0 = izinkan; pkcheck tidak ditemukan
/// = tolak dengan error jelas.
pub struct SystemPolkit;

impl PolkitChecker for SystemPolkit {
    fn authorize(&mut self, pid: u32, starttime: Option<u64>) -> Result<(), String> {
        let process_arg = pkcheck_process_arg(pid, starttime);
        let out = std::process::Command::new("pkcheck")
            // -u: izinkan interaksi pengguna. Tanpa -u, action
            // auth_admin_keep selalu gagal "Authorization requires
            // authentication and -u wasn't passed" (terbukti di Tes 1
            // mesin BlueHat, 10 Desember 2026).
            .args([
                "-u",
                "--action-id",
                POLKIT_ACTION,
                "--process",
                &process_arg,
            ])
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "pkcheck tidak ditemukan; otorisasi polkit tidak bisa dilakukan".to_string()
                } else {
                    format!("gagal menjalankan pkcheck: {e}")
                }
            })?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "polkit menolak (pkcheck exit {:?}): {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// Polkit mock yang selalu mengizinkan — hanya untuk test dan `--dry-run`
/// (dry-run tidak mengubah sistem apa pun).
pub struct AllowPolkit;

impl PolkitChecker for AllowPolkit {
    fn authorize(&mut self, _pid: u32, _starttime: Option<u64>) -> Result<(), String> {
        Ok(())
    }
}

/// Polkit mock yang selalu menolak (test).
pub struct DenyPolkit;

impl PolkitChecker for DenyPolkit {
    fn authorize(&mut self, _pid: u32, _starttime: Option<u64>) -> Result<(), String> {
        Err("polkit menolak (mock)".into())
    }
}

/// Ambil (uid, pid) pemanggil dari SO_PEERCRED socket Unix.
pub fn peer_cred(stream: &UnixStream) -> Result<(u32, u32), String> {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 {
        return Err(format!(
            "gagal membaca peer credentials: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok((cred.uid, cred.pid as u32))
}

/// Kontrol akses berbasis UID pemanggil.
///
/// Aturan (didokumentasikan & teruji):
/// - Bila `allow_uids` tidak kosong: hanya UID dalam daftar yang diterima
///   untuk perintah apa pun; UID lain ditolak (stage "otorisasi").
/// - Bila `allow_uids` kosong: UID pertama yang lolos polkit untuk start
///   dicatat sebagai pemilik sesi. Selama pemilik tercatat, start/stop dari
///   UID lain ditolak dan status hanya untuk pemilik. Pemilik dihapus saat
///   sesi berakhir bersih (Disconnected) atau start gagal dan sudah
///   dibersihkan (Error); pada CleanupFailed pemilik dipertahankan karena
///   sesi belum benar-benar selesai.
#[derive(Debug, Clone, Default)]
pub struct AccessControl {
    pub allow_uids: Vec<u32>,
    pub owner: Option<u32>,
}

impl AccessControl {
    pub fn new(allow_uids: Vec<u32>) -> AccessControl {
        AccessControl {
            allow_uids,
            owner: None,
        }
    }

    fn in_allow_list(&self, uid: u32) -> bool {
        self.allow_uids.is_empty() || self.allow_uids.contains(&uid)
    }

    pub fn check_status(&self, uid: u32) -> Result<(), String> {
        if !self.in_allow_list(uid) {
            return Err(format!("uid {uid} tidak ada di daftar --allow-uid"));
        }
        if self.allow_uids.is_empty() {
            if let Some(owner) = self.owner {
                if owner != uid {
                    return Err(format!(
                        "status hanya untuk pemilik sesi (uid {owner}), bukan uid {uid}"
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn check_start_stop(&self, uid: u32) -> Result<(), String> {
        if !self.in_allow_list(uid) {
            return Err(format!("uid {uid} tidak ada di daftar --allow-uid"));
        }
        if self.allow_uids.is_empty() {
            if let Some(owner) = self.owner {
                if owner != uid {
                    return Err(format!("sesi dimiliki uid {owner}; uid {uid} ditolak"));
                }
            }
        }
        Ok(())
    }

    pub fn record_owner(&mut self, uid: u32) {
        if self.owner.is_none() {
            self.owner = Some(uid);
        }
    }

    pub fn clear_owner(&mut self) {
        self.owner = None;
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub connect_timeout: Duration,
    pub poll_interval: Duration,
    pub kill_grace: Duration,
    /// Batas stop menunggu thread start selesai sebelum cleanup
    /// darurat journal dijalankan (stop total terbatas 10 dtk).
    pub stop_wait: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            connect_timeout: Duration::from_secs(60),
            poll_interval: Duration::from_millis(100),
            kill_grace: Duration::from_secs(3),
            stop_wait: Duration::from_secs(4),
        }
    }
}

impl EngineConfig {
    /// Konfigurasi cepat untuk test.
    pub fn fast() -> EngineConfig {
        EngineConfig {
            connect_timeout: Duration::from_millis(300),
            poll_interval: Duration::from_millis(5),
            kill_grace: Duration::from_millis(50),
            stop_wait: Duration::from_millis(200),
        }
    }
}

/// Snapshot status yang dibaca tanpa mengunci engine: start berjalan di
/// thread sendiri (polkit + handshake bisa puluhan detik), sedangkan
/// request `status` harus tetap dijawab seketika dengan stage terkini.
#[derive(Debug, Clone)]
pub struct StatusSnapshot {
    pub state: State,
    pub stage: String,
    pub message: String,
}

pub struct Engine {
    /// Runner bersama: cleanup darurat stop (Daemon) harus bisa
    /// menjalankan plan cleanup tanpa menunggu lock engine yang
    /// dipegang thread start.
    runner: Arc<Mutex<Box<dyn Runner>>>,
    spawner: Box<dyn CoreSpawner>,
    journal_path: PathBuf,
    config: EngineConfig,
    state: State,
    stage: String,
    /// Handle core bersama: dipasang segera sesudah spawn agar
    /// cleanup darurat bisa terminate/kill core walau thread start
    /// masih tertahan.
    core: Arc<Mutex<Option<Box<dyn CoreHandle>>>>,
    journal: Option<Journal>,
    /// Cermin journal untuk cleanup darurat Daemon.
    journal_shared: Arc<Mutex<Option<Journal>>>,
    last_message: String,
    shared: Arc<Mutex<StatusSnapshot>>,
    /// Pembatalan start yang sedang berjalan: stop_tun saat
    /// Starting memasang flag ini agar spawn-wait berhenti segera
    /// (bukan menunggu deadline connect), lalu cleanup berjalan.
    cancel: Arc<AtomicBool>,
    pub log: Vec<String>,
}

impl Engine {
    pub fn new(
        runner: Box<dyn Runner>,
        spawner: Box<dyn CoreSpawner>,
        journal_path: PathBuf,
        config: EngineConfig,
    ) -> Engine {
        Engine {
            runner: Arc::new(Mutex::new(runner)),
            spawner,
            journal_path,
            config,
            state: State::Disconnected,
            stage: "disconnected".into(),
            core: Arc::new(Mutex::new(None)),
            journal: None,
            journal_shared: Arc::new(Mutex::new(None)),
            last_message: "helper siap".into(),
            shared: Arc::new(Mutex::new(StatusSnapshot {
                state: State::Disconnected,
                stage: "disconnected".into(),
                message: "helper siap".into(),
            })),
            cancel: Arc::new(AtomicBool::new(false)),
            log: Vec::new(),
        }
    }

    /// Jalankan perintah sistem lewat runner bersama (lock singkat
    /// per perintah; perintah sistem sendiri terbatas RUN_TIMEOUT).
    fn run_cmd(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.runner.lock().unwrap().run(program, args)
    }

    fn set_journal(&mut self, journal: Option<Journal>) {
        self.journal = journal.clone();
        *self.journal_shared.lock().unwrap() = journal;
    }

    fn sync_journal_shared(&self) {
        *self.journal_shared.lock().unwrap() = self.journal.clone();
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Handle-handle bersama untuk cleanup darurat Daemon.
    pub fn runner_handle(&self) -> Arc<Mutex<Box<dyn Runner>>> {
        Arc::clone(&self.runner)
    }

    pub fn core_handle(&self) -> Arc<Mutex<Option<Box<dyn CoreHandle>>>> {
        Arc::clone(&self.core)
    }

    pub fn journal_handle(&self) -> Arc<Mutex<Option<Journal>>> {
        Arc::clone(&self.journal_shared)
    }

    pub fn journal_path(&self) -> PathBuf {
        self.journal_path.clone()
    }

    pub fn config(&self) -> EngineConfig {
        self.config.clone()
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Handle snapshot bersama untuk pembaca status (Daemon).
    pub fn shared_status(&self) -> Arc<Mutex<StatusSnapshot>> {
        Arc::clone(&self.shared)
    }

    /// Handle flag pembatalan start (dipakai Daemon::StopTun tanpa
    /// mengunci engine yang sedang dipegang thread start).
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Salin state/stage/message terkini ke snapshot bersama (lock singkat).
    fn publish(&self) {
        let mut snap = self.shared.lock().unwrap();
        snap.state = self.state.clone();
        snap.stage = self.stage.clone();
        snap.message = self.last_message.clone();
    }

    /// Perbarui stage + pesan progres dan publikasikan ke snapshot.
    fn set_progress(&mut self, stage: &str, message: impl Into<String>) {
        self.stage = stage.to_string();
        self.last_message = message.into();
        self.publish();
    }

    /// Tandai Error dari luar urutan start (mis. polkit menolak di thread
    /// start sebelum engine.start dipanggil): tidak ada yang perlu
    /// dibersihkan karena belum ada perubahan apa pun.
    pub fn set_error(&mut self, stage: &str, message: String) {
        self.state = State::Error {
            stage: stage.to_string(),
        };
        self.set_progress(stage, message);
    }

    pub fn status_response(&self) -> Response {
        Response::new(
            !matches!(
                self.state,
                State::Error { .. } | State::CleanupFailed { .. }
            ),
            &self.state,
            &self.stage,
            self.last_message.clone(),
        )
    }

    fn fail(&mut self, stage: &str, message: String) -> Response {
        // Gagal di titik mana pun sesudah journal tertulis → cleanup penuh.
        let cleaned = self.cleanup_internal();
        if cleaned {
            self.state = State::Error {
                stage: stage.to_string(),
            };
            self.set_progress(stage, message.clone());
            Response::new(false, &self.state, stage, message)
        } else {
            self.state = State::CleanupFailed {
                stage: stage.to_string(),
            };
            let msg = format!("{message} (cleanup juga gagal; journal dipertahankan)");
            self.set_progress(stage, msg.clone());
            Response::new(false, &self.state, stage, msg)
        }
    }

    /// Start dibatalkan stop_tun: cleanup lalu Disconnected (bukan
    /// Error) — pembatalan adalah hasil stop yang sah, dan thread
    /// start yang terlambat sesudah cleanup darurat Daemon tidak
    /// boleh menghidupkan TUN lagi.
    fn fail_cancelled(&mut self, message: String) -> Response {
        let cleaned = self.cleanup_internal();
        if cleaned {
            self.state = State::Disconnected;
            let msg = format!("{message}; TUN berhenti, route/DNS dipulihkan");
            self.set_progress("disconnected", msg.clone());
            Response::new(false, &self.state, "dibatalkan", msg)
        } else {
            self.state = State::CleanupFailed {
                stage: "dibatalkan".to_string(),
            };
            let msg = format!("{message} (cleanup juga gagal; journal dipertahankan)");
            self.set_progress("dibatalkan", msg.clone());
            Response::new(false, &self.state, "dibatalkan", msg)
        }
    }

    /// Urutan StartTun persis kontrak: konflik → snapshot → journal →
    /// spawn+wait → apply → verifikasi.
    pub fn start(&mut self, req: &ValidatedStart, owner_uid: u32) -> Response {
        match &self.state {
            State::Disconnected | State::Error { .. } => {}
            State::CleanupFailed { .. } => {
                return Response::new(
                    false,
                    &self.state,
                    "cleanup",
                    "cleanup sebelumnya gagal; jalankan stop_tun untuk mencoba cleanup lagi",
                );
            }
            other => {
                return Response::new(
                    false,
                    other,
                    "state",
                    format!("start_tun ditolak: state sekarang {}", other.as_str()),
                );
            }
        }
        // Flag cancel TIDAK direset di sini: Daemon meresetnya
        // sebelum polkit. Reset di sini akan menimpa stop_tun yang
        // tiba selagi handler masih di tahap polkit.
        self.state = State::Starting;
        if self.cancelled() {
            return self.fail_cancelled("start dibatalkan oleh stop_tun".into());
        }
        self.set_progress("konflik", "memeriksa konflik TUN…");

        // (a) Deteksi konflik generik.
        if self.run_cmd("ip", &["link", "show", IFACE]).is_ok() {
            return self.fail_conflict(format!(
                "interface {IFACE} sudah ada — TUN lain mungkin masih aktif; matikan dulu"
            ));
        }
        let link_out = match self.run_cmd("ip", &["-d", "-o", "link", "show"]) {
            Ok(o) => o,
            Err(e) => return self.fail("konflik", format!("gagal membaca daftar interface: {e}")),
        };
        for link in parse_link_show_d(&link_out) {
            if link.name != IFACE && link.name != "lo" && link.tun_like && link.up {
                return self.fail_conflict(format!(
                    "TUN lain aktif: {} — matikan VPN/TUN lain dulu",
                    link.name
                ));
            }
        }
        let endpoint_str = req.endpoint.to_string();
        let get_out = match self.run_cmd("ip", &["route", "get", &endpoint_str]) {
            Ok(o) => o,
            Err(e) => return self.fail("snapshot", format!("gagal route get endpoint: {e}")),
        };
        let (_gw, phys_dev) = parse_route_get(&get_out);
        let route_out = match self.run_cmd("ip", &["route"]) {
            Ok(o) => o,
            Err(e) => return self.fail("snapshot", format!("gagal membaca route: {e}")),
        };
        for dev in parse_default_devs(&route_out) {
            if Some(dev.as_str()) != phys_dev.as_deref() && dev != IFACE {
                return self.fail_conflict(format!(
                    "default route menunjuk TUN lain: {dev} — matikan VPN/TUN lain dulu"
                ));
            }
        }

        // (b) Snapshot.
        self.set_progress("snapshot", "mengambil snapshot route/DNS…");
        let snapshot_result = {
            let mut runner = self.runner.lock().unwrap();
            take_snapshot(&mut **runner, &endpoint_str)
        };
        let snapshot = match snapshot_result {
            Ok(s) => s,
            Err(e) => return self.fail("snapshot", format!("gagal snapshot: {e}")),
        };
        if snapshot.dev.is_none() {
            return self.fail(
                "snapshot",
                "tidak menemukan device fisik untuk endpoint".into(),
            );
        }

        // (c) Journal atomik SEBELUM perubahan apa pun.
        self.set_progress("journal", "menulis journal pemulihan…");
        let dns_strings: Vec<String> = req.dns.iter().map(|d| d.to_string()).collect();
        let journal = Journal {
            endpoint: endpoint_str.clone(),
            iface: IFACE.to_string(),
            gateway: snapshot.gateway.clone(),
            dev: snapshot.dev.clone(),
            snapshot,
            applied: Vec::new(),
            dns: dns_strings.clone(),
            core_pid: None,
            owner_uid: Some(owner_uid),
        };
        if let Err(e) = write_journal_atomic(&self.journal_path, &journal) {
            return self.fail("journal", format!("gagal menulis journal: {e}"));
        }
        self.set_journal(Some(journal));

        // (d) Spawn core, tunggu iface + event connected.
        self.set_progress("spawn", "menunggu core connected…");
        let args = build_core_args(req);
        let core = match self.spawner.spawn(&req.core_path, &args) {
            Ok(c) => c,
            Err(e) => return self.fail("core", format!("gagal spawn core: {e}")),
        };
        if let Some(j) = &mut self.journal {
            j.core_pid = core.pid();
            let _ = write_journal_atomic(&self.journal_path, j);
        }
        self.sync_journal_shared();
        // Core dipasang ke handle bersama SEGERA: cleanup darurat
        // stop bisa terminate/kill core ini walau thread start
        // masih tertahan di spawn-wait.
        *self.core.lock().unwrap() = Some(core);
        let deadline = Instant::now() + self.config.connect_timeout;
        let mut iface_ready = false;
        let mut connected = false;
        // Error core saat spawn bisa transien (mis. pinning x509 gagal
        // sesaat di endpoint anycast lalu core retry internal; terbukti
        // di Tes 1 mesin BlueHat: CLI dengan config sama terhubung).
        // Error dicatat sebagai last_error dan penantian dilanjutkan;
        // gagal hanya bila core Exited atau deadline habis.
        let mut last_error: Option<String> = None;
        // Dedupe error core identik berulang (temuan lapangan
        // 11 Desember 2026: error ZT yang sama membanjiri log GUI
        // tiap retry): publikasikan sekali, hitung pengulangan, dan
        // ringkas saat error berubah atau penantian berakhir.
        let mut error_repeats: u32 = 0;
        let wait_result: Result<(), (String, String)> = loop {
            if self.cancel.load(Ordering::SeqCst) {
                break Err((
                    "dibatalkan".to_string(),
                    "start dibatalkan oleh stop_tun".to_string(),
                ));
            }
            if !iface_ready && self.run_cmd("ip", &["link", "show", IFACE]).is_ok() {
                iface_ready = true;
            }
            // Kuras event yang tersedia (lock core singkat per
            // iterasi agar cleanup darurat bisa mengakses core).
            let (events, wait_desc) = {
                let mut guard = self.core.lock().unwrap();
                match guard.as_mut() {
                    Some(c) => {
                        let mut evs = Vec::new();
                        while let Ok(ev) = c.events().try_recv() {
                            evs.push(ev);
                        }
                        let desc = c.try_wait();
                        (evs, desc)
                    }
                    None => (Vec::new(), Some("core handle hilang".to_string())),
                }
            };
            let mut exited: Option<String> = None;
            for ev in events {
                match ev {
                    CoreEvent::Connected => connected = true,
                    CoreEvent::Error(m) => {
                        if last_error.as_deref() == Some(m.as_str()) {
                            error_repeats += 1;
                        } else {
                            if error_repeats > 1 {
                                if let Some(prev) = &last_error {
                                    self.set_progress(
                                        "spawn",
                                        format!(
                                            "core error sama berulang {error_repeats} kali: {prev}"
                                        ),
                                    );
                                }
                            }
                            error_repeats = 1;
                            self.set_progress("spawn", format!("core error, menunggu retry: {m}"));
                            last_error = Some(m);
                        }
                    }
                    CoreEvent::Exited(m) => exited = Some(m),
                    CoreEvent::Disconnected => {}
                }
            }
            if let Some(m) = exited {
                break Err(("core".to_string(), format!("core keluar: {m}")));
            }
            if let Some(desc) = wait_desc {
                break Err(("core".to_string(), desc));
            }
            if iface_ready && connected {
                break Ok(());
            }
            if Instant::now() >= deadline {
                let suffix = match &last_error {
                    Some(m) if error_repeats > 1 => {
                        format!("; error terakhir core (berulang {error_repeats} kali): {m}")
                    }
                    Some(m) => format!("; error terakhir core: {m}"),
                    None => String::new(),
                };
                break Err((
                    "timeout".to_string(),
                    format!(
                        "timeout {} detik menunggu core connected (iface_ready={iface_ready}, connected={connected}){suffix}",
                        self.config.connect_timeout.as_secs_f64()
                    ),
                ));
            }
            std::thread::sleep(self.config.poll_interval);
        };
        if let Err((stage, msg)) = wait_result {
            if stage == "dibatalkan" {
                return self.fail_cancelled(msg);
            }
            return self.fail(&stage, msg);
        }

        // (e) Apply. Cancel diperiksa sebelum SETIAP perintah:
        // thread start yang terlambat sesudah cleanup darurat stop
        // tidak boleh memasang route lagi.
        if self.cancelled() {
            return self.fail_cancelled("start dibatalkan oleh stop_tun".into());
        }
        self.set_progress("apply", "memasang route/DNS…");
        let plan = plan_apply(self.journal.as_ref().unwrap(), &dns_strings);
        for (program, args) in &plan {
            if self.cancelled() {
                return self.fail_cancelled("start dibatalkan oleh stop_tun".into());
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            if let Err(e) = self.run_cmd(program, &refs) {
                return self.fail(
                    "apply",
                    format!("gagal apply {program} {}: {e}", args.join(" ")),
                );
            }
            if let Some(j) = &mut self.journal {
                j.applied.push(format!("{program} {}", args.join(" ")));
                let _ = write_journal_atomic(&self.journal_path, j);
            }
            self.sync_journal_shared();
        }

        // (f) Verifikasi default route benar-benar lewat TUN.
        if self.cancelled() {
            return self.fail_cancelled("start dibatalkan oleh stop_tun".into());
        }
        self.set_progress("verifikasi", "memverifikasi route lewat TUN…");
        match self.run_cmd("ip", &["route", "get", "1.1.1.1"]) {
            Ok(out) if out.contains(&format!("dev {IFACE}")) => {}
            Ok(out) => {
                return self.fail(
                    "verifikasi",
                    format!("route get 1.1.1.1 tidak lewat {IFACE}: {}", out.trim()),
                )
            }
            Err(e) => return self.fail("verifikasi", format!("gagal verifikasi route: {e}")),
        }
        if self.cancelled() {
            return self.fail_cancelled("start dibatalkan oleh stop_tun".into());
        }

        self.state = State::Connected;
        self.set_progress("apply", format!("TUN {IFACE} aktif lewat {}", req.endpoint));
        Response::new(true, &self.state, "apply", self.last_message.clone())
    }

    fn fail_conflict(&mut self, message: String) -> Response {
        // Konflik terdeteksi sebelum journal/perubahan: tidak ada cleanup.
        self.state = State::Error {
            stage: "konflik".to_string(),
        };
        self.set_progress("konflik", message.clone());
        Response::new(false, &self.state, "konflik", message)
    }

    pub fn stop(&mut self) -> Response {
        match &self.state {
            State::Disconnected => {
                return Response::new(true, &self.state, "disconnected", "TUN sudah mati");
            }
            State::Starting | State::Stopping => {
                return Response::new(
                    false,
                    &self.state,
                    "state",
                    format!("stop_tun ditolak saat {}", self.state.as_str()),
                );
            }
            _ => {}
        }
        self.state = State::Stopping;
        self.set_progress("cleanup", "membersihkan route/DNS…");
        if self.cleanup_internal() {
            self.state = State::Disconnected;
            self.set_progress("disconnected", "TUN dimatikan, route/DNS dipulihkan");
            Response::new(true, &self.state, "cleanup", self.last_message.clone())
        } else {
            self.state = State::CleanupFailed {
                stage: "cleanup".to_string(),
            };
            self.set_progress(
                "cleanup",
                "cleanup gagal: route dev usque0 masih ada; journal dipertahankan",
            );
            Response::new(false, &self.state, "cleanup", self.last_message.clone())
        }
    }

    /// Cleanup idempotent. Mengembalikan true bila bersih (tidak ada route
    /// `dev usque0` tersisa) — hanya saat itu journal dihapus.
    fn cleanup_internal(&mut self) -> bool {
        if let Some(journal) = self.journal.clone() {
            let notes = {
                let mut runner = self.runner.lock().unwrap();
                execute_plan_idempotent(&mut **runner, &plan_cleanup(&journal))
            };
            self.log.extend(notes);
        }
        if let Some(mut core) = self.core.lock().unwrap().take() {
            core.terminate();
            let deadline = Instant::now() + self.config.kill_grace;
            while core.try_wait().is_none() && Instant::now() < deadline {
                std::thread::sleep(self.config.poll_interval);
            }
            if core.try_wait().is_none() {
                core.kill();
                let deadline = Instant::now() + self.config.kill_grace;
                while core.try_wait().is_none() && Instant::now() < deadline {
                    std::thread::sleep(self.config.poll_interval);
                }
            }
        }
        // Verifikasi tidak ada route lewat usque0 tersisa.
        let clean_v4 = self
            .run_cmd("ip", &["route"])
            .map(|o| !o.contains(&format!("dev {IFACE}")))
            .unwrap_or(false);
        let clean_v6 = self
            .run_cmd("ip", &["-6", "route"])
            .map(|o| !o.contains(&format!("dev {IFACE}")))
            .unwrap_or(true);
        if clean_v4 && clean_v6 {
            if self.journal_path.exists() {
                let _ = std::fs::remove_file(&self.journal_path);
            }
            self.set_journal(None);
            true
        } else {
            self.log.push(format!(
                "cleanup: route dev {IFACE} masih ada (v4_bersih={clean_v4}, v6_bersih={clean_v6})"
            ));
            false
        }
    }

    /// Dipanggil berkala oleh thread monitor (dan langsung oleh test):
    /// bila core mati saat Connected → cleanup otomatis + Error core_mati.
    /// Mengembalikan true bila tindakan diambil.
    pub fn poll_monitor(&mut self) -> bool {
        if self.state != State::Connected {
            return false;
        }
        let dead = {
            let mut guard = self.core.lock().unwrap();
            match guard.as_mut() {
                Some(core) => {
                    let mut desc = core.try_wait();
                    if desc.is_none() {
                        while let Ok(ev) = core.events().try_recv() {
                            match ev {
                                CoreEvent::Exited(m) | CoreEvent::Error(m) => desc = Some(m),
                                _ => {}
                            }
                        }
                    }
                    desc
                }
                None => Some("core handle hilang".into()),
            }
        };
        match dead {
            Some(desc) => {
                let cleaned = self.cleanup_internal();
                if cleaned {
                    self.state = State::Error {
                        stage: "core_mati".to_string(),
                    };
                    self.set_progress(
                        "core_mati",
                        format!("core mati saat connected ({desc}); cleanup selesai"),
                    );
                } else {
                    self.state = State::CleanupFailed {
                        stage: "core_mati".to_string(),
                    };
                    self.set_progress(
                        "core_mati",
                        format!(
                            "core mati saat connected ({desc}); cleanup gagal, journal dipertahankan"
                        ),
                    );
                }
                self.log.push(self.last_message.clone());
                true
            }
            None => false,
        }
    }

    /// Recovery saat daemon start: journal ada → cleanup dari journal
    /// (tanpa core), hapus journal bila bersih.
    pub fn recover(&mut self) -> String {
        if !self.journal_path.exists() {
            let msg = "recovery: tidak ada journal, tidak ada yang dipulihkan".to_string();
            self.log.push(msg.clone());
            return msg;
        }
        let text = match std::fs::read_to_string(&self.journal_path) {
            Ok(t) => t,
            Err(e) => {
                self.state = State::CleanupFailed {
                    stage: "recovery".to_string(),
                };
                self.stage = "recovery".into();
                self.publish();
                let msg = format!("recovery: gagal membaca journal: {e}");
                self.log.push(msg.clone());
                return msg;
            }
        };
        match Journal::from_json(&text) {
            Ok(journal) => {
                self.set_journal(Some(journal));
                *self.core.lock().unwrap() = None;
                if self.cleanup_internal() {
                    self.state = State::Disconnected;
                    let msg =
                        "recovery: journal ditemukan, cleanup selesai, journal dihapus".to_string();
                    self.set_progress("disconnected", msg.clone());
                    self.log.push(msg.clone());
                    msg
                } else {
                    self.state = State::CleanupFailed {
                        stage: "recovery".to_string(),
                    };
                    let msg =
                        "recovery: cleanup dari journal gagal; journal dipertahankan".to_string();
                    self.set_progress("recovery", msg.clone());
                    self.log.push(msg.clone());
                    msg
                }
            }
            Err(e) => {
                self.state = State::CleanupFailed {
                    stage: "recovery".to_string(),
                };
                self.stage = "recovery".into();
                self.publish();
                let msg =
                    format!("recovery: journal rusak ({e}); file dipertahankan untuk diagnosis");
                self.last_message = msg.clone();
                self.log.push(msg.clone());
                msg
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Daemon: gabungan engine + akses + polkit, handler per request
// ---------------------------------------------------------------------------

/// Daemon: handle-handle Arc agar `status` tidak pernah menunggu start.
///
/// `start_tun` asinkron (perbaikan bukti lapangan Tes 1, 10 Desember
/// 2026): handler memvalidasi, mengotorisasi polkit SINKRON selagi
/// peer masih terhubung (klien berumur pendek keluar sesudah balasan
/// starting; pkcheck atas pid mati ditolak), menandai state Starting,
/// lalu thread start menjalankan konflik → snapshot → journal → spawn
/// → apply → verifikasi. Balasan start_tun sesudah otorisasi
/// `{ok:true,state:"starting",stage:"start"}`; hasil akhir dibaca lewat
/// polling `status` (snapshot bersama, lock singkat per tahap).
/// `stop_tun` saat Starting membatalkan spawn-wait lewat flag cancel
/// (thread start membersihkan core-nya sendiri), menunggu thread
/// selesai (join), lalu cleanup normal — tidak pernah balapan
/// dengan apply dan tidak menunggu deadline connect.
#[derive(Clone)]
pub struct Daemon {
    pub engine: Arc<Mutex<Engine>>,
    pub access: Arc<Mutex<AccessControl>>,
    pub polkit: Arc<Mutex<Box<dyn PolkitChecker>>>,
    shared: Arc<Mutex<StatusSnapshot>>,
    start_thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    cancel: Arc<AtomicBool>,
    /// Handle bersama untuk cleanup darurat stop: stop tidak boleh
    /// menunggu join thread start tanpa batas (temuan m9).
    runner: Arc<Mutex<Box<dyn Runner>>>,
    core: Arc<Mutex<Option<Box<dyn CoreHandle>>>>,
    journal_shared: Arc<Mutex<Option<Journal>>>,
    journal_path: PathBuf,
    stop_wait: Duration,
    kill_grace: Duration,
    poll_interval: Duration,
}

impl Daemon {
    pub fn new(engine: Engine, access: AccessControl, polkit: Box<dyn PolkitChecker>) -> Daemon {
        let shared = engine.shared_status();
        let cancel = engine.cancel_handle();
        let runner = engine.runner_handle();
        let core = engine.core_handle();
        let journal_shared = engine.journal_handle();
        let journal_path = engine.journal_path();
        let config = engine.config();
        Daemon {
            engine: Arc::new(Mutex::new(engine)),
            access: Arc::new(Mutex::new(access)),
            polkit: Arc::new(Mutex::new(polkit)),
            shared,
            start_thread: Arc::new(Mutex::new(None)),
            cancel,
            runner,
            core,
            journal_shared,
            journal_path,
            stop_wait: config.stop_wait,
            kill_grace: config.kill_grace,
            poll_interval: config.poll_interval,
        }
    }

    /// Daemon dry-run (mock runner/spawner/polkit) untuk smoke test CI:
    /// tidak mengubah sistem apa pun.
    pub fn dry_run(journal_path: PathBuf, allow_uids: Vec<u32>) -> Daemon {
        let engine = Engine::new(
            Box::new(MockRunner::dry_run()),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::Connect)),
            journal_path,
            EngineConfig::fast(),
        );
        Daemon::new(
            engine,
            AccessControl::new(allow_uids),
            Box::new(AllowPolkit),
        )
    }

    /// Recovery journal sebelum menerima koneksi (dipakai main).
    pub fn recover(&self) -> String {
        self.engine.lock().unwrap().recover()
    }

    fn snapshot(&self) -> StatusSnapshot {
        self.shared.lock().unwrap().clone()
    }

    fn snapshot_response(&self, ok: bool, stage: &str, message: String) -> Response {
        let snap = self.snapshot();
        Response::new(ok, &snap.state, stage, message)
    }

    fn status_ok_response(&self) -> Response {
        let snap = self.snapshot();
        let ok = !matches!(
            snap.state,
            State::Error { .. } | State::CleanupFailed { .. }
        );
        // Core terpasang hilang (dihapus manual selagi helper
        // terpasang): laporkan sebagai stage validasi agar GUI
        // menampilkan pemberitahuan + tombol pasang ulang, bukan
        // error mentah saat start berikutnya.
        if matches!(snap.state, State::Disconnected)
            && !sibling_core_candidates()
                .iter()
                .any(|c| core_usable(c, core_owner_uid()).is_ok())
        {
            return Response::new(
                ok,
                &snap.state,
                "validasi",
                "core terpasang tidak ditemukan; pasang ulang helper",
            );
        }
        Response::new(ok, &snap.state, &snap.stage, snap.message)
    }

    /// Tunggu thread start selesai (dipakai stop_tun dan test).
    pub fn wait_start_done(&self) {
        let handle = self.start_thread.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }

    /// Tunggu thread start selesai dengan batas: true bila selesai
    /// (handle di-join), false bila melewati batas (handle tetap
    /// di slot; thread terlambat wajib memeriksa cancel sebelum
    /// apply apa pun).
    fn wait_start_done_timeout(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let slot = self.start_thread.lock().unwrap();
                match slot.as_ref() {
                    None => return true,
                    Some(h) if h.is_finished() => {}
                    Some(_) => {
                        if Instant::now() >= deadline {
                            return false;
                        }
                    }
                }
            }
            if self
                .start_thread
                .lock()
                .unwrap()
                .as_ref()
                .map(|h| h.is_finished())
                .unwrap_or(true)
            {
                self.wait_start_done();
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Cleanup darurat stop: thread start melewati batas tunggu.
    /// Bunuh core (SIGTERM, grace, SIGKILL), jalankan plan cleanup
    /// journal, verifikasi route bersih — semua terbatas deadline
    /// agar stop total < 10 detik. Thread start yang terlambat
    /// memeriksa cancel sebelum apply dan cleanup-nya idempotent.
    fn emergency_cleanup(&self) -> Response {
        let deadline = Instant::now() + Duration::from_secs(6);
        {
            let mut snap = self.shared.lock().unwrap();
            snap.state = State::Stopping;
            snap.stage = "cleanup".into();
            snap.message =
                "stop paksa: thread start melewati batas; cleanup journal dijalankan".into();
        }
        // Bunuh core lewat handle bersama.
        let core_taken = {
            let mut guard = loop {
                match self.core.try_lock() {
                    Ok(g) => break Some(g),
                    Err(_) => {
                        if Instant::now() >= deadline {
                            break None;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            };
            guard.as_mut().and_then(|g| g.take())
        };
        if let Some(mut core) = core_taken {
            core.terminate();
            let grace_end = (Instant::now() + self.kill_grace).min(deadline);
            while core.try_wait().is_none() && Instant::now() < grace_end {
                std::thread::sleep(self.poll_interval);
            }
            if core.try_wait().is_none() {
                core.kill();
                let grace_end = (Instant::now() + self.kill_grace).min(deadline);
                while core.try_wait().is_none() && Instant::now() < grace_end {
                    std::thread::sleep(self.poll_interval);
                }
            }
        }
        // Journal dari cermin bersama, fallback file journal.
        let journal = self.journal_shared.lock().unwrap().clone().or_else(|| {
            std::fs::read_to_string(&self.journal_path)
                .ok()
                .and_then(|t| Journal::from_json(&t).ok())
        });
        let mut clean = true;
        if let Some(journal) = &journal {
            let mut runner_guard = loop {
                match self.runner.try_lock() {
                    Ok(g) => break Some(g),
                    Err(_) => {
                        if Instant::now() >= deadline {
                            break None;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            };
            match runner_guard.as_mut() {
                Some(runner) => {
                    let _notes = execute_plan_idempotent(&mut ***runner, &plan_cleanup(journal));
                    let clean_v4 = runner
                        .run("ip", &["route"])
                        .map(|o| !o.contains(&format!("dev {IFACE}")))
                        .unwrap_or(false);
                    let clean_v6 = runner
                        .run("ip", &["-6", "route"])
                        .map(|o| !o.contains(&format!("dev {IFACE}")))
                        .unwrap_or(true);
                    clean = clean_v4 && clean_v6;
                }
                None => clean = false,
            }
        }
        if clean {
            if self.journal_path.exists() {
                let _ = std::fs::remove_file(&self.journal_path);
            }
            *self.journal_shared.lock().unwrap() = None;
            let msg = "TUN dimatikan (stop paksa sesudah thread start melewati batas); \
                       route/DNS dipulihkan"
                .to_string();
            {
                let mut snap = self.shared.lock().unwrap();
                snap.state = State::Disconnected;
                snap.stage = "disconnected".into();
                snap.message = msg.clone();
            }
            Response::new(true, &State::Disconnected, "cleanup", msg)
        } else {
            let msg = "cleanup paksa gagal: route dev usque0 masih ada atau runner sibuk; \
                       journal dipertahankan"
                .to_string();
            {
                let mut snap = self.shared.lock().unwrap();
                snap.state = State::CleanupFailed {
                    stage: "cleanup".into(),
                };
                snap.stage = "cleanup".into();
                snap.message = msg.clone();
            }
            Response::new(
                false,
                &State::CleanupFailed {
                    stage: "cleanup".into(),
                },
                "cleanup",
                msg,
            )
        }
    }

    pub fn handle(
        &self,
        cmd: HelperCommand,
        uid: u32,
        pid: u32,
        starttime: Option<u64>,
    ) -> Response {
        match cmd {
            HelperCommand::Status => match self.access.lock().unwrap().check_status(uid) {
                Ok(()) => self.status_ok_response(),
                Err(e) => self.snapshot_response(false, "otorisasi", e),
            },
            HelperCommand::StartTun {
                core_path,
                config_path,
                transport,
                sni,
                connect_port,
                endpoint,
                dns,
            } => {
                if let Err(e) = self.access.lock().unwrap().check_start_stop(uid) {
                    return self.snapshot_response(false, "otorisasi", e);
                }
                let req = match validate_start(
                    &StartParams {
                        core_path: &core_path,
                        config_path: &config_path,
                        transport,
                        sni: &sni,
                        connect_port,
                        endpoint: &endpoint,
                        dns: &dns,
                    },
                    uid,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        return self.snapshot_response(false, "validasi", e);
                    }
                };
                // Gerbang start: tolak bila thread start masih jalan atau
                // state bukan Disconnected/Error. Slot thread dipegang
                // selama pemeriksaan+spawn agar tidak ada dua start.
                let mut slot = self.start_thread.lock().unwrap();
                // Thread start lama yang sudah selesai (mis. sesudah
                // cleanup darurat stop) tidak boleh mengunci start
                // berikutnya: join dan bebaskan slot.
                if slot.as_ref().map(|h| h.is_finished()).unwrap_or(false) {
                    if let Some(h) = slot.take() {
                        let _ = h.join();
                    }
                }
                if slot.is_some() {
                    return self.snapshot_response(
                        false,
                        "state",
                        "start_tun ditolak: start sebelumnya masih berjalan".into(),
                    );
                }
                match self.snapshot().state {
                    State::Disconnected | State::Error { .. } => {}
                    State::CleanupFailed { .. } => {
                        return self.snapshot_response(
                            false,
                            "cleanup",
                            "cleanup sebelumnya gagal; jalankan stop_tun untuk mencoba cleanup lagi"
                                .into(),
                        );
                    }
                    other => {
                        return self.snapshot_response(
                            false,
                            "state",
                            format!("start_tun ditolak: state sekarang {}", other.as_str()),
                        );
                    }
                }
                {
                    let mut snap = self.shared.lock().unwrap();
                    snap.state = State::Starting;
                    snap.stage = "polkit".into();
                    snap.message = "menunggu otorisasi polkit…".into();
                }
                // Cancel direset SEBELUM polkit (bukan di engine.start)
                // agar stop_tun yang tiba selama polkit tidak tertimpa.
                self.cancel.store(false, Ordering::SeqCst);
                // Otorisasi SINKRON selagi peer masih terhubung: klien
                // berumur pendek (skrip python per panggilan) keluar
                // sesudah balasan starting, dan pkcheck atas pid yang
                // sudah mati ditolak "Not authorized" (bukti Tes 1).
                // Prompt manusia membuat balasan ini bisa menunggu;
                // klien memakai timeout baca 180 detik.
                if let Err(e) = self.polkit.lock().unwrap().authorize(pid, starttime) {
                    self.engine.lock().unwrap().set_error("polkit", e.clone());
                    return Response::new(
                        false,
                        &State::Error {
                            stage: "polkit".into(),
                        },
                        "polkit",
                        e,
                    );
                }
                self.access.lock().unwrap().record_owner(uid);
                let start_message = match &req.core_note {
                    Some(note) => format!("{note}; memproses start_tun…"),
                    None => "memproses start_tun…".to_string(),
                };
                {
                    let mut snap = self.shared.lock().unwrap();
                    snap.stage = "start".into();
                    snap.message = start_message.clone();
                }
                let daemon = self.clone();
                *slot = Some(std::thread::spawn(move || {
                    daemon.run_start_thread(req, uid);
                }));
                drop(slot);
                Response::new(true, &State::Starting, "start", &start_message)
            }
            HelperCommand::StopTun => {
                if let Err(e) = self.access.lock().unwrap().check_start_stop(uid) {
                    return self.snapshot_response(false, "otorisasi", e);
                }
                if let Err(e) = self.polkit.lock().unwrap().authorize(pid, starttime) {
                    return self.snapshot_response(false, "polkit", e);
                }
                // Stop saat Starting: batalkan spawn-wait segera
                // (flag cancel diperiksa loop spawn + sebelum tiap
                // perintah apply), tunggu thread start dengan BATAS
                // stop_wait; bila melewati batas, cleanup darurat
                // journal dijalankan dan stop tetap membalas —
                // stop tidak pernah menunggu join tanpa batas
                // (temuan lapangan m9: Putuskan tidak mau berhenti).
                self.cancel.store(true, Ordering::SeqCst);
                let resp = if self.wait_start_done_timeout(self.stop_wait) {
                    self.engine.lock().unwrap().stop()
                } else {
                    self.emergency_cleanup()
                };
                if self.snapshot().state == State::Disconnected {
                    self.access.lock().unwrap().clear_owner();
                }
                resp
            }
        }
    }

    /// Badan thread start: engine.start (konflik → snapshot → journal
    /// → spawn → apply → verifikasi). Otorisasi polkit sudah dilakukan
    /// sinkron di handler selagi peer hidup.
    fn run_start_thread(&self, req: ValidatedStart, uid: u32) {
        let _resp = self.engine.lock().unwrap().start(&req, uid);
        match self.snapshot().state {
            State::Connected => spawn_monitor(self.clone()),
            State::CleanupFailed { .. } => {}
            _ => self.access.lock().unwrap().clear_owner(),
        }
    }
}

/// Layani satu koneksi: baca baris JSON, balas satu baris per request.
pub fn handle_connection(stream: UnixStream, daemon: &Daemon) {
    let (uid, pid, starttime) = match peer_cred(&stream) {
        Ok((uid, pid)) => (uid, pid, process_starttime(pid)),
        Err(e) => {
            let mut s = stream;
            let resp = Response::new(false, &State::Disconnected, "otorisasi", e);
            let _ = writeln!(s, "{}", resp.to_json_line());
            return;
        }
    };
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<HelperCommand>(&line) {
            Ok(cmd) => daemon.handle(cmd, uid, pid, starttime),
            Err(e) => {
                daemon.snapshot_response(false, "validasi", format!("request tidak valid: {e}"))
            }
        };
        if writeln!(writer, "{}", resp.to_json_line()).is_err() {
            break;
        }
    }
}

fn spawn_monitor(daemon: Daemon) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(200));
        let acted = daemon.engine.lock().unwrap().poll_monitor();
        if acted {
            match daemon.snapshot().state {
                State::CleanupFailed { .. } => {}
                _ => daemon.access.lock().unwrap().clear_owner(),
            }
            break;
        }
        if daemon.snapshot().state != State::Connected {
            break;
        }
    });
}

/// Loop accept daemon. Setiap koneksi dilayani di thread sendiri;
/// status dibaca dari snapshot bersama sehingga tidak menunggu start.
pub fn serve(listener: UnixListener, daemon: Daemon) {
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let d = daemon.clone();
                std::thread::spawn(move || handle_connection(s, &d));
            }
            Err(e) => {
                eprintln!("[usque-helper] accept gagal: {e}");
            }
        }
    }
}

/// Siapkan socket: buat direktori, hapus socket basi, bind, chmod 0666.
/// Socket sengaja world-writable: otorisasi dilakukan peer-cred + polkit
/// per request, bukan izin file — agar GUI user mana pun bisa connect dan
/// menerima penolakan yang jelas, bukan error connect yang membingungkan.
pub fn bind_socket(path: &Path) -> Result<UnixListener, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("gagal membuat direktori socket: {e}"))?;
        }
    }
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("gagal menghapus socket basi: {e}"))?;
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("gagal bind socket: {e}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))
        .map_err(|e| format!("gagal chmod socket: {e}"))?;
    Ok(listener)
}

// ---------------------------------------------------------------------------
// Test
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "usque-helper-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn current_uid() -> u32 {
        unsafe { libc::getuid() }
    }

    /// Buat core executable + config 0600 di dir temp; kembalikan path-nya.
    fn make_core_config(dir: &Path) -> (PathBuf, PathBuf) {
        let core = dir.join("usque");
        std::fs::write(&core, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.join("config.json");
        std::fs::write(&config, "{}").unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        (core, config)
    }

    fn start_cmd(core: &Path, config: &Path) -> HelperCommand {
        HelperCommand::StartTun {
            core_path: core.display().to_string(),
            config_path: config.display().to_string(),
            transport: Transport::Http2,
            sni: "io.ruangguru.com".into(),
            connect_port: 443,
            endpoint: "162.159.198.2".into(),
            dns: vec!["1.1.1.1".into(), "1.0.0.1".into()],
        }
    }

    fn journal_fixture() -> Journal {
        Journal {
            endpoint: "162.159.198.2".into(),
            iface: "usque0".into(),
            gateway: Some("10.83.2.101".into()),
            dev: Some("wlan0".into()),
            snapshot: Snapshot::default(),
            applied: vec![],
            dns: vec!["1.1.1.1".into()],
            core_pid: None,
            owner_uid: None,
        }
    }

    fn make_engine(
        dir: &Path,
        mock_state: MockState,
        behavior: MockCoreBehavior,
    ) -> (Engine, Arc<Mutex<MockState>>, Arc<AtomicBool>) {
        let runner = MockRunner::new(mock_state);
        let shared = Arc::clone(&runner.state);
        let spawner = MockCoreSpawner::new(behavior);
        let kill = Arc::clone(&spawner.kill_switch);
        let engine = Engine::new(
            Box::new(runner),
            Box::new(spawner),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        (engine, shared, kill)
    }

    fn validated(dir: &Path) -> ValidatedStart {
        let (core, config) = make_core_config(dir);
        validate_start(
            &StartParams {
                core_path: &core.display().to_string(),
                config_path: &config.display().to_string(),
                transport: Transport::Http2,
                sni: "io.ruangguru.com",
                connect_port: 443,
                endpoint: "162.159.198.2",
                dns: &["1.1.1.1".to_string(), "1.0.0.1".to_string()],
            },
            current_uid(),
        )
        .unwrap()
    }

    /// Pembungkus ringkas untuk test validasi (transport quic, sni kosong).
    fn vstart(
        core: &str,
        cfg: &str,
        port: u32,
        endpoint: &str,
        dns: &[String],
        uid: u32,
    ) -> Result<ValidatedStart, String> {
        validate_start(
            &StartParams {
                core_path: core,
                config_path: cfg,
                transport: Transport::Quic,
                sni: "",
                connect_port: port,
                endpoint,
                dns,
            },
            uid,
        )
    }

    // --- Test lama M1 yang dipertahankan (disesuaikan API M2) ---

    #[test]
    fn parse_route_get_extracts_gateway_and_dev() {
        let (gw, dev) = parse_route_get("162.159.198.2 via 10.83.2.101 dev wlan0 src 10.83.2.37");
        assert_eq!(gw.as_deref(), Some("10.83.2.101"));
        assert_eq!(dev.as_deref(), Some("wlan0"));
    }

    #[test]
    fn snapshot_uses_mock_runner() {
        let mut mock = MockRunner::dry_run();
        let snap = take_snapshot(&mut mock, "162.159.198.2").unwrap();
        assert_eq!(snap.gateway.as_deref(), Some("192.168.1.1"));
        assert_eq!(snap.dev.as_deref(), Some("eth0"));
        assert!(snap.route_v4.contains("eth0"));
        assert_eq!(mock.state.lock().unwrap().calls.len(), 4);
    }

    #[test]
    fn apply_plan_pins_endpoint_before_default() {
        let plan = plan_apply(
            &journal_fixture(),
            &["1.1.1.1".into(), "2606:4700:4700::1111".into()],
        );
        let text: Vec<String> = plan
            .iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect();
        assert!(text[0].contains("162.159.198.2/32 via 10.83.2.101 dev wlan0"));
        assert!(text[1].contains("default dev usque0 metric 1"));
        assert!(text
            .iter()
            .any(|t| t.contains("resolvectl dns usque0 1.1.1.1")));
        assert!(text
            .iter()
            .any(|t| t.contains("resolvectl domain usque0 ~.")));
        assert!(text
            .iter()
            .any(|t| t.contains("resolvectl default-route usque0 true")));
        // Semua resolvectl sesudah semua route.
        let last_route = text
            .iter()
            .rposition(|t| t.contains("route replace"))
            .unwrap();
        let first_dns = text.iter().position(|t| t.contains("resolvectl")).unwrap();
        assert!(first_dns > last_route);
    }

    #[test]
    fn cleanup_plan_reverts_dns_and_routes() {
        let plan = plan_cleanup(&journal_fixture());
        let text: Vec<String> = plan
            .iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect();
        assert_eq!(text[0], "resolvectl revert usque0");
        assert!(text
            .iter()
            .any(|t| t.contains("route del default dev usque0")));
        assert!(text
            .iter()
            .any(|t| t.contains("-6 route del default dev usque0")));
        assert!(text
            .iter()
            .any(|t| t.contains("route del 162.159.198.2/32 via 10.83.2.101")));
    }

    #[test]
    fn execute_plan_records_and_stops_on_error() {
        let mut mock = MockRunner::dry_run();
        let done = execute_plan(
            &mut mock,
            &plan_apply(&journal_fixture(), &["1.1.1.1".into()]),
        )
        .unwrap();
        assert_eq!(done.len(), 6);
        let mut st = MockState::dry_run();
        st.fail_on = Some("ip route replace default dev usque0 metric 1".into());
        let mut mock = MockRunner::new(st);
        assert!(execute_plan(
            &mut mock,
            &plan_apply(&journal_fixture(), &["1.1.1.1".into()])
        )
        .is_err());
        assert_eq!(mock.state.lock().unwrap().calls.len(), 2);
    }

    #[test]
    fn journal_json_roundtrip() {
        let j = journal_fixture();
        let back = Journal::from_json(&j.to_json().unwrap()).unwrap();
        assert_eq!(j, back);
    }

    #[test]
    fn command_enum_is_closed_json() {
        let cmd: HelperCommand = serde_json::from_str(
            r#"{"cmd":"start_tun","core_path":"/x/usque","config_path":"/x/config.json","transport":"http2","sni":"io.ruangguru.com","connect_port":443,"endpoint":"162.159.198.2","dns":["1.1.1.1"]}"#,
        )
        .unwrap();
        assert!(matches!(cmd, HelperCommand::StartTun { .. }));
        assert!(serde_json::from_str::<HelperCommand>(r#"{"cmd":"rm_rf"}"#).is_err());
        assert!(serde_json::from_str::<HelperCommand>(r#"{"cmd":"status"}"#).is_ok());
        // transport tak dikenal ditolak di parse.
        assert!(serde_json::from_str::<HelperCommand>(
            r#"{"cmd":"start_tun","core_path":"/x","config_path":"/y","transport":"udp","connect_port":443,"endpoint":"1.2.3.4","dns":[]}"#
        )
        .is_err());
    }

    // --- Validasi ---

    #[test]
    fn sni_validation_rejects_bad_hostnames() {
        for bad in ["a b", "a;rm", "-x", "x-", "a..b", ".a", "a.", "a_b", "a/b"] {
            assert!(validate_sni(bad).is_err(), "sni {bad:?} harus ditolak");
        }
        assert!(validate_sni("").is_ok());
        assert!(validate_sni("io.ruangguru.com").is_ok());
        assert!(validate_sni("a-b.example-1.com").is_ok());
        assert!(validate_sni(&"a".repeat(254)).is_err());
    }

    #[test]
    fn validate_start_rejects_bad_port_endpoint_dns() {
        let dir = temp_dir("validasi-dasar");
        let (core, config) = make_core_config(&dir);
        let c = core.display().to_string();
        let cfg = config.display().to_string();
        let uid = current_uid();
        let dns = vec!["1.1.1.1".to_string()];
        for port in [0u32, 70000] {
            assert!(vstart(&c, &cfg, port, "162.159.198.2", &dns, uid).is_err());
        }
        assert!(vstart(&c, &cfg, 443, "example.com", &dns, uid).is_err());
        assert!(vstart(&c, &cfg, 443, "162.159.198.2", &[], uid).is_err());
        let five: Vec<String> = (0..5).map(|_| "1.1.1.1".to_string()).collect();
        assert!(vstart(&c, &cfg, 443, "162.159.198.2", &five, uid).is_err());
        assert!(vstart(
            &c,
            &cfg,
            443,
            "162.159.198.2",
            &["bukan-ip".to_string()],
            uid
        )
        .is_err());
        // Endpoint v6 valid.
        assert!(vstart(&c, &cfg, 443, "2606:4700::1", &dns, uid).is_ok());
    }

    #[test]
    fn validate_start_rejects_config_mode_and_owner() {
        let dir = temp_dir("validasi-config");
        let (core, config) = make_core_config(&dir);
        let c = core.display().to_string();
        let cfg = config.display().to_string();
        let dns = vec!["1.1.1.1".to_string()];
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = vstart(&c, &cfg, 443, "162.159.198.2", &dns, current_uid()).unwrap_err();
        assert!(err.contains("0600"), "{err}");
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
        let err = vstart(&c, &cfg, 443, "162.159.198.2", &dns, current_uid() + 9999).unwrap_err();
        assert!(err.contains("uid"), "{err}");
    }

    #[test]
    fn validate_start_rejects_bad_paths() {
        let dir = temp_dir("validasi-path");
        let (core, config) = make_core_config(&dir);
        let c = core.display().to_string();
        let cfg = config.display().to_string();
        let dns = vec!["1.1.1.1".to_string()];
        let uid = current_uid();
        assert!(vstart("relatif/usque", &cfg, 443, "1.2.3.4", &dns, uid).is_err());
        assert!(vstart(&c, "relatif/config.json", 443, "1.2.3.4", &dns, uid).is_err());
        assert!(vstart("/tidak/ada/usque", &cfg, 443, "1.2.3.4", &dns, uid).is_err());
        std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(vstart(&c, &cfg, 443, "1.2.3.4", &dns, uid).is_err());
    }

    #[test]
    fn resolve_core_falls_back_from_appimage_mount_to_installed() {
        // Laporan lapangan v0.1.2: core_path mount AppImage tidak
        // terbaca root; helper memakai core terpasang sibling.
        let dir = temp_dir("core-fallback");
        let installed = dir.join("usque-core");
        std::fs::write(&installed, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mount_core = Path::new("/tmp/.mount_usque-XXXX/usr/lib/usque-gui/usque-core");
        let (resolved, note) =
            resolve_core_path(mount_core, std::slice::from_ref(&installed), current_uid()).unwrap();
        assert_eq!(resolved, installed);
        let note = note.expect("fallback wajib bercatatan");
        assert!(note.contains("memakai core terpasang"), "{note}");
    }

    #[test]
    fn resolve_core_rejects_user_owned_core() {
        // Core milik uid lain (bukan owner helper) tidak pernah
        // di-spawn; tanpa kandidat terpasang yang layak -> Err.
        let dir = temp_dir("core-owner");
        let core = dir.join("usque-core");
        std::fs::write(&core, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wrong_owner = current_uid() + 4242;
        let err = resolve_core_path(&core, &[], wrong_owner).unwrap_err();
        assert!(err.contains("root-owned"), "{err}");
        // Owner benar -> diterima tanpa catatan.
        let (resolved, note) = resolve_core_path(&core, &[], current_uid()).unwrap();
        assert_eq!(resolved, core);
        assert!(note.is_none());
    }

    #[test]
    fn resolve_core_rejects_group_writable_core() {
        let dir = temp_dir("core-mode");
        let core = dir.join("usque-core");
        std::fs::write(&core, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o775)).unwrap();
        let err = resolve_core_path(&core, &[], current_uid()).unwrap_err();
        assert!(err.contains("group/other"), "{err}");
    }

    #[test]
    fn core_args_follow_contract_order() {
        let dir = temp_dir("core-args");
        let mut req = validated(&dir);
        req.connect_port = 8443;
        let args = build_core_args(&req);
        assert_eq!(
            args,
            vec![
                "-c",
                req.config_path.display().to_string().as_str(),
                "nativetun",
                "-n",
                "usque0",
                "--status-json",
                "--http2",
                "--connect-port",
                "8443",
                "--sni-address",
                "io.ruangguru.com",
            ]
        );
        req.transport = Transport::Quic;
        req.connect_port = 443;
        req.sni = String::new();
        let args = build_core_args(&req);
        assert!(!args.contains(&"--http2".to_string()));
        assert!(!args.contains(&"--connect-port".to_string()));
        assert!(!args.contains(&"--sni-address".to_string()));
    }

    // --- Konflik TUN generik ---

    #[test]
    fn parse_link_show_detects_tun_like() {
        let out = "1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536\\    link/loopback 00:00:00:00:00:00\n2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500\\    link/ether 52:54:00:12:34:56\n3: tun0: <POINTOPOINT,MULTICAST,NOARP,UP,LOWER_UP> mtu 1280\\    link/none \\    tun type tun pi off\n4: wg0: <POINTOPOINT,NOARP,UP,LOWER_UP> mtu 1420\\    link/none\n5: tap0: <BROADCAST,MULTICAST> mtu 1500\\    link/ether 00:00:00:00:00:01 \\    tun type tap pi off\n";
        let links = parse_link_show_d(out);
        let by_name = |n: &str| links.iter().find(|l| l.name == n).unwrap().clone();
        assert!(by_name("tun0").tun_like && by_name("tun0").up);
        assert!(by_name("wg0").tun_like && by_name("wg0").up);
        assert!(by_name("tap0").tun_like && !by_name("tap0").up);
        assert!(!by_name("eth0").tun_like);
    }

    #[test]
    fn conflict_when_usque0_already_exists() {
        let dir = temp_dir("konflik-usque0");
        let mut st = MockState::dry_run();
        st.usque0_mode = Usque0Mode::AlwaysExists;
        let (mut engine, shared, _kill) = make_engine(&dir, st, MockCoreBehavior::Connect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(!resp.ok);
        assert_eq!(resp.stage, "konflik");
        assert!(resp.message.contains("usque0"));
        assert!(!dir.join("journal.json").exists());
        assert!(!shared
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c.contains("route replace")));
    }

    #[test]
    fn conflict_when_other_tun_up() {
        let dir = temp_dir("konflik-tun0");
        let mut st = MockState::dry_run();
        st.link_d_output.push_str("3: tun0: <POINTOPOINT,MULTICAST,NOARP,UP,LOWER_UP> mtu 1280\\    link/none \\    tun type tun pi off\n");
        let (mut engine, _shared, _kill) = make_engine(&dir, st, MockCoreBehavior::Connect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(!resp.ok);
        assert_eq!(resp.stage, "konflik");
        assert!(resp.message.contains("tun0"), "{}", resp.message);
    }

    #[test]
    fn conflict_when_default_route_points_to_tun() {
        let dir = temp_dir("konflik-default");
        let mut st = MockState::dry_run();
        // tun0 tidak UP sebagai interface TUN terdeteksi detail, tetapi
        // default route menunjuknya (device fisik dari route get = eth0).
        st.route_v4 = "default dev wg0 proto static metric 50\ndefault via 192.168.1.1 dev eth0 proto dhcp metric 100\n".into();
        let (mut engine, _shared, _kill) = make_engine(&dir, st, MockCoreBehavior::Connect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(!resp.ok);
        assert_eq!(resp.stage, "konflik");
        assert!(resp.message.contains("wg0"), "{}", resp.message);
    }

    #[test]
    fn tun_down_does_not_block_start() {
        let dir = temp_dir("tun-down");
        let mut st = MockState::dry_run();
        st.link_d_output.push_str("3: tap0: <BROADCAST,MULTICAST> mtu 1500\\    link/ether 00:00:00:00:00:01 \\    tun type tap pi off\n");
        let (mut engine, _shared, _kill) = make_engine(&dir, st, MockCoreBehavior::Connect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(resp.ok, "{}", resp.message);
        assert_eq!(resp.state, "connected");
    }

    // --- Start sukses: urutan, journal, stop ---

    #[test]
    fn start_applies_in_order_and_journal_written_first() {
        let dir = temp_dir("start-sukses");
        let mut st = MockState::dry_run();
        st.journal_path = Some(dir.join("journal.json"));
        let (mut engine, shared, _kill) = make_engine(&dir, st, MockCoreBehavior::Connect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(resp.ok, "{}", resp.message);
        assert_eq!(resp.state, "connected");
        assert_eq!(resp.stage, "apply");
        let st = shared.lock().unwrap();
        assert!(
            st.journal_seen_before_apply,
            "journal harus ada sebelum apply pertama"
        );
        let pos = |needle: &str| st.calls.iter().position(|c| c.contains(needle)).unwrap();
        assert!(pos("route replace 162.159.198.2/32") < pos("route replace default dev usque0"));
        assert!(pos("route replace default dev usque0") < pos("resolvectl dns usque0"));
        assert!(pos("resolvectl dns usque0") < pos("resolvectl domain usque0"));
        assert!(pos("resolvectl domain usque0") < pos("resolvectl default-route usque0 true"));
        assert!(pos("resolvectl default-route usque0 true") < pos("route get 1.1.1.1"));
        assert!(dir.join("journal.json").exists());
    }

    #[test]
    fn stop_cleans_up_in_order_and_removes_journal() {
        let dir = temp_dir("stop-sukses");
        let (mut engine, shared, _kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::Connect);
        assert!(engine.start(&validated(&dir), current_uid()).ok);
        let resp = engine.stop();
        assert!(resp.ok, "{}", resp.message);
        assert_eq!(resp.state, "disconnected");
        assert!(!dir.join("journal.json").exists());
        let st = shared.lock().unwrap();
        let pos = |needle: &str| st.calls.iter().rposition(|c| c.contains(needle)).unwrap();
        assert!(pos("resolvectl revert usque0") < pos("route del default dev usque0"));
        assert!(pos("route del default dev usque0") < pos("route del 162.159.198.2/32"));
    }

    #[test]
    fn stop_reports_cleanup_failed_when_route_remains() {
        let dir = temp_dir("cleanup-gagal");
        let (mut engine, shared, _kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::Connect);
        assert!(engine.start(&validated(&dir), current_uid()).ok);
        shared.lock().unwrap().route_has_usque0 = true;
        let resp = engine.stop();
        assert!(!resp.ok);
        assert_eq!(resp.state, "cleanup_failed");
        assert!(
            dir.join("journal.json").exists(),
            "journal harus dipertahankan"
        );
        // Coba lagi setelah route sisa hilang → bersih.
        shared.lock().unwrap().route_has_usque0 = false;
        let resp = engine.stop();
        assert!(resp.ok);
        assert!(!dir.join("journal.json").exists());
    }

    #[test]
    fn timeout_waiting_connected_cleans_up() {
        let dir = temp_dir("timeout");
        let (mut engine, shared, _kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::NeverConnect);
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(!resp.ok);
        assert_eq!(resp.stage, "timeout");
        assert_eq!(resp.state, "error");
        assert!(!dir.join("journal.json").exists());
        let st = shared.lock().unwrap();
        assert!(st
            .calls
            .iter()
            .any(|c| c.contains("resolvectl revert usque0")));
        assert!(!st.calls.iter().any(|c| c.contains("route replace default")));
    }

    #[test]
    fn core_error_event_cleans_up() {
        // Error transien tanpa connected sesudahnya: helper menunggu
        // sampai deadline, lalu gagal timeout dengan last_error.
        let dir = temp_dir("core-error");
        let (mut engine, _shared, _kill) = make_engine(
            &dir,
            MockState::dry_run(),
            MockCoreBehavior::ErrorEvent("connect_failed timeout".into()),
        );
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(!resp.ok);
        assert_eq!(resp.stage, "timeout");
        assert!(
            resp.message.contains("connect_failed timeout"),
            "{}",
            resp.message
        );
        assert!(!dir.join("journal.json").exists());
    }

    #[test]
    fn core_error_then_connected_start_succeeds() {
        // Bukti lapangan Tes 1: error x509 sesaat lalu core retry dan
        // connected — start tidak boleh gagal pada error pertama.
        let dir = temp_dir("core-error-lalu-connected");
        let (mut engine, _shared, _kill) = make_engine(
            &dir,
            MockState::dry_run(),
            MockCoreBehavior::ErrorThenConnect("connect_failed x509: different public key".into()),
        );
        let resp = engine.start(&validated(&dir), current_uid());
        assert!(resp.ok, "{resp:?}");
        assert_eq!(engine.state().as_str(), "connected");
    }

    #[test]
    fn core_death_while_connected_triggers_cleanup() {
        let dir = temp_dir("core-mati");
        let (mut engine, shared, kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::Connect);
        assert!(engine.start(&validated(&dir), current_uid()).ok);
        kill.store(true, Ordering::SeqCst);
        assert!(engine.poll_monitor());
        assert_eq!(engine.state().as_str(), "error");
        assert_eq!(engine.state().stage(), "core_mati");
        assert!(!dir.join("journal.json").exists());
        let st = shared.lock().unwrap();
        assert!(st
            .calls
            .iter()
            .any(|c| c.contains("resolvectl revert usque0")));
        assert!(st
            .calls
            .iter()
            .any(|c| c.contains("route del 162.159.198.2/32")));
    }

    #[test]
    fn recovery_cleans_up_from_journal() {
        let dir = temp_dir("recovery");
        let journal_path = dir.join("journal.json");
        write_journal_atomic(&journal_path, &journal_fixture()).unwrap();
        let (mut engine, shared, _kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::Connect);
        let msg = engine.recover();
        assert!(msg.contains("cleanup selesai"), "{msg}");
        assert_eq!(engine.state().as_str(), "disconnected");
        assert!(!journal_path.exists());
        let st = shared.lock().unwrap();
        assert!(st
            .calls
            .iter()
            .any(|c| c.contains("resolvectl revert usque0")));
        assert!(st
            .calls
            .iter()
            .any(|c| c.contains("route del 162.159.198.2/32 via 10.83.2.101")));
    }

    #[test]
    fn recovery_without_journal_is_noop() {
        let dir = temp_dir("recovery-kosong");
        let (mut engine, _shared, _kill) =
            make_engine(&dir, MockState::dry_run(), MockCoreBehavior::Connect);
        let msg = engine.recover();
        assert!(msg.contains("tidak ada journal"));
        assert_eq!(engine.state().as_str(), "disconnected");
    }

    // --- Akses & polkit (level Daemon) ---

    #[test]
    fn polkit_deny_rejects_start() {
        let dir = temp_dir("polkit-deny");
        let (core, config) = make_core_config(&dir);
        let runner = MockRunner::dry_run();
        let shared = Arc::clone(&runner.state);
        let engine = Engine::new(
            Box::new(runner),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::Connect)),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(DenyPolkit));
        // Otorisasi sinkron selagi peer hidup: penolakan dibalas
        // seketika (bukan starting), tanpa thread start.
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 1234, None);
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.state, "error");
        assert_eq!(resp.stage, "polkit");
        daemon.wait_start_done();
        let resp = daemon.handle(HelperCommand::Status, current_uid(), 1234, None);
        assert!(!resp.ok);
        assert_eq!(resp.state, "error");
        assert_eq!(resp.stage, "polkit");
        assert!(shared.lock().unwrap().calls.is_empty());
        // Status tidak butuh polkit: tetap dijawab (state Error polkit
        // dilaporkan apa adanya, bukan ditolak otorisasi).
        let resp = daemon.handle(HelperCommand::Status, current_uid(), 1234, None);
        assert_eq!(resp.state, "error");
        assert_eq!(resp.stage, "polkit");
    }

    #[test]
    fn status_reports_missing_installed_core_as_validasi() {
        // Core terpasang dihapus manual selagi helper terpasang:
        // status melaporkannya sebagai validasi agar GUI
        // menawarkan pasang ulang, bukan error mentah saat start.
        let dir = temp_dir("status-core-hilang");
        let engine = Engine::new(
            Box::new(MockRunner::dry_run()),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::Connect)),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(AllowPolkit));
        let core_missing = !sibling_core_candidates()
            .iter()
            .any(|c| core_usable(c, core_owner_uid()).is_ok());
        let resp = daemon.handle(HelperCommand::Status, current_uid(), 1234, None);
        if core_missing {
            assert_eq!(resp.stage, "validasi", "{resp:?}");
            assert!(
                resp.message.contains("core terpasang tidak ditemukan"),
                "{resp:?}"
            );
        } else {
            assert_ne!(resp.stage, "validasi", "{resp:?}");
        }
    }

    #[test]
    fn polkit_authorize_sync_before_starting_with_pid_starttime() {
        // Bukti Tes 1: klien skrip keluar sesudah balasan starting,
        // jadi authorize harus sudah terjadi SEBELUM balasan itu,
        // dengan subjek pid,starttime.
        struct RecordingPolkit {
            #[allow(clippy::type_complexity)]
            calls: Arc<Mutex<Vec<(u32, Option<u64>)>>>,
        }
        impl PolkitChecker for RecordingPolkit {
            fn authorize(&mut self, pid: u32, starttime: Option<u64>) -> Result<(), String> {
                self.calls.lock().unwrap().push((pid, starttime));
                Ok(())
            }
        }
        let dir = temp_dir("polkit-sync");
        let (core, config) = make_core_config(&dir);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let engine = Engine::new(
            Box::new(MockRunner::dry_run()),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::Connect)),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        let daemon = Daemon::new(
            engine,
            AccessControl::new(vec![]),
            Box::new(RecordingPolkit {
                calls: Arc::clone(&calls),
            }),
        );
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 4321, Some(777));
        assert!(resp.ok && resp.state == "starting", "{resp:?}");
        // Saat balasan starting diterima klien, authorize sudah tuntas.
        assert_eq!(*calls.lock().unwrap(), vec![(4321, Some(777))]);
        daemon.wait_start_done();
        assert_eq!(pkcheck_process_arg(4321, Some(777)), "4321,777");
        assert_eq!(pkcheck_process_arg(4321, None), "4321");
        assert!(process_starttime(std::process::id()).is_some());
    }

    #[test]
    fn foreign_uid_rejected_by_allow_list() {
        let dir = temp_dir("uid-asing-list");
        let (core, config) = make_core_config(&dir);
        let daemon = Daemon::dry_run(dir.join("journal.json"), vec![current_uid()]);
        let resp = daemon.handle(start_cmd(&core, &config), current_uid() + 9999, 1234, None);
        assert!(!resp.ok);
        assert_eq!(resp.stage, "otorisasi");
        let resp = daemon.handle(HelperCommand::Status, current_uid() + 9999, 1234, None);
        assert!(!resp.ok);
        assert_eq!(resp.stage, "otorisasi");
    }

    #[test]
    fn owner_uid_rules_without_allow_list() {
        let dir = temp_dir("uid-pemilik");
        let (core, config) = make_core_config(&dir);
        let uid = current_uid();
        let daemon = Daemon::dry_run(dir.join("journal.json"), vec![]);
        // Sebelum ada pemilik, status uid mana pun boleh.
        assert!(daemon.handle(HelperCommand::Status, uid + 9999, 1, None).ok);
        // Start oleh uid → jadi pemilik (asinkron: tunggu thread start).
        let resp = daemon.handle(start_cmd(&core, &config), uid, 1, None);
        assert!(resp.ok, "{}", resp.message);
        assert_eq!(resp.state, "starting");
        daemon.wait_start_done();
        let resp = daemon.handle(HelperCommand::Status, uid, 1, None);
        assert!(resp.ok && resp.state == "connected", "{resp:?}");
        // UID asing ditolak untuk status & stop.
        assert_eq!(
            daemon
                .handle(HelperCommand::Status, uid + 9999, 1, None)
                .stage,
            "otorisasi"
        );
        assert_eq!(
            daemon
                .handle(HelperCommand::StopTun, uid + 9999, 1, None)
                .stage,
            "otorisasi"
        );
        // Pemilik stop → pemilik dihapus.
        assert!(daemon.handle(HelperCommand::StopTun, uid, 1, None).ok);
        assert!(daemon.handle(HelperCommand::Status, uid + 9999, 1, None).ok);
    }

    #[test]
    fn validation_failure_uses_validasi_stage() {
        let dir = temp_dir("stage-validasi");
        let (core, config) = make_core_config(&dir);
        let daemon = Daemon::dry_run(dir.join("journal.json"), vec![]);
        let mut cmd = start_cmd(&core, &config);
        if let HelperCommand::StartTun { sni, .. } = &mut cmd {
            *sni = "a;rm".into();
        }
        let resp = daemon.handle(cmd, current_uid(), 1, None);
        assert!(!resp.ok);
        assert_eq!(resp.stage, "validasi");
    }

    #[test]
    fn async_start_returns_starting_then_status_connected() {
        let dir = temp_dir("async-start");
        let (core, config) = make_core_config(&dir);
        let daemon = Daemon::dry_run(dir.join("journal.json"), vec![]);
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 1, None);
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.state, "starting");
        assert_eq!(resp.stage, "start");
        // Status bisa dibaca selama start berjalan (tidak terblokir).
        let mut connected = false;
        for _ in 0..200 {
            let st = daemon.handle(HelperCommand::Status, current_uid(), 1, None);
            if st.state == "connected" {
                connected = true;
                break;
            }
            assert_eq!(st.state, "starting", "{st:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(connected, "status tidak pernah connected");
        daemon.wait_start_done();
        assert!(
            daemon
                .handle(HelperCommand::StopTun, current_uid(), 1, None)
                .ok
        );
    }

    #[test]
    fn async_start_stage_progress_visible_in_status() {
        let dir = temp_dir("async-stage");
        let (core, config) = make_core_config(&dir);
        let runner = MockRunner::dry_run();
        let engine = Engine::new(
            Box::new(runner),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::NeverConnect)),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(AllowPolkit));
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 1, None);
        assert_eq!(resp.state, "starting");
        // Selama menunggu core (timeout 300ms), status harus menunjukkan
        // stage spawn — bukti stage diperbarui per tahap.
        let mut saw_spawn = false;
        for _ in 0..200 {
            let st = daemon.handle(HelperCommand::Status, current_uid(), 1, None);
            if st.state == "starting" && st.stage == "spawn" {
                saw_spawn = true;
                break;
            }
            if st.state == "error" {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(saw_spawn, "stage spawn tidak pernah terlihat di status");
        daemon.wait_start_done();
        let st = daemon.handle(HelperCommand::Status, current_uid(), 1, None);
        assert_eq!(st.state, "error");
        assert_eq!(st.stage, "timeout");
    }

    #[test]
    fn async_second_start_rejected_while_starting() {
        let dir = temp_dir("async-dua-start");
        let (core, config) = make_core_config(&dir);
        let engine = Engine::new(
            Box::new(MockRunner::dry_run()),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::NeverConnect)),
            dir.join("journal.json"),
            EngineConfig::fast(),
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(AllowPolkit));
        assert!(
            daemon
                .handle(start_cmd(&core, &config), current_uid(), 1, None)
                .ok
        );
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 1, None);
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.stage, "state");
        daemon.wait_start_done();
    }

    #[test]
    fn async_stop_during_starting_waits_and_cleans() {
        let dir = temp_dir("async-stop-starting");
        let (core, config) = make_core_config(&dir);
        let runner = MockRunner::dry_run();
        let shared = Arc::clone(&runner.state);
        // Deadline connect jauh (30 dtk): stop harus membatalkan
        // spawn-wait segera, bukan menunggu deadline (temuan
        // lapangan 11 Desember 2026).
        let engine = Engine::new(
            Box::new(runner),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::NeverConnect)),
            dir.join("journal.json"),
            EngineConfig {
                connect_timeout: Duration::from_secs(30),
                poll_interval: Duration::from_millis(5),
                kill_grace: Duration::from_millis(50),
                stop_wait: Duration::from_secs(5),
            },
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(AllowPolkit));
        assert!(
            daemon
                .handle(start_cmd(&core, &config), current_uid(), 1, None)
                .ok
        );
        // Beri thread start waktu masuk spawn-wait.
        std::thread::sleep(Duration::from_millis(100));
        // Stop saat Starting: membatalkan spawn-wait segera lalu
        // cleanup; hasil akhir disconnected, journal terhapus, route bersih.
        let t0 = Instant::now();
        let resp = daemon.handle(HelperCommand::StopTun, current_uid(), 1, None);
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "stop saat Starting harus cepat (pembatalan), bukan menunggu deadline 30 dtk: {:?}",
            t0.elapsed()
        );
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.state, "disconnected");
        assert!(!dir.join("journal.json").exists());
        let st = daemon.handle(HelperCommand::Status, current_uid(), 1, None);
        assert_eq!(st.state, "disconnected");
        let calls = shared.lock().unwrap().calls.clone();
        assert!(
            calls.iter().any(|c| c.contains("resolvectl revert usque0")),
            "cleanup harus berjalan: {calls:?}"
        );
    }

    #[test]
    fn stop_forced_when_start_thread_stuck_and_core_ignores_sigterm() {
        let dir = temp_dir("stop-paksa");
        let (core, config) = make_core_config(&dir);
        let mut state = MockState::dry_run();
        // Thread start tertahan di runner (perintah lambat) dan core
        // mengabaikan SIGTERM: stop tidak boleh menunggu join tanpa
        // batas — cleanup darurat journal yang menyimpulkan.
        state.link_show_delay = Some(Duration::from_millis(1500));
        let runner = MockRunner::new(state);
        let shared = Arc::clone(&runner.state);
        let engine = Engine::new(
            Box::new(runner),
            Box::new(MockCoreSpawner::new(MockCoreBehavior::IgnoreTerminate)),
            dir.join("journal.json"),
            EngineConfig {
                connect_timeout: Duration::from_secs(30),
                poll_interval: Duration::from_millis(5),
                kill_grace: Duration::from_millis(100),
                stop_wait: Duration::from_millis(100),
            },
        );
        let daemon = Daemon::new(engine, AccessControl::new(vec![]), Box::new(AllowPolkit));
        assert!(
            daemon
                .handle(start_cmd(&core, &config), current_uid(), 1, None)
                .ok
        );
        // Tunggu thread start masuk spawn-wait (journal tertulis;
        // cek konflik pertama ikut tertahan delay runner 1,5 dtk).
        for _ in 0..600 {
            if dir.join("journal.json").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(dir.join("journal.json").exists(), "journal harus tertulis");
        let t0 = Instant::now();
        let resp = daemon.handle(HelperCommand::StopTun, current_uid(), 1, None);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_secs(10),
            "stop paksa harus terbatas <10 dtk: {elapsed:?}"
        );
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.state, "disconnected");
        assert!(
            resp.message.contains("stop paksa"),
            "balasan harus menyebut stop paksa: {}",
            resp.message
        );
        assert!(!dir.join("journal.json").exists(), "journal harus terhapus");
        // Thread start terlambat selesai: tidak boleh menghidupkan
        // TUN lagi (state tetap disconnected, tidak ada apply route).
        daemon.wait_start_done();
        let st = daemon.handle(HelperCommand::Status, current_uid(), 1, None);
        assert_eq!(st.state, "disconnected", "{st:?}");
        let calls = shared.lock().unwrap().calls.clone();
        assert!(
            calls
                .iter()
                .any(|c| c.contains("route del default dev usque0")),
            "cleanup darurat harus menghapus route: {calls:?}"
        );
        assert!(
            !calls.iter().any(|c| c.contains("route replace")),
            "thread terlambat tidak boleh apply route: {calls:?}"
        );
        // Start berikutnya tidak terkunci slot thread lama.
        let resp = daemon.handle(start_cmd(&core, &config), current_uid(), 1, None);
        assert!(resp.ok, "{resp:?}");
        let resp = daemon.handle(HelperCommand::StopTun, current_uid(), 1, None);
        assert!(resp.ok, "{resp:?}");
        daemon.wait_start_done();
    }

    #[test]
    fn repeated_core_errors_are_deduped_with_summary() {
        let dir = temp_dir("dedupe-error");
        let (mut engine, _shared, _kill) = make_engine(
            &dir,
            MockState::dry_run(),
            MockCoreBehavior::RepeatedError("connect_failed unknown certificate".into(), 5),
        );
        let req = validated(&dir);
        let resp = engine.start(&req, current_uid());
        assert!(!resp.ok, "{resp:?}");
        assert_eq!(resp.stage, "timeout");
        assert!(
            resp.message.contains("berulang 5 kali"),
            "ringkasan pengulangan harus ada: {}",
            resp.message
        );
        // Snapshot terakhir adalah pesan timeout, bukan banjir error.
        let st = engine.status_response();
        assert!(st.message.contains("berulang 5 kali"), "{}", st.message);
    }

    #[test]
    fn peer_cred_reads_own_uid() {
        let (a, _b) = UnixStream::pair().unwrap();
        let (uid, pid) = peer_cred(&a).unwrap();
        assert_eq!(uid, current_uid());
        assert_eq!(pid, std::process::id());
    }

    #[test]
    fn parse_core_line_events() {
        assert_eq!(
            parse_core_line(r#"{"event":"connected","mode":"nativetun"}"#),
            Some(CoreEvent::Connected)
        );
        assert_eq!(
            parse_core_line(r#"{"event":"error","code":"connect_failed","message":"timeout"}"#),
            Some(CoreEvent::Error("connect_failed timeout".into()))
        );
        assert_eq!(parse_core_line("log biasa"), None);
    }

    #[test]
    fn endpoint_prefix_v4_and_v6() {
        assert_eq!(endpoint_prefix("162.159.198.2"), "162.159.198.2/32");
        assert_eq!(endpoint_prefix("2606:4700::1"), "2606:4700::1/128");
    }
}
