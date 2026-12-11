//! Endpoint Zero Trust dari config core (model George usque-app,
//! crates/usque-core/src/registration.rs): enroll ZT memberi peer
//! endpoint di rentang 162.159.197.0/24 (IPv6 2606:4700:102::/48)
//! dan SNI khusus `zt-masque.cloudflareclient.com`. Core H2
//! men-dial `endpoint_h2_v4` dari config (default personal
//! 162.159.198.2) — untuk akun ZT nilai itu salah dan mendarat di
//! node tenant personal ("unknown certificate", bukti lapangan
//! 11 Desember 2026). Fungsi di sini murni atas teks JSON config.

use std::net::{Ipv4Addr, Ipv6Addr};

/// SNI khusus endpoint Zero Trust (ZERO_TRUST_SNI George).
pub const ZERO_TRUST_SNI: &str = "zt-masque.cloudflareclient.com";

/// IPv4 endpoint ZT berada di 162.159.197.0/24.
pub fn is_zt_endpoint_v4(ip: Ipv4Addr) -> bool {
    ip.octets()[..3] == [162, 159, 197]
}

/// IPv6 endpoint ZT berada di 2606:4700:102::/48.
pub fn is_zt_endpoint_v6(ip: Ipv6Addr) -> bool {
    ip.segments()[..3] == [0x2606, 0x4700, 0x0102]
}

fn config_value(config_json: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(config_json).map_err(|e| format!("config akun tidak terbaca: {e}"))
}

/// Endpoint IPv4 Zero Trust dari config akun (`endpoint_v4` hasil
/// enroll peers). Error jelas bila tidak ada / bukan IP valid /
/// bukan rentang ZT (config lama sebelum enroll ZT).
pub fn zt_endpoint_v4_from_config(config_json: &str) -> Result<String, String> {
    let value = config_value(config_json)?;
    let raw = value
        .get("endpoint_v4")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if raw.is_empty() {
        return Err(
            "endpoint Zero Trust tidak ditemukan di config akun (endpoint_v4 kosong). \
             Tekan \"Perbarui enrollment\" pada akun ini lalu coba lagi."
                .to_string(),
        );
    }
    let ip: Ipv4Addr = raw.parse().map_err(|_| {
        format!(
            "endpoint_v4 config akun bukan IPv4 valid: {raw}. \
             Tekan \"Perbarui enrollment\" pada akun ini lalu coba lagi."
        )
    })?;
    if !is_zt_endpoint_v4(ip) {
        return Err(format!(
            "endpoint_v4 config akun {ip} bukan endpoint Zero Trust \
             (162.159.197.x) — config ini kemungkinan belum hasil enroll \
             Zero Trust. Tekan \"Perbarui enrollment\" pada akun ini lalu coba lagi."
        ));
    }
    Ok(ip.to_string())
}

/// Tulis `endpoint_h2_v4` (dan `endpoint_h2_v6` bila v6 ZT valid)
/// ke config akun ZT agar core HTTP/2 men-dial node Zero Trust,
/// bukan endpoint personal 162.159.198.2. Field lain utuh.
/// Mengembalikan teks JSON baru; pemanggil menulisnya 0600 hanya
/// bila berubah.
pub fn apply_zt_h2_endpoints(config_json: &str) -> Result<String, String> {
    let endpoint_v4 = zt_endpoint_v4_from_config(config_json)?;
    let mut value = config_value(config_json)?;
    let obj = value
        .as_object_mut()
        .ok_or_else(|| "config akun bukan objek JSON".to_string())?;
    obj.insert(
        "endpoint_h2_v4".to_string(),
        serde_json::Value::String(endpoint_v4),
    );
    if let Some(v6_raw) = obj
        .get("endpoint_v6")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
    {
        if let Ok(ip6) = v6_raw.parse::<Ipv6Addr>() {
            if is_zt_endpoint_v6(ip6) {
                obj.insert(
                    "endpoint_h2_v6".to_string(),
                    serde_json::Value::String(ip6.to_string()),
                );
            }
        }
    }
    serde_json::to_string_pretty(&value)
        .map_err(|e| format!("gagal menyusun ulang config akun: {e}"))
}

