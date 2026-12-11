use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".to_string()))
}

pub fn cache_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("usque-gui");
        }
    }
    home_dir().join(".cache").join("usque-gui")
}

pub fn config_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("usque-gui");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config").join("usque-gui")
}

pub fn warp_config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// Store akun + profil (F25).
pub fn profiles_path() -> PathBuf {
    config_dir().join("profiles.json")
}

/// Config core milik akun: config_rel relatif terhadap config dir
/// (`config.json` akun utama migrasi, `accounts/<id>/config.json`
/// akun lain).
pub fn account_config_path(account: &usque_logic::Account) -> PathBuf {
    config_dir().join(&account.config_rel)
}

/// Backup snapshot proxy sistem (F18): nilai lama sebelum apply,
/// dipakai restore termasuk stale-restore sesudah crash.
pub fn system_proxy_backup_path() -> PathBuf {
    config_dir().join("system-proxy-backup.json")
}

/// State sesi enrollment Zero Trust yang menunggu callback (F25/m8):
/// ditulis GUI saat Dapatkan token ditekan, dibaca handler
/// `--zt-callback`. Isi {team, dibuat_pada}, mode 0600.
pub fn zt_pending_path() -> PathBuf {
    config_dir().join("zt-pending.json")
}

/// Handoff token callback: ditulis handler (atomik tmp+rename, 0600),
/// dibaca+hapus GUI yang menunggu.
pub fn zt_token_path() -> PathBuf {
    config_dir().join("zt-token.txt")
}

/// Lock GUI berjalan (PID): membedakan handler yang harus handoff
/// token vs handler yang harus membuka GUI baru.
pub fn gui_lock_path() -> PathBuf {
    config_dir().join("gui.lock")
}

/// Binary core: env USQUE_CORE, lalu sibling di samping executable GUI
/// (`usque`, `usque-core`, `usque-core-dev` untuk artifact dev), lalu
/// lokasi install baku `/usr/lib/usque-gui/usque`, terakhir `usque`
/// dari PATH.
pub fn core_binary() -> PathBuf {
    if let Ok(p) = std::env::var("USQUE_CORE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["usque", "usque-core", "usque-core-dev"] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
    }
    for installed in ["/usr/lib/usque-gui/usque", "/usr/lib/usque-gui/usque-core"] {
        let installed = PathBuf::from(installed);
        if installed.exists() {
            return installed;
        }
    }
    PathBuf::from("usque")
}
