//! Model Settings + Winner hasil diagnosa (F10, F16, F17).

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transport {
    Auto,
    Quic,
    Http2,
}

impl Transport {
    pub fn label_id(&self) -> &'static str {
        match self {
            Transport::Auto => "Otomatis (diagnosa)",
            Transport::Quic => "QUIC (HTTP/3)",
            Transport::Http2 => "HTTP/2 (TCP)",
        }
    }
}

/// Tipe proxy lokal mode Proxy (F4/F5): SOCKS5 mendukung UDP,
/// HTTP CONNECT hanya TCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyType {
    Socks5,
    /// Default sejak M2.2 (permintaan BlueHat): lebih banyak aplikasi
    /// mendukung HTTP daripada SOCKS. Settings lama dengan nilai
    /// eksplisit tetap dipertahankan; field absen terbaca HTTP.
    #[default]
    Http,
}

impl ProxyType {
    pub fn label_id(&self) -> &'static str {
        match self {
            ProxyType::Socks5 => "SOCKS5",
            ProxyType::Http => "HTTP",
        }
    }

    /// Perintah core Diniboy untuk tipe ini.
    pub fn core_command(&self) -> &'static str {
        match self {
            ProxyType::Socks5 => "socks",
            ProxyType::Http => "http-proxy",
        }
    }
}

/// Kombinasi transport/port/endpoint/SNI yang terbukti jalan (F17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Winner {
    /// Konkret: Quic atau Http2 (bukan Auto).
    pub transport: Transport,
    pub connect_port: u16,
    pub endpoint: String,
    /// Kosong = SNI default MASQUE.
    pub sni: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub transport: Transport,
    /// F16: SNI bug kuota aplikasi; kosong = default.
    pub sni_bug: String,
    pub endpoint_v4: String,
    pub connect_port: u16,
    pub bind: String,
    pub proxy_port: u16,
    /// F4/F5: HTTP (default, TCP saja) atau SOCKS5 (mendukung UDP).
    #[serde(default)]
    pub proxy_type: ProxyType,
    pub mtu: u16,
    pub dns_v4: String,
    pub dns_v6: String,
    /// F18: arahkan proxy sistem ke SOCKS lokal saat Proxy terhubung.
    #[serde(default)]
    pub system_proxy: bool,
    /// F21: wizard first-run selesai. Default false; settings lama
    /// tanpa field ini dimigrasi di GUI (registered = selesai).
    #[serde(default)]
    pub onboarding_done: bool,
    /// F21: langkah wizard terakhir (resume persisten).
    #[serde(default)]
    pub wizard_step: crate::wizard::WizardStep,
    /// F21: persetujuan Ketentuan Layanan Cloudflare diterima.
    #[serde(default)]
    pub terms_accepted: bool,
    pub winner: Option<Winner>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            // HTTP/2 adalah bawaan (keputusan M0: transport terkunci
            // HTTP/2 443 + SNI bug yang dapat diganti). Auto tanpa
            // winner diagnosa jatuh ke QUIC + SNI default, yang di
            // jaringan kuota-aplikasi tidak handshake — user baru
            // dari-nol akan gagal di langkah Tes wizard. Auto tetap
            // tersedia sebagai pilihan eksplisit sesudah diagnosa.
            transport: Transport::Http2,
            sni_bug: String::new(),
            endpoint_v4: "162.159.198.2".to_string(),
            connect_port: 443,
            bind: "127.0.0.1".to_string(),
            proxy_port: 1080,
            proxy_type: ProxyType::Http,
            mtu: 1280,
            dns_v4: "1.1.1.1".to_string(),
            dns_v6: "2606:4700:4700::1111".to_string(),
            system_proxy: false,
            onboarding_done: false,
            wizard_step: crate::wizard::WizardStep::Intro,
            terms_accepted: false,
            winner: None,
        }
    }
}

