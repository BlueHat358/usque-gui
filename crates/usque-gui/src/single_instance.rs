//! Single-instance GUI (F27, Bug 3): membuka usque dari banyak
//! terminal sebelumnya menghasilkan banyak GUI + ikon tray yang
//! berdiri sendiri. Sekarang instance pertama memegang kunci
//! eksklusif (flock) + socket Unix di $XDG_RUNTIME_DIR (fallback
//! folder config); instance kedua mengirim perintah "show" ke
//! instance pertama (jendela tampil ke depan) lalu keluar tanpa
//! membuat tray baru. Socket basi (instance pertama mati) diambil
//! alih karena flock-nya bebas.
//!
//! Pengecualian sah:
//! - `--zt-callback` tetap jalur handler existing; bila handler
//!   memutuskan membuka GUI padahal instance lain berjalan, token
//!   diteruskan lewat socket ini, bukan GUI kedua.
//! - Restart sesudah OTA (`USQUE_INSTANCE_RESTART=1`): instance
//!   baru menunggu kunci instance lama lepas (maks 15 detik),
//!   bukan mengirim "show" lalu keluar.
//! - `--status`/`--stop`/`--help` tidak menyentuh modul ini.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// Perintah dari instance kedua ke instance utama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceCmd {
    /// Tampilkan jendela ke depan.
    Show,
    /// Token callback Zero Trust yang harus diisi instance utama.
    ZtToken { host: String, token: String },
}

/// Hasil perebutan instance.
pub enum InstanceOutcome {
    /// Proses ini instance utama; guard wajib disimpan selama GUI
    /// hidup (flock + socket). Receiver menerima perintah
    /// instance kedua.
    Primary {
        guard: InstanceGuard,
        rx: Receiver<InstanceCmd>,
    },
    /// Instance lain sudah berjalan dan sudah diberi tahu;
    /// proses ini harus keluar sekarang.
    Secondary,
}

/// Penjaga instance utama: file kunci ter-flock + path socket.
/// Drop menghapus file socket; flock lepas oleh OS saat file
/// ditutup/proses mati.
pub struct InstanceGuard {
    _lock: File,
    socket_path: PathBuf,
    wake: std::sync::Arc<std::sync::Mutex<Option<eframe::egui::Context>>>,
}

impl InstanceGuard {
    /// Pasang context egui sesudah frame pertama: perintah
    /// instance kedua membangunkan GUI tersembunyi di tray
    /// (event-driven, tanpa repaint berkala — temuan m4).
    pub fn set_wake_context(&self, ctx: eframe::egui::Context) {
        *self.wake.lock().unwrap() = Some(ctx);
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

fn instance_base_paths() -> (PathBuf, PathBuf) {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    usque_logic::instance_paths(runtime.as_deref(), &crate::paths::config_dir())
}

/// Coba ambil flock eksklusif non-blocking. Ok(true) = dapat,
/// Ok(false) = dipegang proses lain.
fn try_lock(file: &File) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Kirim satu baris perintah ke instance utama; true bila terkirim
/// dan diakui ("ok").
fn send_command(socket_path: &std::path::Path, line: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(line.as_bytes())
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.flush())
        .is_err()
    {
        return false;
    }
    let mut reader = BufReader::new(stream);
    let mut ack = String::new();
    matches!(reader.read_line(&mut ack), Ok(n) if n > 0 && ack.trim() == "ok")
}

fn command_line(cmd: &InstanceCmd) -> String {
    match cmd {
        InstanceCmd::Show => "show".to_string(),
        InstanceCmd::ZtToken { host, token } => {
            serde_json::json!({"cmd": "zt", "host": host, "token": token}).to_string()
        }
    }
}

fn parse_command_line(line: &str) -> Option<InstanceCmd> {
    let line = line.trim();
    if line == "show" {
        return Some(InstanceCmd::Show);
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("cmd").and_then(|c| c.as_str()) == Some("zt") {
        let host = v.get("host").and_then(|h| h.as_str())?.to_string();
        let token = v.get("token").and_then(|t| t.as_str())?.to_string();
        if !host.is_empty() && !token.is_empty() && token.len() <= 64 * 1024 {
            return Some(InstanceCmd::ZtToken { host, token });
        }
    }
    None
}

/// Thread penerima perintah instance kedua. Hanya membangunkan
/// GUI saat perintah benar-benar tiba (anti repaint berkala m4):
/// WakeTx meminta repaint sesudah kirim.
fn spawn_listener(
    listener: UnixListener,
    wake: std::sync::Arc<std::sync::Mutex<Option<eframe::egui::Context>>>,
) -> Receiver<InstanceCmd> {
    let (tx, rx) = channel::<InstanceCmd>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let tx = tx.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if let Some(cmd) = parse_command_line(&line) {
                        let _ = tx.send(cmd);
                        if let Some(ctx) = wake.lock().unwrap().as_ref() {
                            ctx.request_repaint();
                        }
                    }
                }
                let mut w = &stream;
                let _ = w.write_all(b"ok\n");
                let _ = w.flush();
            });
        }
    });
    rx
}

/// Rebut instance tunggal. `pending` adalah perintah yang harus
/// diteruskan bila instance lain yang menang (Show untuk start
/// biasa, ZtToken untuk handler callback yang membuka GUI).
/// `restart_wait`: mode restart OTA, tunggu kunci lepas.
pub fn acquire(pending: InstanceCmd, restart_wait: bool) -> Result<InstanceOutcome, String> {
    let (lock_path, socket_path) = instance_base_paths();
    acquire_at(&lock_path, &socket_path, pending, restart_wait)
}

