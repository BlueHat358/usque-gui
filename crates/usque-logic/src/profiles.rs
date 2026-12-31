//! Akun + Profil (F25), seperti George: user bisa punya banyak akun
//! WARP (gratis / WARP+ / Zero Trust) dan banyak profil jaringan
//! (SNI bug, transport, endpoint, mode) yang menunjuk akun.
//!
//! Model murni di sini; GUI menyimpan `ProfileStore` ke
//! `profiles.json` dan config core per akun ke
//! `accounts/<id>/config.json` (akun utama hasil migrasi tetap
//! menunjuk `config.json` lama di root config dir).

use crate::settings::Settings;
use crate::watchdog::Sensitivity;
use serde::{Deserialize, Serialize};

/// Jenis akun WARP. WarpPlus = register lalu `account set <key>`;
/// ZeroTrust = register `--jwt <team token>`. License key dan JWT
/// hanya dipakai sekali saat register, tidak pernah disimpan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AccountKind {
    #[default]
    Warp,
    WarpPlus,
    ZeroTrust,
}

impl AccountKind {
    pub fn label_id(&self) -> &'static str {
        match self {
            AccountKind::Warp => "WARP gratis",
            AccountKind::WarpPlus => "WARP+",
            AccountKind::ZeroTrust => "Zero Trust",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: AccountKind,
    /// Unix seconds saat akun dibuat/diimpor.
    pub created_at: u64,
    /// Path config core relatif terhadap config dir:
    /// `config.json` (akun utama migrasi) atau
    /// `accounts/<id>/config.json`.
    pub config_rel: String,
    /// Device key sudah ter-enroll ke akun (core `enroll` sukses).
    /// Wajib true untuk Zero Trust agar handshake MASQUE diterima;
    /// register --jwt saja tidak mendaftarkan device key (temuan
    /// lapangan 11 Desember 2026). Akun personal tidak memakai
    /// flag ini. Default false: akun ZT lama (sebelum m9) terbaca
    /// belum enrolled dan ditawari "Perbarui enrollment".
    #[serde(default)]
    pub enrolled: bool,
}

impl Account {
    /// Akun Zero Trust yang device key-nya belum ter-enroll:
    /// connect akan ditolak server sampai `enroll` dijalankan.
    pub fn needs_enrollment(&self) -> bool {
        self.kind == AccountKind::ZeroTrust && !self.enrolled
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub account_id: String,
    pub settings: Settings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStore {
    pub accounts: Vec<Account>,
    pub profiles: Vec<Profile>,
    pub active_profile_id: Option<String>,
    /// F26: watchdog auto-reconnect saat koneksi macet. Pengaturan
    /// global (bukan per profil), bawaan aktif; store lama tanpa
    /// field ini terbaca aktif.
    #[serde(default = "default_auto_reconnect")]
    pub auto_reconnect: bool,
    /// Sensitivitas watchdog auto-reconnect. Bawaan Santai
    /// (ambang longgar anti false-positive, laporan lapangan
    /// 31 Desember 2026); store lama tanpa field ini terbaca
    /// Santai. Cepat = angka lama v0.1.4.
    #[serde(default)]
    pub auto_reconnect_sensitivity: Sensitivity,
    /// F27: periksa update OTA otomatis saat GUI start. Bawaan
    /// mati agar tidak ada trafik jaringan tak diminta; bila aktif
    /// hanya memeriksa + memberi tahu, tidak pernah menginstall
    /// tanpa klik user.
    #[serde(default)]
    pub check_updates_on_start: bool,
    /// Versi update yang dipilih user "Tetap di versi ini":
    /// pemeriksaan otomatis tidak menampilkannya lagi; pemeriksaan
    /// manual tetap menampilkannya.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_update_version: Option<String>,
}

fn default_auto_reconnect() -> bool {
    true
}

impl Default for ProfileStore {
    fn default() -> Self {
        ProfileStore {
            accounts: Vec::new(),
            profiles: Vec::new(),
            active_profile_id: None,
            auto_reconnect: true,
            auto_reconnect_sensitivity: Sensitivity::default(),
            check_updates_on_start: false,
            dismissed_update_version: None,
        }
    }
}

/// Rencana ganti profil: langsung berlaku saat terputus; saat sesi
/// aktif user harus mengonfirmasi pemutusan dulu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileSwitchPlan {
    ApplyNow,
    ConfirmDisconnect,
}

pub fn profile_switch_plan(session_active: bool) -> ProfileSwitchPlan {
    if session_active {
        ProfileSwitchPlan::ConfirmDisconnect
    } else {
        ProfileSwitchPlan::ApplyNow
    }
}

/// Slug aman untuk id dari nama (huruf kecil, alnum + '-').
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "item".to_string()
    } else {
        out
    }
}

