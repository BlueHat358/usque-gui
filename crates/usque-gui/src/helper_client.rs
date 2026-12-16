//! Klien socket helper TUN (M2, PRD §6.3/F7). Protokol: Unix stream
//! socket, JSON per baris. Satu koneksi per perintah: tulis satu baris
//! request, baca satu baris response.
//!
//! Bagian murni (pembangunan request, parsing response, pemetaan state
//! helper ke hasil transisi GUI) dipisah dari I/O socket agar teruji
//! tanpa TUN/route sungguhan.

use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;
use usque_logic::{Settings, Transport};

pub const DEFAULT_SOCKET_PATH: &str = "/run/usque-gui/helper.sock";
pub const SOCKET_ENV: &str = "USQUE_HELPER_SOCKET";

/// Batas baca balasan start_tun: otorisasi polkit sinkron di handler
/// bisa menunggu prompt manusia, jadi longgar (180 detik).
const START_TIMEOUT: Duration = Duration::from_secs(180);
const SHORT_TIMEOUT: Duration = Duration::from_secs(10);
/// stop_tun di helper terbatas (cancel + cleanup darurat < 10
/// detik sesudah otorisasi); 30 detik memberi margin polkit tanpa
/// membuat GUI menunggu dua menit seperti sebelumnya.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Pesan untuk helper yang tidak terinstall/tidak berjalan. Bukan error
/// mentah OS: pengguna diarahkan ke tombol install di GUI, skrip install
/// paket, atau mode Proxy.
pub const HELPER_MISSING_MESSAGE: &str = "Helper TUN belum terinstall atau belum berjalan. \
    Pasang lewat tombol \"Pasang helper TUN\" di layar utama GUI (password admin sekali), \
    atau jalankan scripts/install-helper-dev.sh dari folder paket; atau pakai mode Proxy.";

/// Path socket dari nilai env (murni, agar teruji tanpa mutasi env).
pub fn socket_path_from(env_value: Option<&str>) -> PathBuf {
    match env_value {
        Some(v) if !v.trim().is_empty() => PathBuf::from(v.trim()),
        _ => PathBuf::from(DEFAULT_SOCKET_PATH),
    }
}

pub fn default_socket_path() -> PathBuf {
    socket_path_from(std::env::var(SOCKET_ENV).ok().as_deref())
}

/// Parameter start TUN yang dikirim ke helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartTunParams {
    pub core_path: String,
    pub config_path: String,
    /// "http2" atau "quic" (konkret, bukan auto).
    pub transport: String,
    /// Kosong = SNI default MASQUE; tetap dikirim sebagai "".
    pub sni: String,
    pub connect_port: u16,
    pub endpoint: String,
    pub dns: Vec<String>,
}

impl StartTunParams {
    /// Ambil nilai efektif dari settings (winner diagnosa menang saat
    /// transport Auto, sama seperti mode Proxy).
    pub fn from_settings(settings: &Settings, core_path: PathBuf, config_path: PathBuf) -> Self {
        StartTunParams {
            core_path: core_path.to_string_lossy().into_owned(),
            config_path: config_path.to_string_lossy().into_owned(),
            transport: transport_wire(settings.effective_transport()).to_string(),
            sni: settings.effective_sni().to_string(),
            connect_port: settings.effective_connect_port(),
            endpoint: settings.effective_endpoint().to_string(),
            dns: dns_list(settings),
        }
    }
}

pub fn transport_wire(transport: Transport) -> &'static str {
    match transport {
        Transport::Http2 => "http2",
        // effective_transport tidak pernah menghasilkan Auto; Quic adalah
        // default konkret bila winner belum ada.
        Transport::Quic | Transport::Auto => "quic",
    }
}

