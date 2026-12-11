//! Klasifikasi kegagalan pemasangan license key WARP+ (temuan m4).
//!
//! Error mentah dari API Cloudflare ("Too many connected devices")
//! membingungkan: koneksi gratis tetap jalan, tetapi pesan mentahnya
//! terbaca seperti kegagalan total. Modul ini mengubah error mentah
//! menjadi pemberitahuan yang jelas; error mentah tetap dicatat di
//! log level Debug oleh pemanggil.

/// Jenis kegagalan lisensi yang dikenali dari pesan API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LicenseFailureKind {
    /// Batas perangkat akun WARP+ tercapai.
    TooManyDevices,
    /// Kunci tidak valid / tidak dikenal.
    InvalidKey,
    /// Kegagalan lain yang belum dikenali polanya.
    Other,
}

/// Pemberitahuan lisensi siap tampil (judul + penjelasan + saran).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseNotice {
    pub kind: LicenseFailureKind,
    pub title: &'static str,
    pub body: &'static str,
}

/// Klasifikasikan pesan error mentah `account set` menjadi jenis
/// kegagalan. Pencocokan tidak peka huruf besar/kecil.
pub fn classify_license_failure(raw: &str) -> LicenseFailureKind {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("too many connected devices") || lower.contains("too many devices") {
        LicenseFailureKind::TooManyDevices
    } else if lower.contains("invalid")
        || lower.contains("not found")
        || lower.contains("unknown license")
        || lower.contains("license key is not valid")
    {
        LicenseFailureKind::InvalidKey
    } else {
        LicenseFailureKind::Other
    }
}

/// Pemberitahuan pengguna untuk satu jenis kegagalan. Selalu
/// menyatakan akun gratis aktif dan koneksi tetap jalan, karena
/// kegagalan lisensi tidak pernah menggagalkan register gratis.
pub fn license_notice(kind: LicenseFailureKind) -> LicenseNotice {
    match kind {
        LicenseFailureKind::TooManyDevices => LicenseNotice {
            kind,
            title: "Lisensi WARP+ ditolak: batas perangkat tercapai",
            body: "Cloudflare menolak license key karena akun WARP+ sudah mencapai batas \
                   perangkat terhubung. Akun gratis aktif dan koneksi tetap jalan. \
                   Untuk memakai WARP+, hapus perangkat lama dari akun WARP+ kamu, \
                   lalu pasang lisensinya lagi; atau lanjut dengan akun gratis.",
        },
        LicenseFailureKind::InvalidKey => LicenseNotice {
            kind,
            title: "Lisensi WARP+ ditolak: kunci tidak valid",
            body: "Cloudflare tidak mengenali license key itu. Akun gratis aktif dan \
                   koneksi tetap jalan. Periksa kembali kunci dari aplikasi 1.1.1.1 \
                   (format xxxxxxxx-xxxxxxxx-xxxxxxxx), atau lanjut dengan akun gratis.",
        },
        LicenseFailureKind::Other => LicenseNotice {
            kind,
            title: "Lisensi WARP+ gagal dipasang",
            body: "Pemasangan license key gagal. Akun gratis aktif dan koneksi tetap \
                   jalan. Detail error mentah ada di log Diagnostik (level Debug); \
                   coba lagi nanti atau lanjut dengan akun gratis.",
        },
    }
}

/// Kunci dedupe pemberitahuan dalam satu sesi: kegagalan yang sama
/// (jenis + pesan mentah ternormalisasi) hanya ditampilkan sekali
/// sampai pengguna menutupnya; kegagalan berikutnya yang identik
/// tidak memunculkan pemberitahuan lagi.
pub fn license_failure_key(raw: &str) -> String {
    let normalized: String = raw
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect::<String>()
        .to_ascii_lowercase();
    let collapsed = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{:?}:{collapsed}", classify_license_failure(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_many_devices_recognized_from_field_message() {
        let raw = "2026/12/11 08:31:46 WIB Failed to set licence key: API errors: \
                   Too many connected devices.";
        assert_eq!(
            classify_license_failure(raw),
            LicenseFailureKind::TooManyDevices
        );
    }

    #[test]
    fn invalid_key_recognized() {
        assert_eq!(
            classify_license_failure("API errors: license key is not valid"),
            LicenseFailureKind::InvalidKey
        );
    }

    #[test]
    fn unknown_error_is_other() {
        assert_eq!(
            classify_license_failure("connection reset by peer"),
            LicenseFailureKind::Other
        );
    }

    #[test]
    fn notices_state_free_account_keeps_working() {
        for kind in [
            LicenseFailureKind::TooManyDevices,
            LicenseFailureKind::InvalidKey,
            LicenseFailureKind::Other,
        ] {
            let n = license_notice(kind);
            assert!(n.body.contains("Akun gratis aktif"), "{}", n.title);
            assert!(n.body.contains("koneksi tetap jalan"), "{}", n.title);
            assert!(!n.title.contains("API errors"), "judul tidak boleh raw");
        }
    }

    #[test]
    fn failure_key_ignores_timestamps() {
        let a = license_failure_key(
            "2026/12/11 08:31:46 Failed to set licence key: Too many connected devices.",
        );
        let b = license_failure_key(
            "2026/12/11 09:02:10 Failed to set licence key: Too many connected devices.",
        );
        assert_eq!(a, b);
        let c = license_failure_key("license key is not valid");
        assert_ne!(a, c);
    }
}
