//! Rencana uninstall bersih dari GUI (F22). Urutan langkah murni
//! agar bisa diuji: sesi aktif wajib berhenti + cleanup terverifikasi
//! SEBELUM helper dicopot, dan config hanya dihapus bila pengguna
//! memilihnya eksplisit.

use std::path::{Path, PathBuf};

/// Satu langkah uninstall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallStep {
    /// Putuskan TUN/proxy dan tunggu cleanup bersih.
    StopSession,
    /// Jalankan skrip uninstall helper (pkexec, root).
    RunUninstallScript,
    /// Hapus folder config (akun WARP tersimpan ikut hilang).
    DeleteConfigDir,
}

impl UninstallStep {
    pub fn label_id(&self) -> &'static str {
        match self {
            UninstallStep::StopSession => "Memutuskan koneksi dan membersihkan route/DNS",
            UninstallStep::RunUninstallScript => {
                "Mencopot daemon helper, unit systemd, policy + rule polkit, dan binary terpasang"
            }
            UninstallStep::DeleteConfigDir => "Menghapus config dan akun WARP tersimpan",
        }
    }
}

/// Fakta untuk menyusun rencana uninstall.
#[derive(Debug, Clone, Copy)]
pub struct UninstallFacts {
    /// Ada sesi TUN/proxy aktif atau belum bersih.
    pub session_active: bool,
    /// Skrip uninstall ditemukan di paket.
    pub script_available: bool,
    /// Pengguna mencentang "hapus juga config & akun".
    pub delete_config: bool,
}

/// Susun rencana uninstall. `None` bila skrip uninstall tidak ada:
/// GUI harus menampilkan perintah manual, bukan berpura-pura bisa.
pub fn plan_uninstall(facts: &UninstallFacts) -> Option<Vec<UninstallStep>> {
    if !facts.script_available {
        return None;
    }
    let mut steps = Vec::new();
    if facts.session_active {
        steps.push(UninstallStep::StopSession);
    }
    steps.push(UninstallStep::RunUninstallScript);
    if facts.delete_config {
        steps.push(UninstallStep::DeleteConfigDir);
    }
    Some(steps)
}

