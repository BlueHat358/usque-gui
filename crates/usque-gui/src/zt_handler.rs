//! Handler callback Zero Trust `com.cloudflare.warp://` (F25/m8).
//!
//! Alur: GUI menulis `zt-pending.json` saat tombol Dapatkan token
//! ditekan. Sesudah login SSO, browser membuka callback scheme yang
//! menjalankan `usque-gui --zt-callback <url>` (proses handler ini).
//! Bila GUI berjalan dan sesi menunggu tim yang sama, handler menulis
//! token ke `zt-token.txt` (atomik, 0600) dan GUI yang menunggu
//! mengisinya ke field JWT. Bila GUI tidak berjalan, handler menjadi
//! GUI dengan token terisi. Callback tidak valid / tanpa sesi / tim
//! lain diabaikan diam-diam.

use crate::paths;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use usque_logic::{
    desktop_entry_points_to, parse_callback, render_desktop_entry, validate_callback, ZtPending,
    MAX_CALLBACK_LEN, ZT_DESKTOP_ID, ZT_SCHEME_MIME,
};

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Pastikan folder config ada dengan mode 0700 (folder berisi token
/// sesaat + config akun).
pub fn ensure_config_dir() -> std::io::Result<PathBuf> {
    let dir = paths::config_dir();
    std::fs::create_dir_all(&dir)?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Ok(dir)
}

/// Tulis file 0600 secara atomik (tmp di folder sama + rename).
pub fn write_private_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "zt".into()),
        std::process::id()
    ));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Tulis state sesi menunggu (0600).
pub fn write_pending(team_host: &str) -> std::io::Result<()> {
    ensure_config_dir()?;
    let pending = ZtPending {
        team: team_host.to_ascii_lowercase(),
        dibuat_pada: now_unix(),
    };
    let text = serde_json::to_string(&pending).unwrap_or_default();
    write_private_atomic(&paths::zt_pending_path(), &text)
}

pub fn read_pending() -> Option<ZtPending> {
    let text = std::fs::read_to_string(paths::zt_pending_path()).ok()?;
    serde_json::from_str(&text).ok()
}

/// Hapus file state + token handoff (sesi batal/kedaluwarsa/keluar).
pub fn clear_zt_files() {
    let _ = std::fs::remove_file(paths::zt_pending_path());
    let _ = std::fs::remove_file(paths::zt_token_path());
}

/// GUI lain sedang berjalan? Lock berisi PID; PID hidup dicek lewat
/// /proc dan cmdline harus menyebut usque-gui (PID bisa didaur ulang).
pub fn gui_running() -> bool {
    let Ok(text) = std::fs::read_to_string(paths::gui_lock_path()) else {
        return false;
    };
    let Ok(pid) = text.trim().parse::<u32>() else {
        return false;
    };
    if pid == std::process::id() {
        return false;
    }
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    !cmdline.is_empty() && String::from_utf8_lossy(&cmdline).contains("usque-gui")
}

/// Tulis lock GUI berjalan (dipanggil saat GUI start).
pub fn write_gui_lock() {
    if ensure_config_dir().is_ok() {
        let _ = write_private_atomic(&paths::gui_lock_path(), &std::process::id().to_string());
    }
}

pub fn remove_gui_lock() {
    let _ = std::fs::remove_file(paths::gui_lock_path());
}

/// Hasil mode handler `--zt-callback`.
pub enum CallbackOutcome {
    /// Token diserahkan ke GUI yang menunggu (atau callback diabaikan):
    /// proses handler keluar 0.
    Handled,
    /// GUI tidak berjalan: proses ini menjadi GUI dengan token terisi.
    StartGui { host: String, token: String },
}

