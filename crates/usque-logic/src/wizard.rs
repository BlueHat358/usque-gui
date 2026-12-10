//! Wizard first-run (F21), selaras onboarding George (usque-app):
//! Intro → Izin → Ketentuan → Identitas → Pengaturan → Tes.
//! Keputusan langkah murni di sini; GUI mengumpulkan fakta dunia
//! nyata dan bertanya ke modul ini. Gerbang Ketentuan bersifat
//! keras: resume ke langkah sesudah Ketentuan tanpa persetujuan
//! kembali ke Ketentuan.

use crate::state::Mode;
use serde::{Deserialize, Serialize};

/// Langkah wizard. Done = wizard selesai, tampilkan view utama.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WizardStep {
    #[default]
    Intro,
    Permissions,
    Terms,
    Identity,
    Settings,
    Test,
    Done,
}

/// Fase operasi Identitas (register): submitting = proses register
/// berjalan; reconciling = memeriksa hasil (config valid?);
/// ready = akun valid siap; interrupted = proses terputus (mati/
/// jaringan) sehingga hasil belum pasti; failed = gagal terkonfirmasi
/// (hasil periksa tidak valid / error eksplisit sesudah periksa).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IdentityPhase {
    #[default]
    Idle,
    Submitting,
    Reconciling,
    Ready,
    Interrupted,
    Failed,
}

/// Metode identitas yang dipilih user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IdentityMethod {
    #[default]
    Free,
    License,
    ZeroTrust,
}

/// Fakta dunia nyata yang dikumpulkan GUI untuk keputusan langkah.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WizardFacts {
    /// File config WARP ada (belum tentu valid).
    pub registered: bool,
    /// Config WARP ada DAN valid (akun tersimpan siap pakai).
    pub identity_ready: bool,
    pub mode: Mode,
    pub helper_available: bool,
    pub terms_accepted: bool,
    pub settings_valid: bool,
    pub test_passed: bool,
    pub test_skipped: bool,
}

impl WizardStep {
    pub fn order() -> [WizardStep; 6] {
        [
            WizardStep::Intro,
            WizardStep::Permissions,
            WizardStep::Terms,
            WizardStep::Identity,
            WizardStep::Settings,
            WizardStep::Test,
        ]
    }

    /// Nomor langkah 1-6 untuk indikator progres.
    pub fn number(&self) -> usize {
        match self {
            WizardStep::Intro => 1,
            WizardStep::Permissions => 2,
            WizardStep::Terms => 3,
            WizardStep::Identity => 4,
            WizardStep::Settings => 5,
            WizardStep::Test | WizardStep::Done => 6,
        }
    }

    pub fn total() -> usize {
        6
    }

    pub fn label_id(&self) -> &'static str {
        match self {
            WizardStep::Intro => "Selamat Datang",
            WizardStep::Permissions => "Izin",
            WizardStep::Terms => "Ketentuan",
            WizardStep::Identity => "Identitas",
            WizardStep::Settings => "Pengaturan",
            WizardStep::Test => "Tes Koneksi",
            WizardStep::Done => "Selesai",
        }
    }

    /// Label langkah berikutnya untuk petunjuk "Berikutnya: …".
    pub fn next_label_id(&self) -> Option<&'static str> {
        match self {
            WizardStep::Intro => Some(WizardStep::Permissions.label_id()),
            WizardStep::Permissions => Some(WizardStep::Terms.label_id()),
            WizardStep::Terms => Some(WizardStep::Identity.label_id()),
            WizardStep::Identity => Some(WizardStep::Settings.label_id()),
            WizardStep::Settings => Some(WizardStep::Test.label_id()),
            WizardStep::Test | WizardStep::Done => None,
        }
    }
}

/// Boleh lanjut dari langkah ini dengan fakta saat ini?
///
/// - Intro: selalu.
/// - Permissions: Proxy selalu (izin tidak diperlukan). TUN hanya
///   bila helper tersedia; penolakan izin tidak mengunci wizard —
///   user beralih ke Proxy dan lanjut.
/// - Terms: hanya bila checkbox persetujuan dicentang (gerbang keras).
/// - Identity: hanya bila akun valid siap (identity_ready).
/// - Settings: hanya bila settings valid.
/// - Test: tes lolos ATAU user memilih lewati tes.
/// - Done: selalu (terminal).
pub fn can_advance(step: WizardStep, facts: &WizardFacts) -> bool {
    match step {
        WizardStep::Intro => true,
        WizardStep::Permissions => match facts.mode {
            Mode::Proxy => true,
            Mode::Tun => facts.helper_available,
        },
        WizardStep::Terms => facts.terms_accepted,
        WizardStep::Identity => facts.identity_ready,
        WizardStep::Settings => facts.settings_valid,
        WizardStep::Test => facts.test_passed || facts.test_skipped,
        WizardStep::Done => true,
    }
}