/// DNS dari settings; bila kedua field kosong pakai pasangan default
/// 1.1.1.1 + 1.0.0.1 (PRD §6.3).
pub fn dns_list(settings: &Settings) -> Vec<String> {
    let mut dns = Vec::new();
    for field in [&settings.dns_v4, &settings.dns_v6] {
        let value = field.trim();
        if !value.is_empty() {
            dns.push(value.to_string());
        }
    }
    if dns.is_empty() {
        dns = vec!["1.1.1.1".to_string(), "1.0.0.1".to_string()];
    }
    dns
}

/// Request start_tun sebagai satu baris JSON (tanpa newline penutup).
pub fn build_start_request(params: &StartTunParams) -> String {
    serde_json::json!({
        "cmd": "start_tun",
        "core_path": params.core_path,
        "config_path": params.config_path,
        "transport": params.transport,
        "sni": params.sni,
        "connect_port": params.connect_port,
        "endpoint": params.endpoint,
        "dns": params.dns,
    })
    .to_string()
}

pub fn build_stop_request() -> String {
    serde_json::json!({"cmd": "stop_tun"}).to_string()
}

pub fn build_status_request() -> String {
    serde_json::json!({"cmd": "status"}).to_string()
}

/// State helper sesuai kontrak protokol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperState {
    Disconnected,
    Starting,
    Connected,
    Stopping,
    Error,
    CleanupFailed,
    Unknown(String),
}

pub fn parse_helper_state(raw: &str) -> HelperState {
    match raw.trim() {
        "disconnected" => HelperState::Disconnected,
        "starting" => HelperState::Starting,
        "connected" => HelperState::Connected,
        "stopping" => HelperState::Stopping,
        "error" => HelperState::Error,
        "cleanup_failed" => HelperState::CleanupFailed,
        other => HelperState::Unknown(other.to_string()),
    }
}

/// Response helper: {"ok":true,"state":"connected","stage":"...","message":"..."}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HelperResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub message: String,
    /// Versi helper terpasang (F27); kosong dari helper lama.
    #[serde(default)]
    pub version: String,
}

impl HelperResponse {
    pub fn helper_state(&self) -> HelperState {
        parse_helper_state(&self.state)
    }

    /// Stage untuk ditampilkan; kosong berarti stage "helper" generik.
    pub fn stage_or_helper(&self) -> &str {
        if self.stage.trim().is_empty() {
            "helper"
        } else {
            self.stage.trim()
        }
    }
}

/// Hasil pemetaan response helper ke transisi GUI. Murni: GUI yang
/// menerapkannya lewat state machine `usque_logic::transition`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperOutcome {
    /// → Connected{mode: Tun}
    Connected { stage: String, message: String },
    /// Tetap Connecting (atau tetap Connected saat polling): helper
    /// masih bekerja (starting/stopping).
    InProgress { stage: String, message: String },
    /// Helper melaporkan TUN tidak aktif dan tidak ada error.
    Disconnected { stage: String, message: String },
    /// → Error{stage, detail}; detail adalah pesan helper apa adanya.
    Error { stage: String, detail: String },
    /// → CleanupFailed{detail}
    CleanupFailed { detail: String },
}

/// Petakan response helper ke hasil transisi GUI (murni, teruji).
pub fn map_helper_state(resp: &HelperResponse) -> HelperOutcome {
    let stage = resp.stage_or_helper().to_string();
    let message = resp.message.clone();
    match resp.helper_state() {
        HelperState::CleanupFailed => HelperOutcome::CleanupFailed {
            detail: if message.trim().is_empty() {
                "cleanup route/DNS gagal".to_string()
            } else {
                message
            },
        },
        HelperState::Error => HelperOutcome::Error {
            stage,
            detail: if message.trim().is_empty() {
                "helper melaporkan error tanpa pesan".to_string()
            } else {
                message
            },
        },
        HelperState::Connected => {
            if resp.ok {
                HelperOutcome::Connected { stage, message }
            } else {
                HelperOutcome::Error {
                    stage,
                    detail: if message.trim().is_empty() {
                        "helper melaporkan connected tetapi ok=false".to_string()
                    } else {
                        message
                    },
                }
            }
        }
        HelperState::Starting | HelperState::Stopping => {
            HelperOutcome::InProgress { stage, message }
        }
        HelperState::Disconnected => {
            if resp.ok {
                HelperOutcome::Disconnected { stage, message }
            } else {
                HelperOutcome::Error {
                    stage,
                    detail: if message.trim().is_empty() {
                        "helper berhenti sebelum TUN terhubung".to_string()
                    } else {
                        message
                    },
                }
            }
        }
        HelperState::Unknown(raw) => HelperOutcome::Error {
            stage: "helper".to_string(),
            detail: format!("state helper tidak dikenal: '{raw}'"),
        },
    }
}