/// Id unik dari slug nama; tabrakan diberi akhiran -2, -3, …
pub fn unique_id(base: &str, taken: &[String]) -> String {
    let slug = slugify(base);
    if !taken.iter().any(|t| t == &slug) {
        return slug;
    }
    for n in 2.. {
        let cand = format!("{slug}-{n}");
        if !taken.iter().any(|t| t == &cand) {
            return cand;
        }
    }
    unreachable!()
}

/// Nama wajib tidak kosong dan unik (case-insensitive) di antara
/// `existing` (id, nama); `exclude_id` mengecualikan item yang
/// sedang diganti namanya.
pub fn validate_name(
    name: &str,
    existing: &[(String, String)],
    exclude_id: Option<&str>,
) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("nama tidak boleh kosong".into());
    }
    if trimmed.chars().count() > 60 {
        return Err("nama terlalu panjang (maks 60 karakter)".into());
    }
    let lower = trimmed.to_lowercase();
    for (id, other) in existing {
        if Some(id.as_str()) == exclude_id {
            continue;
        }
        if other.trim().to_lowercase() == lower {
            return Err(format!("nama '{trimmed}' sudah dipakai"));
        }
    }
    Ok(trimmed.to_string())
}

impl ProfileStore {
    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        self.active_profile_id
            .as_deref()
            .and_then(|id| self.profile(id))
            .or_else(|| self.profiles.first())
    }

    pub fn active_account(&self) -> Option<&Account> {
        self.active_profile()
            .and_then(|p| self.account(&p.account_id))
    }

    fn account_names(&self) -> Vec<(String, String)> {
        self.accounts
            .iter()
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect()
    }

    fn profile_names(&self) -> Vec<(String, String)> {
        self.profiles
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect()
    }

    /// Tambah akun baru; config_rel standar `accounts/<id>/config.json`.
    pub fn add_account(
        &mut self,
        name: &str,
        kind: AccountKind,
        now_unix: u64,
    ) -> Result<Account, String> {
        let name = validate_name(name, &self.account_names(), None)?;
        let taken: Vec<String> = self.accounts.iter().map(|a| a.id.clone()).collect();
        let id = unique_id(&name, &taken);
        let account = Account {
            config_rel: format!("accounts/{id}/config.json"),
            id,
            name,
            kind,
            created_at: now_unix,
            enrolled: false,
        };
        self.accounts.push(account.clone());
        Ok(account)
    }

    pub fn rename_account(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = validate_name(name, &self.account_names(), Some(id))?;
        let acc = self
            .accounts
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| "akun tidak ditemukan".to_string())?;
        acc.name = name;
        Ok(())
    }

    /// Profil yang memakai akun ini (untuk pesan blokir hapus).
    pub fn profiles_using(&self, account_id: &str) -> Vec<String> {
        self.profiles
            .iter()
            .filter(|p| p.account_id == account_id)
            .map(|p| p.name.clone())
            .collect()
    }

    pub fn delete_account(&mut self, id: &str) -> Result<Account, String> {
        let users = self.profiles_using(id);
        if !users.is_empty() {
            return Err(format!(
                "akun masih dipakai profil: {}. Hapus atau alihkan profil itu dulu.",
                users.join(", ")
            ));
        }
        let pos = self
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| "akun tidak ditemukan".to_string())?;
        Ok(self.accounts.remove(pos))
    }

    pub fn add_profile(
        &mut self,
        name: &str,
        account_id: &str,
        settings: Settings,
    ) -> Result<Profile, String> {
        let name = validate_name(name, &self.profile_names(), None)?;
        if self.account(account_id).is_none() {
            return Err("akun tujuan tidak ditemukan".into());
        }
        let taken: Vec<String> = self.profiles.iter().map(|p| p.id.clone()).collect();
        let id = unique_id(&name, &taken);
        let profile = Profile {
            id,
            name,
            account_id: account_id.to_string(),
            settings,
        };
        self.profiles.push(profile.clone());
        if self.active_profile_id.is_none() {
            self.active_profile_id = Some(profile.id.clone());
        }
        Ok(profile)
    }

    pub fn duplicate_profile(&mut self, id: &str, new_name: &str) -> Result<Profile, String> {
        let src = self
            .profile(id)
            .ok_or_else(|| "profil tidak ditemukan".to_string())?
            .clone();
        self.add_profile(new_name, &src.account_id, src.settings)
    }

    pub fn rename_profile(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = validate_name(name, &self.profile_names(), Some(id))?;
        let p = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| "profil tidak ditemukan".to_string())?;
        p.name = name;
        Ok(())
    }

    /// Hapus profil. Profil terakhir tidak bisa dihapus (minimal 1
    /// profil selalu ada); menghapus profil aktif memindahkan aktif
    /// ke profil pertama yang tersisa.
    pub fn delete_profile(&mut self, id: &str) -> Result<Profile, String> {
        if self.profiles.len() <= 1 {
            return Err("profil terakhir tidak bisa dihapus; buat profil lain dulu".into());
        }
        let pos = self
            .profiles
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| "profil tidak ditemukan".to_string())?;
        let removed = self.profiles.remove(pos);
        if self.active_profile_id.as_deref() == Some(id) {
            self.active_profile_id = self.profiles.first().map(|p| p.id.clone());
        }
        Ok(removed)
    }

    pub fn set_active(&mut self, profile_id: &str) -> Result<(), String> {
        if self.profile(profile_id).is_none() {
            return Err("profil tidak ditemukan".into());
        }
        self.active_profile_id = Some(profile_id.to_string());
        Ok(())
    }

    /// Tulis settings hasil edit ke profil (editor Pengaturan).
    pub fn update_profile_settings(
        &mut self,
        profile_id: &str,
        settings: Settings,
    ) -> Result<(), String> {
        let p = self
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| "profil tidak ditemukan".to_string())?;
        p.settings = settings;
        Ok(())
    }
}