impl Settings {
    /// Reset onboarding agar wizard first-run tampil lagi dari
    /// langkah Intro: onboarding_done=false, wizard_step=Intro,
    /// terms_accepted=false. Akun, profil, dan pengaturan jaringan
    /// lain tidak disentuh — langkah Identitas wizard menawarkan
    /// akun tersimpan.
    pub fn reset_onboarding(&mut self) {
        self.onboarding_done = false;
        self.wizard_step = crate::wizard::WizardStep::Intro;
        self.terms_accepted = false;
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.proxy_port == 0 {
            return Err("port proxy tidak boleh 0".into());
        }
        if self.connect_port == 0 {
            return Err("port koneksi MASQUE tidak boleh 0".into());
        }
        if !(576..=9000).contains(&self.mtu) {
            return Err(format!("MTU {} di luar rentang 576–9000", self.mtu));
        }
        self.bind
            .parse::<IpAddr>()
            .map_err(|_| format!("alamat bind '{}' bukan IP yang valid", self.bind))?;
        if !self.sni_bug.is_empty() && !is_hostname_like(&self.sni_bug) {
            return Err(format!("SNI '{}' bukan nama host yang valid", self.sni_bug));
        }
        if self.endpoint_v4.trim().is_empty() {
            return Err("endpoint tidak boleh kosong".into());
        }
        Ok(())
    }

    /// Transport efektif: winner diagnosa menang atas pilihan Auto.
    pub fn effective_transport(&self) -> Transport {
        match self.transport {
            Transport::Auto => self
                .winner
                .as_ref()
                .map(|w| w.transport)
                .unwrap_or(Transport::Quic),
            t => t,
        }
    }

    pub fn effective_sni(&self) -> &str {
        if let Some(w) = &self.winner {
            if self.transport == Transport::Auto {
                return &w.sni;
            }
        }
        &self.sni_bug
    }

    pub fn effective_connect_port(&self) -> u16 {
        if self.transport == Transport::Auto {
            if let Some(w) = &self.winner {
                return w.connect_port;
            }
        }
        self.connect_port
    }

    pub fn effective_endpoint(&self) -> &str {
        if self.transport == Transport::Auto {
            if let Some(w) = &self.winner {
                return &w.endpoint;
            }
        }
        &self.endpoint_v4
    }

    /// Terapkan winner hasil diagnosa di wizard: winner hanya berlaku
    /// di bawah Auto, jadi transport ikut dialihkan ke Auto agar user
    /// dari-nol tidak perlu tahu aturan itu. Di UI utama winner cukup
    /// disimpan dan user memilih Auto sendiri.
    pub fn apply_diagnosis_winner(&mut self, w: Winner) {
        self.winner = Some(w);
        self.transport = Transport::Auto;
    }
}