/// Error sisi klien (bukan response error dari helper).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperError {
    /// Socket tidak ada / koneksi ditolak: helper belum terinstall
    /// atau belum berjalan.
    Missing,
    /// I/O lain (termasuk timeout baca).
    Io(String),
    /// Response bukan JSON yang valid / kosong.
    Protocol(String),
}

impl HelperError {
    pub fn stage(&self) -> &'static str {
        "helper"
    }

    /// Pesan siap tampil ke pengguna; Missing memakai petunjuk install,
    /// bukan error mentah OS.
    pub fn user_message(&self) -> String {
        match self {
            HelperError::Missing => HELPER_MISSING_MESSAGE.to_string(),
            HelperError::Io(detail) => format!("Komunikasi dengan helper TUN gagal: {detail}"),
            HelperError::Protocol(detail) => {
                format!("Response helper TUN tidak valid: {detail}")
            }
        }
    }

    pub fn is_missing(&self) -> bool {
        matches!(self, HelperError::Missing)
    }
}

impl std::fmt::Display for HelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

impl std::error::Error for HelperError {}

/// Parse satu baris response helper (murni).
pub fn parse_helper_response(line: &str) -> Result<HelperResponse, HelperError> {
    let line = line.trim();
    if line.is_empty() {
        return Err(HelperError::Protocol("response kosong".to_string()));
    }
    serde_json::from_str::<HelperResponse>(line)
        .map_err(|e| HelperError::Protocol(format!("JSON rusak: {e}")))
}

fn map_connect_error(e: &std::io::Error) -> HelperError {
    match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            HelperError::Missing
        }
        _ => HelperError::Io(e.to_string()),
    }
}

/// Tukar satu request/response pada stream yang sudah terhubung.
/// Dipisah agar bisa diuji dengan `UnixStream::pair`.
pub fn exchange(
    stream: &mut UnixStream,
    request_line: &str,
    read_timeout: Duration,
) -> Result<HelperResponse, HelperError> {
    stream
        .set_read_timeout(Some(read_timeout))
        .map_err(|e| HelperError::Io(e.to_string()))?;
    stream
        .set_write_timeout(Some(SHORT_TIMEOUT))
        .map_err(|e| HelperError::Io(e.to_string()))?;
    stream
        .write_all(request_line.as_bytes())
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.flush())
        .map_err(|e| HelperError::Io(e.to_string()))?;
    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|e| HelperError::Io(e.to_string()))?,
    );
    let mut line = String::new();
    let read = reader.read_line(&mut line).map_err(|e| {
        if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut {
            HelperError::Io(format!(
                "helper tidak membalas dalam {} detik",
                read_timeout.as_secs()
            ))
        } else {
            HelperError::Io(e.to_string())
        }
    })?;
    if read == 0 {
        return Err(HelperError::Protocol(
            "helper menutup koneksi tanpa response".to_string(),
        ));
    }
    parse_helper_response(&line)
}

/// Klien helper: satu koneksi UnixStream per perintah.
pub struct HelperClient {
    socket_path: PathBuf,
}