/// Migrasi dari layout lama (config.json + settings.json tunggal):
/// akun "Akun utama" menunjuk config.json existing (file tidak
/// dipindah), profil "Profil utama" membawa settings lama, dan
/// profil itu aktif. Tanpa legacy sama sekali → store kosong
/// (wizard membuat akun + profil pertama).
pub fn migrate_legacy(
    legacy_settings: Option<Settings>,
    legacy_config_exists: bool,
    now_unix: u64,
) -> ProfileStore {
    if legacy_settings.is_none() && !legacy_config_exists {
        return ProfileStore::default();
    }
    let account = Account {
        id: "akun-utama".to_string(),
        name: "Akun utama".to_string(),
        kind: AccountKind::Warp,
        enrolled: false,
        created_at: now_unix,
        config_rel: "config.json".to_string(),
    };
    let profile = Profile {
        id: "profil-utama".to_string(),
        name: "Profil utama".to_string(),
        account_id: account.id.clone(),
        settings: legacy_settings.unwrap_or_default(),
    };
    ProfileStore {
        active_profile_id: Some(profile.id.clone()),
        accounts: vec![account],
        profiles: vec![profile],
        auto_reconnect: true,
        auto_reconnect_sensitivity: Sensitivity::default(),
        check_updates_on_start: false,
        dismissed_update_version: None,
    }
}

/// Perintah console browser untuk mengambil team token dari halaman
/// sukses enrollment Zero Trust (cara resmi di README core Diniboy).
/// Ditampilkan apa adanya di GUI agar user bisa menyalinnya.
pub const ZERO_TRUST_CONSOLE_COMMAND: &str =
    "console.log(document.querySelector(\"meta[http-equiv='refresh']\").content.split(\"=\")[2])";