/// Urutan SNI percobaan connect Zero Trust (murni): SNI yang
/// terbukti (winner) lebih dulu, lalu SNI bug profil, lalu SNI
/// khusus ZT. Bukti lapangan 11 Desember 2026: George mobile
/// connect ZT dengan akun + transport H2 + bug host SNI yang sama
/// — penentunya endpoint 197.x, bukan SNI. Jadi kombinasi pertama
/// adalah endpoint ZT + SNI bug (kuota aplikasi berpeluang
/// terkonversi), fallback-nya SNI zt-masque. Dedupe
/// case-insensitive; SNI profil kosong tidak ikut.
pub fn zt_attempt_snis(profile_sni: &str, winner_sni: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |sni: &str| {
        let sni = sni.trim();
        if !sni.is_empty() && !out.iter().any(|s| s.eq_ignore_ascii_case(sni)) {
            out.push(sni.to_string());
        }
    };
    if let Some(w) = winner_sni {
        push(w);
    }
    push(profile_sni);
    push(ZERO_TRUST_SNI);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZT_CONFIG: &str = r#"{
        "private_key": "dummy-private-key",
        "endpoint_v4": "162.159.197.3",
        "endpoint_v6": "2606:4700:102::3",
        "endpoint_h2_v4": "162.159.198.2",
        "endpoint_h2_v6": "",
        "endpoint_pub_key": "dummy-pub",
        "id": "t.123",
        "access_token": "dummy-token",
        "ipv4": "172.16.0.2",
        "ipv6": "2606:4700:110::2"
    }"#;

    #[test]
    fn zt_endpoint_from_config_197() {
        assert_eq!(
            zt_endpoint_v4_from_config(ZT_CONFIG).unwrap(),
            "162.159.197.3"
        );
    }

    #[test]
    fn zt_endpoint_rejects_personal_and_missing() {
        let personal = ZT_CONFIG.replace("162.159.197.3", "162.159.198.2");
        let err = zt_endpoint_v4_from_config(&personal).unwrap_err();
        assert!(err.contains("bukan endpoint Zero Trust"), "{err}");
        let missing = ZT_CONFIG.replace("\"endpoint_v4\": \"162.159.197.3\",", "");
        let err = zt_endpoint_v4_from_config(&missing).unwrap_err();
        assert!(err.contains("tidak ditemukan"), "{err}");
        let invalid = ZT_CONFIG.replace("162.159.197.3", "bukan-ip");
        assert!(zt_endpoint_v4_from_config(&invalid).is_err());
        assert!(zt_endpoint_v4_from_config("bukan json").is_err());
    }

    #[test]
    fn apply_zt_h2_endpoints_writes_197_and_keeps_fields() {
        let out = apply_zt_h2_endpoints(ZT_CONFIG).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["endpoint_h2_v4"], "162.159.197.3");
        assert_eq!(v["endpoint_h2_v6"], "2606:4700:102::3");
        // Field rahasia/identitas tidak berubah.
        assert_eq!(v["private_key"], "dummy-private-key");
        assert_eq!(v["access_token"], "dummy-token");
        assert_eq!(v["endpoint_pub_key"], "dummy-pub");
        // Config personal ditolak (tidak menulis endpoint salah).
        let personal = ZT_CONFIG.replace("162.159.197.3", "162.159.198.2");
        assert!(apply_zt_h2_endpoints(&personal).is_err());
    }

    #[test]
    fn zt_attempt_order() {
        // Tanpa winner: SNI bug dulu (kombinasi terbukti George
        // mobile di endpoint 197.x), SNI ZT fallback.
        assert_eq!(
            zt_attempt_snis("vn-oc.ruangguru.com", None),
            vec![
                "vn-oc.ruangguru.com".to_string(),
                "zt-masque.cloudflareclient.com".to_string()
            ]
        );
        // Winner ZT terbukti: ZT dulu, bug cadangan.
        assert_eq!(
            zt_attempt_snis("vn-oc.ruangguru.com", Some(ZERO_TRUST_SNI)),
            vec![
                "zt-masque.cloudflareclient.com".to_string(),
                "vn-oc.ruangguru.com".to_string()
            ]
        );
        // Winner bug: tanpa duplikat.
        assert_eq!(
            zt_attempt_snis("vn-oc.ruangguru.com", Some("vn-oc.ruangguru.com")),
            vec![
                "vn-oc.ruangguru.com".to_string(),
                "zt-masque.cloudflareclient.com".to_string()
            ]
        );
        // SNI profil kosong: hanya SNI ZT.
        assert_eq!(zt_attempt_snis("", None), vec![ZERO_TRUST_SNI.to_string()]);
    }

    #[test]
    fn zt_prefix_checks() {
        assert!(is_zt_endpoint_v4("162.159.197.255".parse().unwrap()));
        assert!(!is_zt_endpoint_v4("162.159.198.2".parse().unwrap()));
        assert!(is_zt_endpoint_v6("2606:4700:102::1".parse().unwrap()));
        assert!(!is_zt_endpoint_v6("2606:4700:103::1".parse().unwrap()));
    }
}
