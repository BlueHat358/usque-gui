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
fn is_key_mismatch(detail: &str) -> bool {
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
            "Enrollment Zero Trust belum lengkap atau kedaluwarsa: device key belum \
             terdaftar di akun tim. Buka Akun & Profil lalu tekan \"Perbarui enrollment\" \
             pada akun ini, kemudian Hubungkan lagi."
                .to_string()
        }
        ConnectErrorKind::Transient | ConnectErrorKind::Other => detail.to_string(),
    }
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
}