/// Normalisasi input nama/domain tim Zero Trust menjadi host enrollment.
///
/// Tiga bentuk diterima:
/// - nama tim polos (`namatim`) -> `namatim.cloudflareaccess.com`,
/// - host penuh (`namatim.cloudflareaccess.com`),
/// - URL penuh (`https://namatim.cloudflareaccess.com/warp`; path
///   apa pun dibuang).
///
/// Mengembalikan `None` untuk input kosong, mengandung spasi, skema
/// selain http/https, userinfo, atau label host yang rusak.
pub fn normalize_team_domain(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() || t.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if lower.contains("://") {
        return None;
    } else {
        lower.as_str()
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return None;
    }
    // Port opsional: buang bila sufiks sesudah ':' terakhir numerik.
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        Some(_) => return None,
        None => authority,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    let valid_label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if !host.split('.').all(valid_label) {
        return None;
    }
    // Nama tim polos (satu label) dilengkapi domain enrollment bawaan.
    if !host.contains('.') {
        return Some(format!("{host}.cloudflareaccess.com"));
    }
    Some(host.to_string())
}

/// Klasifikasi kegagalan register Zero Trust: token enrollment hanya
/// berumur beberapa menit, jadi kegagalan berbau kedaluwarsa/token
/// tidak valid diarahkan mengambil token baru.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZtRegisterFailure {
    /// Pesan API menunjukkan token kedaluwarsa / tidak valid / ditolak.
    TokenExpiredOrInvalid,
    /// Kegagalan lain (jaringan, server, dll).
    Other,
}

pub fn classify_zero_trust_register_failure(message: &str) -> ZtRegisterFailure {
    let m = message.to_ascii_lowercase();
    const PATTERNS: [&str; 8] = [
        "expired",
        "invalid token",
        "token invalid",
        "token is invalid",
        "jwt",
        "unauthorized",
        "401",
        "403",
    ];
    if PATTERNS.iter().any(|p| m.contains(p)) {
        ZtRegisterFailure::TokenExpiredOrInvalid
    } else {
        ZtRegisterFailure::Other
    }
}

/// Saran yang ditampilkan sesudah register Zero Trust gagal.
pub fn zero_trust_failure_advice(kind: ZtRegisterFailure) -> &'static str {
    match kind {
        ZtRegisterFailure::TokenExpiredOrInvalid => {
            "Token enrollment sudah kedaluwarsa atau tidak valid (umur token hanya beberapa menit). Ambil token baru lewat tombol Dapatkan token, lalu segera tempel dan tekan Register."
        }
        ZtRegisterFailure::Other => {
            "Register gagal. Bila token diambil beberapa menit lalu, token mungkin kedaluwarsa — ambil yang baru lewat tombol Dapatkan token lalu segera Register."
        }
    }
}

/// URL halaman enrollment Zero Trust untuk host tim yang ternormalisasi.
pub fn enrollment_url(host: &str) -> String {
    format!("https://{host}/warp")
}