impl HelperClient {
    pub fn new(socket_path: PathBuf) -> Self {
        HelperClient { socket_path }
    }

    pub fn from_env() -> Self {
        HelperClient::new(default_socket_path())
    }

    fn request(
        &self,
        request_line: &str,
        read_timeout: Duration,
    ) -> Result<HelperResponse, HelperError> {
        let mut stream =
            UnixStream::connect(&self.socket_path).map_err(|e| map_connect_error(&e))?;
        exchange(&mut stream, request_line, read_timeout)
    }

    pub fn start_tun(&self, params: &StartTunParams) -> Result<HelperResponse, HelperError> {
        self.request(&build_start_request(params), START_TIMEOUT)
    }

    pub fn stop_tun(&self) -> Result<HelperResponse, HelperError> {
        self.request(&build_stop_request(), STOP_TIMEOUT)
    }

    pub fn status(&self) -> Result<HelperResponse, HelperError> {
        self.request(&build_status_request(), SHORT_TIMEOUT)
    }
}

/// CLI `--status`: cetak status TUN helper. Kode keluar 0 bila helper
/// menjawab, 1 bila tidak terjangkau.
pub fn cli_status(client: &HelperClient) -> (String, i32) {
    match client.status() {
        Ok(r) => (
            format!("TUN: {} (stage {}) — {}", r.state, r.stage, r.message),
            0,
        ),
        Err(e) => (format!("status gagal: {}", e.user_message()), 1),
    }
}