pub fn is_hostname_like(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 || !s.contains('.') {
        return false;
    }
    s.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_onboarding_reopens_wizard_and_keeps_settings() {
        let mut s = Settings {
            onboarding_done: true,
            wizard_step: crate::wizard::WizardStep::Done,
            terms_accepted: true,
            sni_bug: "vn-oc.ruangguru.com".into(),
            endpoint_v4: "162.159.197.2".into(),
            proxy_port: 2080,
            ..Settings::default()
        };
        s.reset_onboarding();
        assert!(!s.onboarding_done);
        assert_eq!(s.wizard_step, crate::wizard::WizardStep::Intro);
        assert!(!s.terms_accepted);
        // Pengaturan jaringan lain utuh.
        assert_eq!(s.sni_bug, "vn-oc.ruangguru.com");
        assert_eq!(s.endpoint_v4, "162.159.197.2");
        assert_eq!(s.proxy_port, 2080);
        // Wizard dibutuhkan lagi walau akun sudah registered.
        assert!(crate::wizard::wizard_needed(s.onboarding_done, true, false));
    }

    #[test]
    fn default_settings_are_safe() {
        let s = Settings::default();
        assert_eq!(s.bind, "127.0.0.1");
        assert_eq!(s.proxy_port, 1080);
        // Bawaan dari-nol: HTTP/2 (bukan Auto→QUIC+SNI default).
        assert_eq!(s.transport, Transport::Http2);
        assert_eq!(s.effective_transport(), Transport::Http2);
        assert!(s.validate().is_ok());
    }

    #[test]
    fn validation_rejects_bad_values() {
        let s = Settings {
            proxy_port: 0,
            ..Settings::default()
        };
        assert!(s.validate().is_err());
        let s = Settings {
            mtu: 100,
            ..Settings::default()
        };
        assert!(s.validate().is_err());
        let s = Settings {
            bind: "bukan-ip".into(),
            ..Settings::default()
        };
        assert!(s.validate().is_err());
        let s = Settings {
            sni_bug: "ada spasi.com".into(),
            ..Settings::default()
        };
        assert!(s.validate().is_err());
    }

    #[test]
    fn winner_wins_under_auto() {
        let mut s = Settings {
            transport: Transport::Auto,
            winner: Some(Winner {
                transport: Transport::Http2,
                connect_port: 443,
                endpoint: "162.159.198.2".into(),
                sni: "io.ruangguru.com".into(),
            }),
            ..Settings::default()
        };
        assert_eq!(s.effective_transport(), Transport::Http2);
        assert_eq!(s.effective_sni(), "io.ruangguru.com");
        s.transport = Transport::Quic;
        assert_eq!(s.effective_transport(), Transport::Quic);
        assert_eq!(s.effective_sni(), "");
    }

    #[test]
    fn apply_diagnosis_winner_switches_to_auto() {
        // Bawaan dari-nol Http2: winner diagnosa harus langsung
        // berlaku sesudah diterapkan di wizard, tanpa user memilih
        // Auto manual.
        let mut s = Settings::default();
        assert_eq!(s.transport, Transport::Http2);
        s.apply_diagnosis_winner(Winner {
            transport: Transport::Http2,
            connect_port: 8443,
            endpoint: "162.159.198.2".into(),
            sni: "io.ruangguru.com".into(),
        });
        assert_eq!(s.transport, Transport::Auto);
        assert_eq!(s.effective_transport(), Transport::Http2);
        assert_eq!(s.effective_connect_port(), 8443);
        assert_eq!(s.effective_sni(), "io.ruangguru.com");
    }

    #[test]
    fn old_settings_without_system_proxy_still_parse() {
        // Settings tersimpan sebelum F18 tidak punya field system_proxy.
        let old = r#"{
            "transport": "Auto",
            "sni_bug": "",
            "endpoint_v4": "162.159.198.2",
            "connect_port": 443,
            "bind": "127.0.0.1",
            "proxy_port": 1080,
            "mtu": 1280,
            "dns_v4": "1.1.1.1",
            "dns_v6": "2606:4700:4700::1111",
            "winner": null
        }"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(!s.system_proxy);
        // Field proxy_type absen (settings lama) → default baru HTTP.
        assert_eq!(s.proxy_type, ProxyType::Http);
        assert!(s.validate().is_ok());
    }

    #[test]
    fn explicit_socks5_choice_is_preserved() {
        // Pengguna yang sudah memilih SOCKS5 secara eksplisit tidak
        // dipindah ke HTTP oleh perubahan default M2.2.
        let old = r#"{
            "transport": "Auto",
            "sni_bug": "",
            "endpoint_v4": "162.159.198.2",
            "connect_port": 443,
            "bind": "127.0.0.1",
            "proxy_port": 1080,
            "proxy_type": "socks5",
            "mtu": 1280,
            "dns_v4": "1.1.1.1",
            "dns_v6": "2606:4700:4700::1111",
            "winner": null
        }"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.proxy_type, ProxyType::Socks5);
    }

    #[test]
    fn hostname_checks() {
        assert!(is_hostname_like("io.ruangguru.com"));
        assert!(!is_hostname_like("tanpa-titik"));
        assert!(!is_hostname_like("-.com"));
        assert!(!is_hostname_like(""));
    }
}