/// Validasi team token Zero Trust: JWT tiga bagian base64url.
/// Pemeriksaan bentuk saja; kebenaran token dibuktikan core.
pub fn validate_jwt(token: &str) -> Result<(), String> {
    let t = token.trim();
    if t.is_empty() {
        return Err("team token (JWT) tidak boleh kosong".into());
    }
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return Err("team token bukan JWT yang valid (harus tiga bagian dipisah titik)".into());
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("team token mengandung karakter tidak valid".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_main() -> ProfileStore {
        migrate_legacy(Some(Settings::default()), true, 1_700_000_000)
    }

    #[test]
    fn migrate_legacy_keeps_config_in_place() {
        let s = store_with_main();
        assert_eq!(s.accounts.len(), 1);
        assert_eq!(s.accounts[0].config_rel, "config.json");
        assert_eq!(s.profiles.len(), 1);
        assert_eq!(s.active_profile().unwrap().name, "Profil utama");
        assert_eq!(s.active_account().unwrap().name, "Akun utama");
    }

    #[test]
    fn auto_reconnect_defaults_on_for_old_store() {
        // Store lama tanpa field auto_reconnect terbaca aktif (F26
        // bawaan aktif); pilihan mati user dipertahankan.
        let old: ProfileStore =
            serde_json::from_str(r#"{"accounts":[],"profiles":[],"active_profile_id":null}"#)
                .unwrap();
        assert!(old.auto_reconnect);
        let off: ProfileStore = serde_json::from_str(
            r#"{"accounts":[],"profiles":[],"active_profile_id":null,"auto_reconnect":false}"#,
        )
        .unwrap();
        assert!(!off.auto_reconnect);
        assert!(ProfileStore::default().auto_reconnect);
        // Sensitivitas bawaan Santai, termasuk store lama: ambang
        // agresif v0.1.4 tidak lagi jadi bawaan (31 Des 2026).
        assert_eq!(old.auto_reconnect_sensitivity, Sensitivity::Relaxed);
        assert_eq!(
            ProfileStore::default().auto_reconnect_sensitivity,
            Sensitivity::Relaxed
        );
        let fast: ProfileStore = serde_json::from_str(
            r#"{"accounts":[],"profiles":[],"active_profile_id":null,"auto_reconnect_sensitivity":"fast"}"#,
        )
        .unwrap();
        assert_eq!(fast.auto_reconnect_sensitivity, Sensitivity::Fast);
        // F27: cek update otomatis bawaan mati (tanpa trafik tak diminta).
        assert!(!old.check_updates_on_start);
        assert!(old.dismissed_update_version.is_none());
        assert!(!ProfileStore::default().check_updates_on_start);
    }

    #[test]
    fn migrate_without_legacy_is_empty() {
        let s = migrate_legacy(None, false, 0);
        assert!(s.accounts.is_empty() && s.profiles.is_empty());
        assert!(s.active_profile().is_none());
    }

    #[test]
    fn add_account_unique_names_and_ids() {
        let mut s = store_with_main();
        let a = s.add_account("Kantor", AccountKind::ZeroTrust, 5).unwrap();
        assert_eq!(a.config_rel, "accounts/kantor/config.json");
        // Nama duplikat case-insensitive ditolak.
        assert!(s.add_account("kantor", AccountKind::Warp, 6).is_err());
        assert!(s.add_account("  ", AccountKind::Warp, 6).is_err());
        // Nama sama sesudah rename akun lain bebas lagi.
        s.rename_account(&a.id, "Kantor Pusat").unwrap();
        assert!(s.add_account("Kantor", AccountKind::Warp, 7).is_ok());
    }

    #[test]
    fn delete_account_blocked_while_profile_uses_it() {
        let mut s = store_with_main();
        let err = s.delete_account("akun-utama").unwrap_err();
        assert!(err.contains("Profil utama"), "{err}");
        // Akun tanpa profil bisa dihapus.
        let a = s.add_account("Cadangan", AccountKind::Warp, 5).unwrap();
        assert!(s.delete_account(&a.id).is_ok());
    }

    #[test]
    fn profile_crud_and_active_rules() {
        let mut s = store_with_main();
        // Profil terakhir tidak bisa dihapus.
        assert!(s.delete_profile("profil-utama").is_err());
        // Profil ke akun tak dikenal ditolak.
        assert!(s
            .add_profile("X", "tidak-ada", Settings::default())
            .is_err());
        let p = s
            .add_profile("Bug Ruangguru", "akun-utama", Settings::default())
            .unwrap();
        // Duplikat menyalin akun + settings.
        let d = s.duplicate_profile(&p.id, "Bug Ruangguru 2").unwrap();
        assert_eq!(d.account_id, "akun-utama");
        s.set_active(&p.id).unwrap();
        assert_eq!(s.active_profile().unwrap().id, p.id);
        // Hapus profil aktif → aktif pindah ke yang tersisa.
        s.delete_profile(&p.id).unwrap();
        assert_eq!(s.active_profile().unwrap().id, "profil-utama");
        // Rename duplikat ditolak, rename ke nama sendiri boleh.
        assert!(s.rename_profile("profil-utama", "bug ruangguru 2").is_err());
        assert!(s.rename_profile("profil-utama", "Profil utama").is_ok());
    }

    #[test]
    fn switch_plan_depends_on_session() {
        assert_eq!(profile_switch_plan(false), ProfileSwitchPlan::ApplyNow);
        assert_eq!(
            profile_switch_plan(true),
            ProfileSwitchPlan::ConfirmDisconnect
        );
    }

    #[test]
    fn jwt_shape_validation() {
        assert!(validate_jwt("aaa.bbb.ccc").is_ok());
        assert!(validate_jwt("").is_err());
        assert!(validate_jwt("bukan-jwt").is_err());
        assert!(validate_jwt("a..c").is_err());
        assert!(validate_jwt("a b.c.d").is_err());
    }

    #[test]
    fn team_domain_normalization() {
        // Host polos diterima apa adanya (huruf kecil).
        assert_eq!(
            normalize_team_domain("namatim.cloudflareaccess.com").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("NamaTim.CloudflareAccess.com").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        // URL penuh: skema + path dibuang.
        assert_eq!(
            normalize_team_domain("https://namatim.cloudflareaccess.com/warp").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("http://namatim.cloudflareaccess.com/login/otp").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("namatim.cloudflareaccess.com/warp").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        // Spasi pinggir ditoleransi, spasi di tengah ditolak.
        assert_eq!(
            normalize_team_domain("  namatim.cloudflareaccess.com  ").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(normalize_team_domain("nama tim.cloudflareaccess.com"), None);
        // Nama tim polos dilengkapi domain enrollment bawaan.
        assert_eq!(
            normalize_team_domain("namatim").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("NamaTim").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("https://namatim/warp").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        // Kosong ditolak.
        assert_eq!(normalize_team_domain(""), None);
        assert_eq!(normalize_team_domain("   "), None);
        // Skema asing, userinfo, dan label rusak ditolak.
        assert_eq!(
            normalize_team_domain("ftp://namatim.cloudflareaccess.com"),
            None
        );
        assert_eq!(
            normalize_team_domain("https://user@namatim.cloudflareaccess.com"),
            None
        );
        assert_eq!(normalize_team_domain("-namatim.cloudflareaccess.com"), None);
        assert_eq!(normalize_team_domain("namatim..cloudflareaccess.com"), None);
        // Port numerik dibuang; port non-numerik ditolak.
        assert_eq!(
            normalize_team_domain("namatim.cloudflareaccess.com:443").as_deref(),
            Some("namatim.cloudflareaccess.com")
        );
        assert_eq!(
            normalize_team_domain("namatim.cloudflareaccess.com:abc"),
            None
        );
        // URL enrollment selalu https://<host>/warp.
        assert_eq!(
            enrollment_url("namatim.cloudflareaccess.com"),
            "https://namatim.cloudflareaccess.com/warp"
        );
    }

    #[test]
    fn zero_trust_failure_classification() {
        assert_eq!(
            classify_zero_trust_register_failure("API errors: token expired"),
            ZtRegisterFailure::TokenExpiredOrInvalid
        );
        assert_eq!(
            classify_zero_trust_register_failure("Failed to register: 401 Unauthorized"),
            ZtRegisterFailure::TokenExpiredOrInvalid
        );
        assert_eq!(
            classify_zero_trust_register_failure("invalid JWT signature"),
            ZtRegisterFailure::TokenExpiredOrInvalid
        );
        assert_eq!(
            classify_zero_trust_register_failure("connection timed out"),
            ZtRegisterFailure::Other
        );
        assert!(
            zero_trust_failure_advice(ZtRegisterFailure::TokenExpiredOrInvalid)
                .contains("Dapatkan token")
        );
        assert!(zero_trust_failure_advice(ZtRegisterFailure::Other).contains("kedaluwarsa"));
    }

    #[test]
    fn store_roundtrips_json() {
        let s = store_with_main();
        let text = serde_json::to_string(&s).unwrap();
        let back: ProfileStore = serde_json::from_str(&text).unwrap();
        assert_eq!(s, back);
    }
}