/// Mode handler: dipanggil dari main() untuk `--zt-callback <url>`.
pub fn handle_callback(url: &str) -> CallbackOutcome {
    // Tolak URL raksasa sebelum parsing penuh.
    if url.len() > MAX_CALLBACK_LEN {
        return CallbackOutcome::Handled;
    }
    let pending = read_pending().filter(|p| p.is_fresh(now_unix()));
    if gui_running() {
        // GUI berjalan: hanya serahkan bila sesi menunggu tim sama.
        if let Some(pending) = pending {
            if let Ok(cb) = validate_callback(url, Some(&pending.team)) {
                if write_private_atomic(&paths::zt_token_path(), &cb.token).is_ok() {
                    let _ = std::fs::remove_file(paths::zt_pending_path());
                }
            }
        }
        return CallbackOutcome::Handled;
    }
    // GUI tidak berjalan: validasi bentuk penuh (host harus
    // <label>.cloudflareaccess.com). Sesi pending segar (GUI mati di
    // tengah jalan) tetap dihormati: tim harus cocok.
    let parsed = match &pending {
        Some(p) => validate_callback(url, Some(&p.team)),
        None => parse_callback(url),
    };
    match parsed {
        Ok(cb) => CallbackOutcome::StartGui {
            host: cb.host,
            token: cb.token,
        },
        Err(_) => CallbackOutcome::Handled,
    }
}

fn applications_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("applications"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".local/share/applications"))
}

fn current_default_handler() -> Option<String> {
    let out = std::process::Command::new("xdg-mime")
        .args(["query", "default", ZT_SCHEME_MIME])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Daftarkan GUI ini sebagai handler scheme callback untuk sesi user
/// ini (best-effort). Mengembalikan baris log debug; kegagalan tidak
/// menggagalkan apa pun — panduan manual tetap tersedia. Catatan:
/// klien WARP resmi memakai scheme yang sama; menjadi handler
/// default hanya berlaku untuk sesi user ini.
pub fn ensure_scheme_handler() -> Vec<String> {
    let mut logs = Vec::new();
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            logs.push(format!("handler callback: current_exe gagal: {e}"));
            return logs;
        }
    };
    // Di dalam AppImage current_exe adalah path mount sementara
    // (/tmp/.mount*) yang hilang saat AppImage ditutup; Exec handler
    // harus menunjuk file .AppImage itu sendiri (env APPIMAGE).
    let appimage_env = std::env::var("APPIMAGE").ok();
    let exe = usque_logic::handler_exec_path(appimage_env.as_deref(), &exe);
    let exe_str = exe.to_string_lossy().into_owned();
    let Some(apps) = applications_dir() else {
        logs.push("handler callback: folder applications tidak diketahui".into());
        return logs;
    };
    let desktop_path = apps.join(ZT_DESKTOP_ID);
    let content_ok = std::fs::read_to_string(&desktop_path)
        .map(|c| desktop_entry_points_to(&c, &exe_str))
        .unwrap_or(false);
    if !content_ok {
        if let Err(e) = std::fs::create_dir_all(&apps) {
            logs.push(format!(
                "handler callback: buat folder applications gagal: {e}"
            ));
            return logs;
        }
        match std::fs::write(&desktop_path, render_desktop_entry(&exe_str)) {
            Ok(()) => logs.push(format!(
                "handler callback: {} ditulis",
                desktop_path.display()
            )),
            Err(e) => {
                logs.push(format!("handler callback: tulis .desktop gagal: {e}"));
                return logs;
            }
        }
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps)
            .output();
    }
    if current_default_handler().as_deref() != Some(ZT_DESKTOP_ID) {
        match std::process::Command::new("xdg-mime")
            .args(["default", ZT_DESKTOP_ID, ZT_SCHEME_MIME])
            .output()
        {
            Ok(out) if out.status.success() => {
                logs.push("handler callback: usque-gui-zt.desktop jadi default scheme".into());
            }
            Ok(out) => logs.push(format!(
                "handler callback: xdg-mime default gagal ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(e) => logs.push(format!("handler callback: xdg-mime tidak jalan: {e}")),
        }
    } else {
        logs.push("handler callback: sudah default untuk exe ini".into());
    }
    logs
}