/// Langkah berikutnya bila can_advance; None bila belum boleh lanjut
/// atau sudah Done.
pub fn next_step(step: WizardStep, facts: &WizardFacts) -> Option<WizardStep> {
    if !can_advance(step, facts) {
        return None;
    }
    match step {
        WizardStep::Intro => Some(WizardStep::Permissions),
        WizardStep::Permissions => Some(WizardStep::Terms),
        WizardStep::Terms => Some(WizardStep::Identity),
        WizardStep::Identity => Some(WizardStep::Settings),
        WizardStep::Settings => Some(WizardStep::Test),
        WizardStep::Test => Some(WizardStep::Done),
        WizardStep::Done => None,
    }
}

/// Langkah sebelumnya (tombol Kembali); None pada langkah pertama.
pub fn prev_step(step: WizardStep) -> Option<WizardStep> {
    match step {
        WizardStep::Intro => None,
        WizardStep::Permissions => Some(WizardStep::Intro),
        WizardStep::Terms => Some(WizardStep::Permissions),
        WizardStep::Identity => Some(WizardStep::Terms),
        WizardStep::Settings => Some(WizardStep::Identity),
        WizardStep::Test => Some(WizardStep::Settings),
        WizardStep::Done => Some(WizardStep::Test),
    }
}

/// Resume: langkah tersimpan dipulihkan, tetapi gerbang keras
/// ditegakkan ulang — langkah sesudah Ketentuan tanpa persetujuan
/// kembali ke Ketentuan; langkah sesudah Identitas tanpa akun
/// valid kembali ke Identitas; Tes tanpa settings valid kembali
/// ke Pengaturan.
pub fn resolve_resume_step(saved: WizardStep, facts: &WizardFacts) -> WizardStep {
    let beyond_terms = matches!(
        saved,
        WizardStep::Identity | WizardStep::Settings | WizardStep::Test
    );
    if beyond_terms && !facts.terms_accepted {
        return WizardStep::Terms;
    }
    let beyond_identity = matches!(saved, WizardStep::Settings | WizardStep::Test);
    if beyond_identity && !facts.identity_ready {
        return WizardStep::Identity;
    }
    if saved == WizardStep::Test && !facts.settings_valid {
        return WizardStep::Settings;
    }
    saved
}

/// Apakah wizard perlu ditampilkan saat GUI dibuka?
/// `forced` = env uji USQUE_WIZARD=1 memaksa tampil.
pub fn wizard_needed(onboarding_done: bool, registered: bool, forced: bool) -> bool {
    forced || !onboarding_done || !registered
}

/// Migrasi field onboarding_done untuk settings lama: file lama tanpa
/// field dianggap selesai bila user sudah registered (user existing
/// tidak diganggu wizard).
pub fn resolve_onboarding_done(field_present: bool, stored: bool, registered: bool) -> bool {
    if field_present {
        stored
    } else {
        registered
    }
}

/// Transisi fase Identitas.
///
/// - mulai submit → Submitting
/// - submit selesai (proses register berakhir, apa pun hasilnya)
///   → Reconciling (hasil wajib diperiksa sebelum register ulang)
/// - reconcile: config valid → Ready; tidak valid → Failed
/// - proses register hilang/terputus sebelum hasil → Interrupted
///   (tawarkan Periksa hasil dulu)
pub fn identity_phase_on_submit() -> IdentityPhase {
    IdentityPhase::Submitting
}

pub fn identity_phase_on_submit_end() -> IdentityPhase {
    IdentityPhase::Reconciling
}

pub fn identity_phase_on_reconcile(config_valid: bool) -> IdentityPhase {
    if config_valid {
        IdentityPhase::Ready
    } else {
        IdentityPhase::Failed
    }
}

pub fn identity_phase_on_interrupted() -> IdentityPhase {
    IdentityPhase::Interrupted
}

/// Fase awal Identitas dari fakta: akun valid tersimpan → Ready
/// (tombol "Lanjut dengan akun tersimpan"); selain itu Idle.
pub fn identity_initial_phase(facts: &WizardFacts) -> IdentityPhase {
    if facts.identity_ready {
        IdentityPhase::Ready
    } else {
        IdentityPhase::Idle
    }
}