fn acquire_at(
    lock_path: &std::path::Path,
    socket_path: &std::path::Path,
    pending: InstanceCmd,
    restart_wait: bool,
) -> Result<InstanceOutcome, String> {
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("buat folder instance {}: {e}", parent.display()))?;
    }
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("buka kunci instance {}: {e}", lock_path.display()))?;
    let deadline = Instant::now()
        + if restart_wait {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(3)
        };
    loop {
        let acquired = try_lock(&lock_file)
            .map_err(|e| format!("flock instance {}: {e}", lock_path.display()))?;
        let decision = usque_logic::instance_decision(acquired, false);
        match decision {
            usque_logic::InstanceDecision::Primary => {
                // Kunci di tangan: socket lama (bila ada) basi.
                let _ = std::fs::remove_file(socket_path);
                let listener = UnixListener::bind(socket_path)
                    .map_err(|e| format!("bind socket instance {}: {e}", socket_path.display()))?;
                let _ =
                    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600));
                let wake = std::sync::Arc::new(std::sync::Mutex::new(None));
                let rx = spawn_listener(listener, wake.clone());
                return Ok(InstanceOutcome::Primary {
                    guard: InstanceGuard {
                        _lock: lock_file,
                        socket_path: socket_path.to_path_buf(),
                        wake,
                    },
                    rx,
                });
            }
            _ => {
                if restart_wait {
                    // Instance lama sedang keluar (restart OTA):
                    // tunggu kuncinya lepas, jangan jadi secondary.
                    if Instant::now() >= deadline {
                        return Err(
                            "instance lama tidak keluar dalam 15 detik; restart dibatalkan"
                                .to_string(),
                        );
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                // Kunci dipegang instance lain: kirim perintah.
                // Socket mungkin belum ter-bind (instance utama baru
                // start): coba lagi sampai deadline singkat.
                if send_command(socket_path, &command_line(&pending)) {
                    return Ok(InstanceOutcome::Secondary);
                }
                if Instant::now() >= deadline {
                    // Instance utama memegang kunci tetapi socket
                    // tidak menjawab: jangan membuat GUI/tray kedua.
                    return Err(format!(
                        "Usque GUI lain sedang berjalan tetapi socket instance {} tidak menjawab; \
                         tidak membuka instance kedua",
                        socket_path.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("usque-instance-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        (
            base.clone(),
            base.join("usque-gui.instance.lock"),
            base.join("usque-gui.sock"),
        )
    }

    #[test]
    fn second_instance_shows_first_and_exits() {
        let (base, lock, sock) = temp_paths("second");
        let primary = acquire_at(&lock, &sock, InstanceCmd::Show, false).unwrap();
        let (guard, rx) = match primary {
            InstanceOutcome::Primary { guard, rx } => (guard, rx),
            InstanceOutcome::Secondary => panic!("pertama harus Primary"),
        };
        // Instance kedua: Secondary, perintah Show sampai ke utama.
        let second = acquire_at(&lock, &sock, InstanceCmd::Show, false).unwrap();
        assert!(matches!(second, InstanceOutcome::Secondary));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InstanceCmd::Show
        );
        // Token ZT diteruskan, bukan GUI kedua.
        let third = acquire_at(
            &lock,
            &sock,
            InstanceCmd::ZtToken {
                host: "tim.cloudflareaccess.com".into(),
                token: "token-uji".into(),
            },
            false,
        )
        .unwrap();
        assert!(matches!(third, InstanceOutcome::Secondary));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            InstanceCmd::ZtToken {
                host: "tim.cloudflareaccess.com".into(),
                token: "token-uji".into()
            }
        );
        drop(guard);
        // Socket basi dibersihkan guard; kunci bebas diambil alih.
        assert!(!sock.exists());
        let takeover = acquire_at(&lock, &sock, InstanceCmd::Show, false).unwrap();
        assert!(matches!(takeover, InstanceOutcome::Primary { .. }));
        drop(takeover);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn restart_wait_takes_over_after_old_exits() {
        let (base, lock, sock) = temp_paths("restart");
        let primary = acquire_at(&lock, &sock, InstanceCmd::Show, false).unwrap();
        let guard = match primary {
            InstanceOutcome::Primary { guard, .. } => guard,
            InstanceOutcome::Secondary => panic!("pertama harus Primary"),
        };
        // Instance lama keluar sesudah 300 ms; restart menunggu.
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(guard);
        });
        let restarted = acquire_at(&lock, &sock, InstanceCmd::Show, true).unwrap();
        assert!(matches!(restarted, InstanceOutcome::Primary { .. }));
        releaser.join().unwrap();
        drop(restarted);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_command_lines() {
        assert_eq!(parse_command_line("show\n"), Some(InstanceCmd::Show));
        assert_eq!(parse_command_line("sampah"), None);
        assert_eq!(
            parse_command_line(r#"{"cmd":"zt","host":"h","token":"t"}"#),
            Some(InstanceCmd::ZtToken {
                host: "h".into(),
                token: "t".into()
            })
        );
        assert_eq!(
            parse_command_line(r#"{"cmd":"zt","host":"","token":"t"}"#),
            None
        );
    }
}