/// Semua path artefak yang dicabut uninstall (sistem + per-user +
/// state callback + cache staging), tanpa folder config itu
/// sendiri (config hanya dihapus bila pengguna mencentangnya).
/// Daftar ini dipakai GUI untuk menampilkan yang akan dicabut
/// sebelum konfirmasi dan memverifikasi sesudahnya; skrip
/// uninstall wajib mencabut path yang sama.
pub fn uninstall_removed_paths(home: &Path, config_dir: &Path, cache_dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = [
        "/usr/lib/usque-gui",
        "/usr/share/usque-gui",
        "/usr/local/bin/usque-core",
        "/usr/local/bin/usque-gui",
        "/usr/local/bin/usque-helper",
        "/usr/lib/systemd/system/usque-helper.service",
        "/usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy",
        "/etc/polkit-1/rules.d/49-usque-gui.rules",
        "/usr/share/applications/usque-gui.desktop",
        "/usr/share/applications/usque-gui-zt.desktop",
        "/usr/share/icons/hicolor/scalable/apps/usque-gui.svg",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    for sz in [256, 128, 64, 48, 32] {
        paths.push(PathBuf::from(format!(
            "/usr/share/icons/hicolor/{sz}x{sz}/apps/usque-gui.png"
        )));
    }
    // Artefak per-user yang dibuat GUI (handler callback ZT,
    // salinan entri menu mode zip, cache staging install, dan
    // file state callback di folder config).
    paths.push(home.join(".local/share/applications/usque-gui-zt.desktop"));
    paths.push(home.join(".local/share/applications/usque-gui.desktop"));
    paths.push(cache_dir.to_path_buf());
    paths.push(config_dir.join("zt-pending.json"));
    paths.push(config_dir.join("zt-token.txt"));
    paths.push(config_dir.join("gui.lock"));
    paths
}

/// Ringkasan verifikasi uninstall: pisahkan path yang ada sebelum
/// uninstall menjadi yang benar-benar terhapus dan yang masih
/// tersisa sesudahnya.
pub fn uninstall_summary(
    before: &[PathBuf],
    exists_after: &impl Fn(&Path) -> bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut removed = Vec::new();
    let mut remaining = Vec::new();
    for p in before {
        if exists_after(p) {
            remaining.push(p.clone());
        } else {
            removed.push(p.clone());
        }
    }
    (removed, remaining)
}

/// Teks konfirmasi uninstall: menyebut persis yang dihapus dan yang
/// tidak, agar keputusan pengguna berdasarkan fakta.
pub fn uninstall_confirmation_text(delete_config: bool) -> String {
    let mut text = String::from(
        "Uninstall akan menghapus dari sistem: daemon helper TUN, unit systemd \
         usque-helper, policy polkit, rule polkit tanpa-prompt, binary terpasang \
         di /usr/lib/usque-gui dan skrip/packaging di /usr/share/usque-gui (termasuk core terpasang usque-core yang dipakai \
         TUN), tautan /usr/local/bin/usque-gui, /usr/local/bin/usque-core, dan \
         /usr/local/bin/usque-helper bila ada, entri menu + ikon sistem, handler \
         callback Zero Trust sistem dan per-user \
         (~/.local/share/applications/usque-gui-zt.desktop), cache staging \
         ~/.cache/usque-gui, dan file state callback (zt-pending.json, \
         zt-token.txt, gui.lock). Koneksi yang sedang berjalan diputuskan dan \
         dibersihkan dulu. Password admin diminta sekali lewat prompt sistem.",
    );
    if delete_config {
        text.push_str(
            " Folder config ~/.config/usque-gui juga dihapus: akun WARP tersimpan, \
             profil, dan pengaturan hilang; GUI berikutnya mulai dari nol termasuk \
             wizard dan register baru.",
        );
    } else {
        text.push_str(
            " Config, akun WARP tersimpan, profil, dan pengaturan di \
             ~/.config/usque-gui TIDAK dihapus; GUI berikutnya langsung ke tampilan \
             utama tanpa wizard, dan install ulang bisa langsung memakai akun yang \
             sama. Wizard bisa dijalankan lagi kapan pun dari Pengaturan. Centang \
             hapus config bila ingin mulai benar-benar dari nol termasuk wizard.",
        );
    }
    text.push_str(" Folder paket zip dan file unduhan tidak disentuh.");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_session_stops_first() {
        let plan = plan_uninstall(&UninstallFacts {
            session_active: true,
            script_available: true,
            delete_config: false,
        })
        .unwrap();
        assert_eq!(
            plan,
            vec![
                UninstallStep::StopSession,
                UninstallStep::RunUninstallScript
            ]
        );
    }

    #[test]
    fn idle_session_skips_stop_and_config_opt_in() {
        let plan = plan_uninstall(&UninstallFacts {
            session_active: false,
            script_available: true,
            delete_config: true,
        })
        .unwrap();
        assert_eq!(
            plan,
            vec![
                UninstallStep::RunUninstallScript,
                UninstallStep::DeleteConfigDir
            ]
        );
    }

    #[test]
    fn missing_script_means_no_plan() {
        assert!(plan_uninstall(&UninstallFacts {
            session_active: false,
            script_available: false,
            delete_config: true,
        })
        .is_none());
    }

    #[test]
    fn removed_paths_cover_system_and_per_user_artifacts() {
        let paths = uninstall_removed_paths(
            Path::new("/home/u"),
            Path::new("/home/u/.config/usque-gui"),
            Path::new("/home/u/.cache/usque-gui"),
        );
        for expected in [
            "/usr/lib/usque-gui",
            "/usr/share/usque-gui",
            "/usr/local/bin/usque-core",
            "/usr/local/bin/usque-gui",
            "/usr/local/bin/usque-helper",
            "/usr/lib/systemd/system/usque-helper.service",
            "/usr/share/polkit-1/actions/id.bluehat.usque-gui.helper.policy",
            "/etc/polkit-1/rules.d/49-usque-gui.rules",
            "/usr/share/applications/usque-gui.desktop",
            "/usr/share/applications/usque-gui-zt.desktop",
            "/home/u/.local/share/applications/usque-gui-zt.desktop",
            "/home/u/.cache/usque-gui",
            "/home/u/.config/usque-gui/zt-pending.json",
            "/home/u/.config/usque-gui/zt-token.txt",
            "/home/u/.config/usque-gui/gui.lock",
        ] {
            assert!(
                paths.contains(&PathBuf::from(expected)),
                "path hilang dari daftar uninstall: {expected}"
            );
        }
        // Folder config itu sendiri bukan bagian daftar (opt-in).
        assert!(!paths.contains(&PathBuf::from("/home/u/.config/usque-gui")));
    }

    #[test]
    fn summary_splits_removed_and_remaining() {
        let before = vec![
            PathBuf::from("/usr/lib/usque-gui"),
            PathBuf::from("/home/u/.cache/usque-gui"),
        ];
        let (removed, remaining) = uninstall_summary(&before, &|p: &Path| {
            p == Path::new("/home/u/.cache/usque-gui")
        });
        assert_eq!(removed, vec![PathBuf::from("/usr/lib/usque-gui")]);
        assert_eq!(remaining, vec![PathBuf::from("/home/u/.cache/usque-gui")]);
    }

    #[test]
    fn confirmation_names_what_is_removed() {
        let keep = uninstall_confirmation_text(false);
        assert!(keep.contains("daemon helper"));
        assert!(keep.contains("core terpasang"));
        assert!(keep.contains("usque-gui-zt.desktop"));
        assert!(keep.contains(".cache/usque-gui"));
        assert!(keep.contains("TIDAK dihapus"));
        // Tanpa hapus config: wizard tidak muncul lagi, tetapi bisa
        // dijalankan lagi dari Pengaturan.
        assert!(keep.contains("tanpa wizard"));
        assert!(keep.contains("Jalankan wizard lagi") || keep.contains("dijalankan lagi"));
        let wipe = uninstall_confirmation_text(true);
        assert!(wipe.contains("akun WARP tersimpan"));
        assert!(wipe.contains("register baru"));
        assert!(wipe.contains("dari nol termasuk wizard"));
    }
}
