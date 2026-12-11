//! Builder argumen core Diniboy. Default aman: bind 127.0.0.1, status JSON
//! selalu aktif agar GUI membaca event mesin, bukan teks log.

use crate::diagnosis::Attempt;
use crate::settings::{Settings, Transport};

fn transport_args(transport: Transport, sni: &str, connect_port: u16) -> Vec<String> {
    let mut args = Vec::new();
    if transport == Transport::Http2 {
        args.push("--http2".to_string());
    }
    if !sni.is_empty() {
        args.push("--sni-address".to_string());
        args.push(sni.to_string());
    }
    if connect_port != 443 {
        args.push("--connect-port".to_string());
        args.push(connect_port.to_string());
    }
    args
}

/// Argumen proxy lokal sesuai `settings.proxy_type`: SOCKS5 memakai
/// perintah `socks`, HTTP memakai `http-proxy` (CONNECT, TCP saja).
/// Keduanya menerima flag transport/SNI/status-json yang sama.
pub fn build_proxy_args(settings: &Settings) -> Vec<String> {
    let mut args = vec![
        settings.proxy_type.core_command().to_string(),
        "-b".to_string(),
        settings.bind.clone(),
        "-p".to_string(),
        settings.proxy_port.to_string(),
        "--status-json".to_string(),
    ];
    args.extend(transport_args(
        settings.effective_transport(),
        settings.effective_sni(),
        settings.effective_connect_port(),
    ));
    if settings.mtu != 1280 {
        args.push("--mtu".to_string());
        args.push(settings.mtu.to_string());
    }
    args
}

/// Kompatibilitas: argumen SOCKS5 (diagnosa + pemanggil lama).
pub fn build_socks_args(settings: &Settings) -> Vec<String> {
    let mut s = settings.clone();
    s.proxy_type = crate::settings::ProxyType::Socks5;
    build_proxy_args(&s)
}

pub fn build_nativetun_args(settings: &Settings, iface: &str) -> Vec<String> {
    let mut args = vec![
        "nativetun".to_string(),
        "-n".to_string(),
        iface.to_string(),
        "--status-json".to_string(),
    ];
    args.extend(transport_args(
        settings.effective_transport(),
        settings.effective_sni(),
        settings.effective_connect_port(),
    ));
    if settings.mtu != 1280 {
        args.push("--mtu".to_string());
        args.push(settings.mtu.to_string());
    }
    args
}

/// Argumen socks untuk satu percobaan diagnosa pada port lokal khusus.
pub fn build_attempt_socks_args(attempt: &Attempt, local_port: u16) -> Vec<String> {
    let mut args = vec![
        "socks".to_string(),
        "-b".to_string(),
        "127.0.0.1".to_string(),
        "-p".to_string(),
        local_port.to_string(),
        "--status-json".to_string(),
    ];
    args.extend(transport_args(
        attempt.transport,
        &attempt.sni,
        attempt.connect_port,
    ));
    args
}

pub fn build_register_args() -> Vec<String> {
    vec!["register".to_string()]
}

/// Register Zero Trust dengan team token JWT (`register --jwt`).
/// Token adalah rahasia sekali pakai: pemanggil wajib me-redact
/// log-nya dan tidak menyimpannya sesudah register.
pub fn build_register_jwt_args(jwt: &str) -> Vec<String> {
    vec![
        "register".to_string(),
        "--jwt".to_string(),
        jwt.trim().to_string(),
    ]
}

/// Enroll device key MASQUE (`enroll [-n <nama>]`): mendaftarkan
/// public key device ke akun dan memperbarui config (endpoint key,
/// IP device). Wajib sesudah register Zero Trust: register --jwt
/// saja belum mendaftarkan device key, sehingga handshake MASQUE
/// ditolak server ("unknown certificate" / key pinning mismatch,
/// bukti lapangan 11 Desember 2026). Nama device memakai nama akun
/// yang disanitasi; kosong = tanpa flag -n.
pub fn build_enroll_args(device_name: &str) -> Vec<String> {
    let mut args = vec!["enroll".to_string()];
    let name = sanitize_device_name(device_name);
    if !name.is_empty() {
        args.push("-n".to_string());
        args.push(name);
    }
    args
}

