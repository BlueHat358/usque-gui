//! Klasifikasi error connect core untuk pesan GUI yang bisa
//! ditindaklanjuti. Bukti lapangan 11 Desember 2026: akun Zero
//! Trust yang baru register --jwt tanpa enroll gagal handshake
//! berulang dengan "unknown certificate" / key pinning mismatch —
//! pesan generik "core error" tidak memberi jalan keluar.

use crate::profiles::AccountKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectErrorKind {
    /// Enrollment Zero Trust belum lengkap/kedaluwarsa: device key
    /// belum terdaftar di akun ZT. Jalan keluar: Perbarui enrollment.
    ZeroTrustEnrollment,
    /// Error tunnel transien (pinning anycast sesaat dsb): core
    /// me-retry sendiri; untuk akun personal bukan kegagalan final.
    Transient,
    /// Lainnya: tampilkan detail apa adanya.
    Other,
}

/// Pola yang menandakan device key tidak dikenal server / key
/// endpoint tidak cocok dengan config.
pub fn is_key_mismatch(detail: &str) -> bool {
    let d = detail.to_ascii_lowercase();
    d.contains("unknown certificate")
        || d.contains("different public key than what we trust")
        || d.contains("no valid chains built")
        || d.contains("certificate unknown")
}

pub fn classify_connect_error(kind: AccountKind, detail: &str) -> ConnectErrorKind {
    if is_key_mismatch(detail) {
        match kind {
            // Di akun ZT pola ini berarti enrollment device key
            // belum ada/kedaluwarsa (register --jwt saja tidak
            // mendaftarkan device key).
            AccountKind::ZeroTrust => ConnectErrorKind::ZeroTrustEnrollment,
            // Di akun personal pola yang sama terbukti transien
            // (endpoint anycast berganti key sesaat, Tes 1 M2).
            AccountKind::Warp | AccountKind::WarpPlus => ConnectErrorKind::Transient,
        }
    } else {
        ConnectErrorKind::Other
    }
}

/// Pesan GUI untuk kegagalan connect. `detail` adalah pesan core
/// yang sudah ter-redaksi.
pub fn connect_error_message(kind: AccountKind, detail: &str) -> String {
    match classify_connect_error(kind, detail) {
        ConnectErrorKind::ZeroTrustEnrollment => {
            "Endpoint Zero Trust menolak handshake: device key tidak dikenal \
             atau endpoint/SNI tidak cocok. Pastikan enrollment terbaru \
             (\"Perbarui enrollment\" di Akun & Profil); GUI mencoba endpoint \
             162.159.197.x dari config dengan SNI khusus Zero Trust."
                .to_string()
        }
        ConnectErrorKind::Transient | ConnectErrorKind::Other => detail.to_string(),
    }
}

/// Kegagalan handshake/tunnel yang membenarkan percobaan SNI
/// berikutnya pada Zero Trust: key mismatch, dial connect-ip
/// gagal, atau error TLS/handshake lain.
pub fn is_handshake_failure(detail: &str) -> bool {
    let d = detail.to_ascii_lowercase();
    is_key_mismatch(detail)
        || d.contains("failed to dial connect-ip")
        || d.contains("handshake")
        || d.contains("tls:")
}

/// Keputusan lanjut ke percobaan SNI berikutnya (murni): hanya
/// akun Zero Trust, kegagalan handshake, dan masih ada percobaan
/// tersisa pada sesi connect ini.
pub fn should_zt_next_attempt(
    kind: AccountKind,
    detail: &str,
    attempt_index: usize,
    attempts_len: usize,
) -> bool {
    kind == AccountKind::ZeroTrust
        && is_handshake_failure(detail)
        && attempt_index + 1 < attempts_len
}