/// CLI `--stop`: stop_tun lewat helper lalu konfirmasi disconnected
/// via polling status. Kode keluar: 0 cleanup bersih, 2 cleanup_failed,
/// 1 helper tidak terjangkau / gagal lain. Hanya untuk TUN helper:
/// mode Proxy berhenti saat proses GUI ditutup (tidak ada daemon proxy).
pub fn cli_stop(client: &HelperClient) -> (String, i32) {
    let first = match client.stop_tun() {
        Ok(r) => r,
        Err(e) => return (format!("stop gagal: {}", e.user_message()), 1),
    };
    if first.helper_state() == HelperState::Disconnected {
        return ("TUN dimatikan, route/DNS dipulihkan".into(), 0);
    }
    if first.helper_state() == HelperState::CleanupFailed {
        return (format!("cleanup gagal: {}", first.message), 2);
    }
    // Helper masih stopping/starting: polling sampai tuntas (30 detik).
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(500));
        match client.status() {
            Ok(r) => match r.helper_state() {
                HelperState::Disconnected => {
                    return ("TUN dimatikan, route/DNS dipulihkan".into(), 0)
                }
                HelperState::CleanupFailed => return (format!("cleanup gagal: {}", r.message), 2),
                HelperState::Error => {
                    return (
                        format!("stop berakhir error [{}]: {}", r.stage, r.message),
                        1,
                    )
                }
                _ => continue,
            },
            Err(e) => return (format!("stop gagal: {}", e.user_message()), 1),
        }
    }
    (
        "stop tidak tuntas dalam 30 detik; periksa status helper".into(),
        1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use usque_logic::Winner;

    fn resp(json: &str) -> HelperResponse {
        parse_helper_response(json).expect("response harus terparse")
    }

    /// Helper palsu di socket temp: menjawab satu baris JSON per koneksi
    /// dari daftar skrip, urut. Untuk tes CLI --stop/--status.
    fn fake_helper(responses: Vec<&'static str>) -> (HelperClient, std::thread::JoinHandle<()>) {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!(
            "usque-cli-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("helper.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let handle = std::thread::spawn(move || {
            for resp in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(b"\n");
                let _ = stream.flush();
            }
        });
        (HelperClient::new(path), handle)
    }

    #[test]
    fn cli_status_reports_connected() {
        let (client, h) = fake_helper(vec![
            r#"{"ok":true,"state":"connected","stage":"apply","message":"TUN aktif"}"#,
        ]);
        let (text, code) = cli_status(&client);
        assert_eq!(code, 0);
        assert!(text.contains("connected"), "{text}");
        h.join().unwrap();
    }

    #[test]
    fn cli_status_unreachable_helper_exit_1() {
        let client = HelperClient::new(PathBuf::from("/tidak/ada/helper.sock"));
        let (_text, code) = cli_status(&client);
        assert_eq!(code, 1);
    }

    #[test]
    fn cli_stop_clean_exit_0() {
        let (client, h) = fake_helper(vec![
            r#"{"ok":true,"state":"disconnected","stage":"cleanup","message":"TUN dimatikan"}"#,
        ]);
        let (text, code) = cli_stop(&client);
        assert_eq!(code, 0, "{text}");
        h.join().unwrap();
    }

    #[test]
    fn cli_stop_waits_for_disconnected() {
        let (client, h) = fake_helper(vec![
            r#"{"ok":true,"state":"stopping","stage":"cleanup","message":"membersihkan"}"#,
            r#"{"ok":true,"state":"disconnected","stage":"disconnected","message":"bersih"}"#,
        ]);
        let (_text, code) = cli_stop(&client);
        assert_eq!(code, 0);
        h.join().unwrap();
    }

    #[test]
    fn cli_stop_cleanup_failed_exit_2() {
        let (client, h) = fake_helper(vec![
            r#"{"ok":false,"state":"cleanup_failed","stage":"cleanup","message":"route sisa"}"#,
        ]);
        let (text, code) = cli_stop(&client);
        assert_eq!(code, 2, "{text}");
        h.join().unwrap();
    }

    #[test]
    fn parses_connected_response() {
        let r =
            resp(r#"{"ok":true,"state":"connected","stage":"connected","message":"TUN aktif"}"#);
        assert!(r.ok);
        assert_eq!(r.helper_state(), HelperState::Connected);
        assert_eq!(r.stage, "connected");
        assert_eq!(r.message, "TUN aktif");
    }

    #[test]
    fn parses_error_response_with_stage() {
        let r = resp(
            r#"{"ok":false,"state":"error","stage":"conflict","message":"Interface TUN lain (tun7) sedang aktif"}"#,
        );
        assert!(!r.ok);
        assert_eq!(r.helper_state(), HelperState::Error);
        assert_eq!(r.stage, "conflict");
    }

    #[test]
    fn parses_cleanup_failed_response() {
        let r = resp(
            r#"{"ok":false,"state":"cleanup_failed","stage":"cleanup","message":"route default tidak bisa dipulihkan"}"#,
        );
        assert_eq!(r.helper_state(), HelperState::CleanupFailed);
    }

    #[test]
    fn broken_json_is_protocol_error() {
        assert!(matches!(
            parse_helper_response("{bukan json"),
            Err(HelperError::Protocol(_))
        ));
        assert!(matches!(
            parse_helper_response(""),
            Err(HelperError::Protocol(_))
        ));
        assert!(matches!(
            parse_helper_response("   "),
            Err(HelperError::Protocol(_))
        ));
    }

    #[test]
    fn missing_fields_default_safely() {
        let r = resp(r#"{"state":"starting"}"#);
        assert!(!r.ok);
        assert_eq!(r.stage_or_helper(), "helper");
        assert_eq!(r.message, "");
    }

    #[test]
    fn map_connected_to_connected() {
        let r = resp(r#"{"ok":true,"state":"connected","stage":"connected","message":"aktif"}"#);
        assert_eq!(
            map_helper_state(&r),
            HelperOutcome::Connected {
                stage: "connected".into(),
                message: "aktif".into()
            }
        );
    }

    #[test]
    fn map_error_keeps_stage_and_message_verbatim() {
        let msg = "Interface TUN lain (tun7) sedang aktif; matikan dulu lalu coba lagi";
        let r = resp(&format!(
            r#"{{"ok":false,"state":"error","stage":"conflict","message":"{msg}"}}"#
        ));
        assert_eq!(
            map_helper_state(&r),
            HelperOutcome::Error {
                stage: "conflict".into(),
                detail: msg.into()
            }
        );
    }

    #[test]
    fn map_cleanup_failed() {
        let r = resp(
            r#"{"ok":false,"state":"cleanup_failed","stage":"cleanup","message":"DNS per-link tersisa"}"#,
        );
        assert_eq!(
            map_helper_state(&r),
            HelperOutcome::CleanupFailed {
                detail: "DNS per-link tersisa".into()
            }
        );
    }

    #[test]
    fn map_starting_stays_in_progress() {
        let r =
            resp(r#"{"ok":true,"state":"starting","stage":"apply","message":"memasang route"}"#);
        assert_eq!(
            map_helper_state(&r),
            HelperOutcome::InProgress {
                stage: "apply".into(),
                message: "memasang route".into()
            }
        );
        let r = resp(r#"{"ok":true,"state":"stopping","stage":"cleanup","message":""}"#);
        assert!(matches!(
            map_helper_state(&r),
            HelperOutcome::InProgress { .. }
        ));
    }

    #[test]
    fn map_disconnected_ok_vs_not_ok() {
        let r = resp(r#"{"ok":true,"state":"disconnected","stage":"idle","message":""}"#);
        assert!(matches!(
            map_helper_state(&r),
            HelperOutcome::Disconnected { .. }
        ));
        let r = resp(r#"{"ok":false,"state":"disconnected","stage":"core","message":"core mati"}"#);
        assert_eq!(
            map_helper_state(&r),
            HelperOutcome::Error {
                stage: "core".into(),
                detail: "core mati".into()
            }
        );
    }

    #[test]
    fn map_unknown_state_is_helper_error() {
        let r = resp(r#"{"ok":true,"state":"melayang","stage":"","message":""}"#);
        match map_helper_state(&r) {
            HelperOutcome::Error { stage, detail } => {
                assert_eq!(stage, "helper");
                assert!(detail.contains("melayang"));
            }
            other => panic!("diharapkan Error, dapat {other:?}"),
        }
    }

    #[test]
    fn start_request_carries_winner_http2_sni_and_port() {
        let settings = Settings {
            transport: Transport::Auto,
            winner: Some(Winner {
                transport: Transport::Http2,
                connect_port: 8443,
                endpoint: "162.159.198.2".into(),
                sni: "io.ruangguru.com".into(),
            }),
            ..Settings::default()
        };
        let params = StartTunParams::from_settings(
            &settings,
            PathBuf::from("/opt/usque/usque"),
            PathBuf::from("/home/u/.config/usque-gui/config.json"),
        );
        let line = build_start_request(&params);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["cmd"], "start_tun");
        assert_eq!(v["core_path"], "/opt/usque/usque");
        assert_eq!(v["config_path"], "/home/u/.config/usque-gui/config.json");
        assert_eq!(v["transport"], "http2");
        assert_eq!(v["sni"], "io.ruangguru.com");
        assert_eq!(v["connect_port"], 8443);
        assert_eq!(v["endpoint"], "162.159.198.2");
        assert_eq!(v["dns"][0], "1.1.1.1");
    }

    #[test]
    fn start_request_empty_sni_still_sent_as_empty_string() {
        let settings = Settings {
            transport: Transport::Quic,
            sni_bug: String::new(),
            ..Settings::default()
        };
        let params = StartTunParams::from_settings(
            &settings,
            PathBuf::from("usque"),
            PathBuf::from("config.json"),
        );
        let v: serde_json::Value = serde_json::from_str(&build_start_request(&params)).unwrap();
        assert_eq!(v["transport"], "quic");
        assert_eq!(v["sni"], "");
        assert_eq!(v["connect_port"], 443);
    }

    #[test]
    fn dns_defaults_to_cloudflare_pair_when_settings_empty() {
        let settings = Settings {
            dns_v4: String::new(),
            dns_v6: String::new(),
            ..Settings::default()
        };
        assert_eq!(dns_list(&settings), vec!["1.1.1.1", "1.0.0.1"]);
        let settings = Settings {
            dns_v4: "9.9.9.9".into(),
            dns_v6: String::new(),
            ..Settings::default()
        };
        assert_eq!(dns_list(&settings), vec!["9.9.9.9"]);
    }

    #[test]
    fn stop_and_status_requests_are_exact() {
        assert_eq!(build_stop_request(), r#"{"cmd":"stop_tun"}"#);
        assert_eq!(build_status_request(), r#"{"cmd":"status"}"#);
    }

    #[test]
    fn socket_path_env_override_and_default() {
        assert_eq!(
            socket_path_from(Some("/tmp/h.sock")),
            PathBuf::from("/tmp/h.sock")
        );
        assert_eq!(
            socket_path_from(None),
            PathBuf::from("/run/usque-gui/helper.sock")
        );
        assert_eq!(
            socket_path_from(Some("  ")),
            PathBuf::from("/run/usque-gui/helper.sock")
        );
    }

    #[test]
    fn missing_socket_maps_to_helper_missing() {
        let client = HelperClient::new(PathBuf::from(
            "/tmp/usque-gui-tidak-ada-dir-xyz/helper.sock",
        ));
        let err = client.status().expect_err("harus gagal");
        assert_eq!(err, HelperError::Missing);
        assert!(err.user_message().contains("install-helper-dev.sh"));
        assert!(err.user_message().contains("mode Proxy"));
    }

    #[test]
    fn refused_socket_maps_to_helper_missing() {
        use std::os::unix::net::UnixListener;
        let path = std::env::temp_dir().join(format!(
            "usque-gui-helper-refused-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind socket uji");
        drop(listener); // file socket tertinggal, tidak ada yang listen
        let client = HelperClient::new(path.clone());
        let err = client.stop_tun().expect_err("harus gagal");
        let _ = std::fs::remove_file(&path);
        assert_eq!(err, HelperError::Missing);
    }

    #[test]
    fn round_trip_over_unix_stream_pair() {
        let (mut client_side, mut server_side) = UnixStream::pair().expect("pair");
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_side.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(v["cmd"], "start_tun");
            assert_eq!(v["transport"], "http2");
            assert_eq!(v["sni"], "io.ruangguru.com");
            server_side
                .write_all(
                    b"{\"ok\":true,\"state\":\"connected\",\"stage\":\"connected\",\"message\":\"TUN aktif\"}\n",
                )
                .unwrap();
            server_side.flush().unwrap();
        });
        let params = StartTunParams {
            core_path: "usque".into(),
            config_path: "config.json".into(),
            transport: "http2".into(),
            sni: "io.ruangguru.com".into(),
            connect_port: 443,
            endpoint: "162.159.198.2".into(),
            dns: vec!["1.1.1.1".into(), "1.0.0.1".into()],
        };
        let resp = exchange(
            &mut client_side,
            &build_start_request(&params),
            Duration::from_secs(5),
        )
        .expect("round-trip harus berhasil");
        server.join().unwrap();
        assert!(matches!(
            map_helper_state(&resp),
            HelperOutcome::Connected { .. }
        ));
    }

    #[test]
    fn round_trip_broken_response_is_protocol_error() {
        let (mut client_side, mut server_side) = UnixStream::pair().expect("pair");
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_side.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            server_side.write_all(b"bukan json\n").unwrap();
            server_side.flush().unwrap();
        });
        let err = exchange(
            &mut client_side,
            &build_status_request(),
            Duration::from_secs(5),
        )
        .expect_err("harus gagal parse");
        server.join().unwrap();
        assert!(matches!(err, HelperError::Protocol(_)));
    }
}