/// Validasi format license key WARP+: `xxxxxxxx-xxxxxxxx-xxxxxxxx`
/// (tiga grup 8 karakter alfanumerik dipisah '-'). Kosong ditolak.
pub fn validate_license_key(key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("License key kosong.".to_string());
    }
    let groups: Vec<&str> = key.split('-').collect();
    let ok = groups.len() == 3
        && groups
            .iter()
            .all(|g| g.len() == 8 && g.chars().all(|c| c.is_ascii_alphanumeric()));
    if ok {
        Ok(())
    } else {
        Err("Format license key harus xxxxxxxx-xxxxxxxx-xxxxxxxx.".to_string())
    }
}

/// Config WARP terlihat valid? JSON objek dengan field identitas
/// non-kosong (id + access_token + private_key, nama field core
/// Diniboy). Dipakai "Periksa hasil" sesudah register terputus dan
/// deteksi akun tersimpan.
pub fn config_looks_valid(json_text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json_text) else {
        return false;
    };
    let Some(obj) = value.as_object() else {
        return false;
    };
    let non_empty = |keys: &[&str]| {
        keys.iter().any(|k| {
            obj.get(*k)
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        })
    };
    non_empty(&["id", "ID"])
        && non_empty(&["access_token", "AccessToken"])
        && non_empty(&["private_key", "PrivateKey"])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> WizardFacts {
        WizardFacts {
            registered: false,
            identity_ready: false,
            mode: Mode::Proxy,
            helper_available: false,
            terms_accepted: false,
            settings_valid: false,
            test_passed: false,
            test_skipped: false,
        }
    }

    #[test]
    fn intro_always_advances() {
        let f = facts();
        assert!(can_advance(WizardStep::Intro, &f));
        assert_eq!(
            next_step(WizardStep::Intro, &f),
            Some(WizardStep::Permissions)
        );
    }

    #[test]
    fn permissions_proxy_passes_tun_needs_helper() {
        let mut f = facts();
        assert!(can_advance(WizardStep::Permissions, &f));
        f.mode = Mode::Tun;
        assert!(!can_advance(WizardStep::Permissions, &f));
        assert_eq!(next_step(WizardStep::Permissions, &f), None);
        // Penolakan izin tidak mengunci: beralih ke Proxy -> lolos.
        f.mode = Mode::Proxy;
        assert!(can_advance(WizardStep::Permissions, &f));
        f.mode = Mode::Tun;
        f.helper_available = true;
        assert!(can_advance(WizardStep::Permissions, &f));
        assert_eq!(
            next_step(WizardStep::Permissions, &f),
            Some(WizardStep::Terms)
        );
    }

    #[test]
    fn terms_hard_gate() {
        let mut f = facts();
        assert!(!can_advance(WizardStep::Terms, &f));
        assert_eq!(next_step(WizardStep::Terms, &f), None);
        f.terms_accepted = true;
        assert!(can_advance(WizardStep::Terms, &f));
        assert_eq!(next_step(WizardStep::Terms, &f), Some(WizardStep::Identity));
    }

    #[test]
    fn identity_needs_valid_account() {
        let mut f = facts();
        f.registered = true; // file ada tetapi belum tentu valid
        assert!(!can_advance(WizardStep::Identity, &f));
        f.identity_ready = true;
        assert!(can_advance(WizardStep::Identity, &f));
        assert_eq!(
            next_step(WizardStep::Identity, &f),
            Some(WizardStep::Settings)
        );
    }

    #[test]
    fn settings_and_test_gates() {
        let mut f = facts();
        assert!(!can_advance(WizardStep::Settings, &f));
        f.settings_valid = true;
        assert!(can_advance(WizardStep::Settings, &f));
        assert!(!can_advance(WizardStep::Test, &f));
        f.test_skipped = true;
        assert!(can_advance(WizardStep::Test, &f));
        assert_eq!(next_step(WizardStep::Test, &f), Some(WizardStep::Done));
        let mut f = facts();
        f.test_passed = true;
        assert!(can_advance(WizardStep::Test, &f));
        assert!(can_advance(WizardStep::Done, &f));
        assert_eq!(next_step(WizardStep::Done, &f), None);
    }

    #[test]
    fn resume_enforces_terms_gate() {
        let f = facts(); // terms belum diterima
        assert_eq!(
            resolve_resume_step(WizardStep::Identity, &f),
            WizardStep::Terms
        );
        assert_eq!(
            resolve_resume_step(WizardStep::Settings, &f),
            WizardStep::Terms
        );
        assert_eq!(resolve_resume_step(WizardStep::Test, &f), WizardStep::Terms);
        // Langkah sebelum/sama dengan Terms tidak digeser.
        assert_eq!(
            resolve_resume_step(WizardStep::Intro, &f),
            WizardStep::Intro
        );
        assert_eq!(
            resolve_resume_step(WizardStep::Permissions, &f),
            WizardStep::Permissions
        );
        assert_eq!(
            resolve_resume_step(WizardStep::Terms, &f),
            WizardStep::Terms
        );
    }

    #[test]
    fn resume_enforces_identity_and_settings() {
        let mut f = facts();
        f.terms_accepted = true;
        assert_eq!(
            resolve_resume_step(WizardStep::Settings, &f),
            WizardStep::Identity
        );
        assert_eq!(
            resolve_resume_step(WizardStep::Test, &f),
            WizardStep::Identity
        );
        assert_eq!(
            resolve_resume_step(WizardStep::Identity, &f),
            WizardStep::Identity
        );
        f.identity_ready = true;
        assert_eq!(
            resolve_resume_step(WizardStep::Test, &f),
            WizardStep::Settings
        );
        f.settings_valid = true;
        assert_eq!(resolve_resume_step(WizardStep::Test, &f), WizardStep::Test);
        assert_eq!(resolve_resume_step(WizardStep::Done, &f), WizardStep::Done);
    }

    #[test]
    fn prev_numbers_and_next_labels() {
        assert_eq!(prev_step(WizardStep::Intro), None);
        assert_eq!(prev_step(WizardStep::Permissions), Some(WizardStep::Intro));
        assert_eq!(prev_step(WizardStep::Terms), Some(WizardStep::Permissions));
        assert_eq!(prev_step(WizardStep::Identity), Some(WizardStep::Terms));
        assert_eq!(prev_step(WizardStep::Settings), Some(WizardStep::Identity));
        assert_eq!(prev_step(WizardStep::Test), Some(WizardStep::Settings));
        assert_eq!(WizardStep::Intro.number(), 1);
        assert_eq!(WizardStep::Test.number(), 6);
        assert_eq!(WizardStep::total(), 6);
        assert_eq!(WizardStep::order().len(), 6);
        assert_eq!(WizardStep::Intro.next_label_id(), Some("Izin"));
        assert_eq!(WizardStep::Terms.next_label_id(), Some("Identitas"));
        assert_eq!(WizardStep::Test.next_label_id(), None);
    }

    #[test]
    fn identity_phases() {
        assert_eq!(identity_phase_on_submit(), IdentityPhase::Submitting);
        assert_eq!(identity_phase_on_submit_end(), IdentityPhase::Reconciling);
        assert_eq!(identity_phase_on_reconcile(true), IdentityPhase::Ready);
        assert_eq!(identity_phase_on_reconcile(false), IdentityPhase::Failed);
        assert_eq!(identity_phase_on_interrupted(), IdentityPhase::Interrupted);
        let mut f = facts();
        assert_eq!(identity_initial_phase(&f), IdentityPhase::Idle);
        f.identity_ready = true;
        assert_eq!(identity_initial_phase(&f), IdentityPhase::Ready);
    }

    #[test]
    fn license_validation() {
        assert!(validate_license_key("abcd1234-efgh5678-ijkl9012").is_ok());
        assert!(validate_license_key("  abcd1234-efgh5678-ijkl9012 ").is_ok());
        assert!(validate_license_key("").is_err());
        assert!(validate_license_key("   ").is_err());
        assert!(validate_license_key("abcd1234-efgh5678").is_err());
        assert!(validate_license_key("abcd123-efgh5678-ijkl9012").is_err());
        assert!(validate_license_key("abcd1234-efgh5678-ijkl901!").is_err());
    }

    #[test]
    fn config_validity() {
        assert!(config_looks_valid(
            r#"{"id":"x","access_token":"y","private_key":"z"}"#
        ));
        assert!(!config_looks_valid(r#"{"id":"x"}"#));
        assert!(!config_looks_valid(
            r#"{"id":"","access_token":"y","private_key":"z"}"#
        ));
        assert!(!config_looks_valid("bukan json"));
        assert!(!config_looks_valid("[]"));
    }

    #[test]
    fn onboarding_needed_and_migration() {
        assert!(wizard_needed(false, false, false));
        assert!(wizard_needed(true, false, false));
        assert!(!wizard_needed(true, true, false));
        assert!(wizard_needed(true, true, true));
        assert!(resolve_onboarding_done(false, false, true));
        assert!(!resolve_onboarding_done(false, false, false));
        assert!(resolve_onboarding_done(true, true, false));
        assert!(!resolve_onboarding_done(true, false, true));
    }
}