/// Pesan akhir bila semua percobaan SNI Zero Trust gagal: sebut
/// endpoint ZT dan SNI yang dicoba agar laporan bisa didiagnosis.
pub fn zt_attempts_failure_message(
    endpoint: &str,
    attempted_snis: &[String],
    detail: &str,
) -> String {
    format!(
        "Zero Trust gagal terhubung lewat endpoint {endpoint} dengan SNI: {}. \
         Bila enrollment baru saja diperbarui, coba Hubungkan lagi; bila tetap \
         gagal, periksa kebijakan WARP tim (device enrollment / Gateway) di \
         dashboard Zero Trust. Detail terakhir: {detail}",
        attempted_snis.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZT_ERR: &str = "connect_failed failed to dial connect-ip over HTTP/2: \
        Connect \"https://cloudflareaccess.com\": remote error: tls: unknown certificate";
    const PIN_ERR: &str = "x509: no valid chains built: remote endpoint has a \
        different public key than what we trust in config.json";

    #[test]
    fn zt_key_mismatch_is_enrollment() {
        assert_eq!(
            classify_connect_error(AccountKind::ZeroTrust, ZT_ERR),
            ConnectErrorKind::ZeroTrustEnrollment
        );
        assert_eq!(
            classify_connect_error(AccountKind::ZeroTrust, PIN_ERR),
            ConnectErrorKind::ZeroTrustEnrollment
        );
        let msg = connect_error_message(AccountKind::ZeroTrust, ZT_ERR);
        assert!(msg.contains("Perbarui enrollment"), "{msg}");
    }

    #[test]
    fn personal_key_mismatch_is_transient() {
        assert_eq!(
            classify_connect_error(AccountKind::Warp, PIN_ERR),
            ConnectErrorKind::Transient
        );
        assert_eq!(
            classify_connect_error(AccountKind::WarpPlus, ZT_ERR),
            ConnectErrorKind::Transient
        );
        // Pesan personal tetap detail apa adanya.
        assert_eq!(connect_error_message(AccountKind::Warp, PIN_ERR), PIN_ERR);
    }

    #[test]
    fn other_errors_pass_through() {
        assert_eq!(
            classify_connect_error(AccountKind::ZeroTrust, "dial timeout"),
            ConnectErrorKind::Other
        );
        assert_eq!(
            connect_error_message(AccountKind::ZeroTrust, "dial timeout"),
            "dial timeout"
        );
    }

    #[test]
    fn zt_next_attempt_decision() {
        // ZT + mismatch + masih ada percobaan -> lanjut.
        assert!(should_zt_next_attempt(AccountKind::ZeroTrust, ZT_ERR, 0, 2));
        // Percobaan terakhir -> berhenti.
        assert!(!should_zt_next_attempt(
            AccountKind::ZeroTrust,
            ZT_ERR,
            1,
            2
        ));
        // Akun personal tidak pernah lanjut percobaan ZT.
        assert!(!should_zt_next_attempt(AccountKind::Warp, PIN_ERR, 0, 2));
        // Dial connect-ip gagal termasuk kegagalan handshake.
        assert!(should_zt_next_attempt(
            AccountKind::ZeroTrust,
            "connect_failed failed to dial connect-ip over HTTP/2: i/o timeout",
            0,
            2
        ));
        // Error non-handshake tidak memicu percobaan berikutnya.
        assert!(!should_zt_next_attempt(
            AccountKind::ZeroTrust,
            "route get gagal",
            0,
            2
        ));
    }

    #[test]
    fn zt_attempts_failure_names_endpoint_and_snis() {
        let msg = zt_attempts_failure_message(
            "162.159.197.3",
            &[
                "zt-masque.cloudflareclient.com".to_string(),
                "vn-oc.ruangguru.com".to_string(),
            ],
            ZT_ERR,
        );
        assert!(msg.contains("162.159.197.3"), "{msg}");
        assert!(msg.contains("zt-masque.cloudflareclient.com"), "{msg}");
        assert!(msg.contains("vn-oc.ruangguru.com"), "{msg}");
    }
}
