use std::path::PathBuf;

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

/// Backup snapshot proxy sistem (F18): nilai lama sebelum apply,
/// dipakai restore termasuk stale-restore sesudah crash.
pub fn system_proxy_backup_path() -> PathBuf {
    config_dir().join("system-proxy-backup.json")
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
    let installed = PathBuf::from("/usr/lib/usque-gui/usque");
    if installed.exists() {
        return installed;
    }
    PathBuf::from("usque")
}