/// Nama device aman untuk argv core: huruf/angka/spasi/-/_/. saja,
/// maks 64 karakter, tanpa spasi beruntun di tepi.
pub fn sanitize_device_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .take(64)
        .collect();
    cleaned.trim().to_string()
}

/// Pasang license key WARP+ ke akun yang sudah registered
/// (`account set <key>`; core menolak bila config belum ada).
/// Key adalah rahasia: pemanggil wajib me-redact log-nya.
pub fn build_account_set_args(license_key: &str) -> Vec<String> {
    vec![
        "account".to_string(),
        "set".to_string(),
        license_key.trim().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Winner;

    #[test]
    fn enroll_args_with_sanitized_device_name() {
        assert_eq!(
            build_enroll_args("zerotrust"),
            vec!["enroll", "-n", "zerotrust"]
        );
        assert_eq!(build_enroll_args(""), vec!["enroll"]);
        // Karakter berbahaya dibuang; tidak ada injeksi argv.
        assert_eq!(sanitize_device_name("a; rm -rf /"), "a rm -rf");
        assert_eq!(
            build_enroll_args("  PC BlueHat  "),
            vec!["enroll", "-n", "PC BlueHat"]
        );
    }

    #[test]
    fn socks_defaults_bind_loopback_and_status_json() {
        let args = build_socks_args(&Settings::default());
        assert_eq!(args[0], "socks");
        assert!(args.windows(2).any(|w| w == ["-b", "127.0.0.1"]));
        assert!(args.contains(&"--status-json".to_string()));
        // Bawaan dari-nol adalah HTTP/2 (keputusan M0).
        assert!(args.contains(&"--http2".to_string()));
    }

    #[test]
    fn winner_http2_sni_produces_m0_flags() {
        let s = Settings {
            transport: crate::settings::Transport::Auto,
            winner: Some(Winner {
                transport: Transport::Http2,
                connect_port: 443,
                endpoint: "162.159.198.2".into(),
                sni: "io.ruangguru.com".into(),
            }),
            ..Settings::default()
        };
        let args = build_socks_args(&s);
        assert!(args.contains(&"--http2".to_string()));
        assert!(args
            .windows(2)
            .any(|w| w == ["--sni-address", "io.ruangguru.com"]));
        assert!(!args.contains(&"--connect-port".to_string()));
    }

    #[test]
    fn nonstandard_port_and_mtu_included() {
        let s = Settings {
            transport: Transport::Http2,
            connect_port: 8443,
            mtu: 1400,
            ..Settings::default()
        };
        let args = build_nativetun_args(&s, "usque0");
        assert!(args.windows(2).any(|w| w == ["-n", "usque0"]));
        assert!(args.windows(2).any(|w| w == ["--connect-port", "8443"]));
        assert!(args.windows(2).any(|w| w == ["--mtu", "1400"]));
    }

    #[test]
    fn http_proxy_type_uses_http_proxy_command() {
        let s = Settings {
            proxy_type: crate::settings::ProxyType::Http,
            transport: Transport::Http2,
            sni_bug: "io.ruangguru.com".into(),
            ..Settings::default()
        };
        let args = build_proxy_args(&s);
        assert_eq!(args[0], "http-proxy");
        assert!(args.windows(2).any(|w| w == ["-b", "127.0.0.1"]));
        assert!(args.windows(2).any(|w| w == ["-p", "1080"]));
        assert!(args.contains(&"--status-json".to_string()));
        assert!(args.contains(&"--http2".to_string()));
        assert!(args
            .windows(2)
            .any(|w| w == ["--sni-address", "io.ruangguru.com"]));
        // build_socks_args tetap SOCKS5 apa pun tipe settings (diagnosa).
        assert_eq!(build_socks_args(&s)[0], "socks");
    }

    #[test]
    fn attempt_args_use_isolated_local_port() {
        let attempt = Attempt {
            transport: Transport::Http2,
            connect_port: 8443,
            endpoint: "162.159.198.2".into(),
            sni: "io.ruangguru.com".into(),
        };
        let args = build_attempt_socks_args(&attempt, 11081);
        assert!(args.windows(2).any(|w| w == ["-p", "11081"]));
        assert!(args.contains(&"--http2".to_string()));
    }
}
