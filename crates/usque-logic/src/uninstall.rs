//! Rencana uninstall bersih dari GUI (F22). Urutan langkah murni
//! agar bisa diuji: sesi aktif wajib berhenti + cleanup terverifikasi
//! SEBELUM helper dicopot, dan config hanya dihapus bila pengguna
//! memilihnya eksplisit.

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

/// Teks konfirmasi uninstall: menyebut persis yang dihapus dan yang
/// tidak, agar keputusan pengguna berdasarkan fakta.
pub fn uninstall_confirmation_text(delete_config: bool) -> String {
    let mut text = String::from(
        "Uninstall akan menghapus dari sistem: daemon helper TUN, unit systemd \
         usque-helper, policy polkit, rule polkit tanpa-prompt, binary terpasang \
         di /usr/lib/usque-gui, dan tautan /usr/local/bin/usque-gui. Koneksi yang \
         sedang berjalan diputuskan dan dibersihkan dulu. Password admin diminta \
         sekali lewat prompt sistem.",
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
    fn confirmation_names_what_is_removed() {
        let keep = uninstall_confirmation_text(false);
        assert!(keep.contains("daemon helper"));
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
