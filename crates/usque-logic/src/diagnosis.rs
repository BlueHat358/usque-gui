//! Perencana diagnosa otomatis (F17). Urutan percobaan meniru diagnosa
//! manual M0 yang terbukti: jalur default dulu, lalu SNI kandidat dengan
//! HTTP/2 lebih dulu (karena UDP luar sering terfilter), port alternatif
//! setelahnya.

use crate::settings::{Transport, Winner};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// Konkret: Quic atau Http2.
    pub transport: Transport,
    pub connect_port: u16,
    pub endpoint: String,
    /// Kosong = SNI default.
    pub sni: String,
}

impl Attempt {
    pub fn label_id(&self) -> String {
        let t = match self.transport {
            Transport::Quic => "QUIC",
            Transport::Http2 => "HTTP/2",
            Transport::Auto => "Auto",
        };
        let sni = if self.sni.is_empty() {
            "default"
        } else {
            &self.sni
        };
        format!("{t} port {} SNI {sni}", self.connect_port)
    }

    pub fn to_winner(&self) -> Winner {
        Winner {
            transport: self.transport,
            connect_port: self.connect_port,
            endpoint: self.endpoint.clone(),
            sni: self.sni.clone(),
        }
    }
}

pub fn plan_attempts(endpoint: &str, sni_candidates: &[String]) -> Vec<Attempt> {
    plan_attempts_for(endpoint, sni_candidates, false)
}

/// SNI kandidat tambahan untuk profil Zero Trust: endpoint ZT
/// memilih key berdasarkan SNI cloudflareaccess.com (core connect
/// ke https://cloudflareaccess.com), jadi diagnosa profil ZT
/// mencobanya juga selain SNI profil + default.
pub const ZERO_TRUST_SNI: &str = "cloudflareaccess.com";

pub fn plan_attempts_for(
    endpoint: &str,
    sni_candidates: &[String],
    zero_trust: bool,
) -> Vec<Attempt> {
    let mut candidates: Vec<String> = sni_candidates.to_vec();
    if zero_trust
        && !candidates
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case(ZERO_TRUST_SNI))
    {
        candidates.push(ZERO_TRUST_SNI.to_string());
    }
    let sni_candidates: &[String] = &candidates;
    let mut plan = vec![
        Attempt {
            transport: Transport::Quic,
            connect_port: 443,
            endpoint: endpoint.to_string(),
            sni: String::new(),
        },
        Attempt {
            transport: Transport::Http2,
            connect_port: 443,
            endpoint: endpoint.to_string(),
            sni: String::new(),
        },
    ];
    for sni in sni_candidates.iter().filter(|s| !s.trim().is_empty()) {
        for (transport, port) in [
            (Transport::Http2, 443),
            (Transport::Http2, 8443),
            (Transport::Quic, 443),
            (Transport::Quic, 4443),
        ] {
            plan.push(Attempt {
                transport,
                connect_port: port,
                endpoint: endpoint.to_string(),
                sni: sni.trim().to_string(),
            });
        }
    }
    plan
}

/// Winner adalah percobaan pertama yang lulus; percobaan sesudahnya tidak
/// relevan (diagnosa berhenti di kemenangan pertama).
pub fn pick_winner(results: &[(Attempt, bool)]) -> Option<Winner> {
    results
        .iter()
        .find(|(_, ok)| *ok)
        .map(|(a, _)| a.to_winner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_starts_with_defaults_then_sni_http2_first() {
        let plan = plan_attempts("162.159.198.2", &["io.ruangguru.com".to_string()]);
        assert_eq!(plan.len(), 6);
        assert_eq!(plan[0].transport, Transport::Quic);
        assert_eq!(plan[0].sni, "");
        assert_eq!(plan[1].transport, Transport::Http2);
        // Jalur yang terbukti di M0 harus muncul sebelum QUIC+SNI.
        assert_eq!(plan[2].transport, Transport::Http2);
        assert_eq!(plan[2].sni, "io.ruangguru.com");
        assert_eq!(plan[2].connect_port, 443);
        assert_eq!(plan[4].transport, Transport::Quic);
        assert_eq!(plan[5].connect_port, 4443);
    }

    #[test]
    fn plan_without_candidates_is_defaults_only() {
        let plan = plan_attempts("162.159.198.2", &[]);
        assert_eq!(plan.len(), 2);
    }

    #[test]
    fn plan_zero_trust_adds_cloudflareaccess_sni() {
        let plan = plan_attempts_for("162.159.198.2", &["vn-oc.ruangguru.com".into()], true);
        assert!(
            plan.iter().any(|a| a.sni == ZERO_TRUST_SNI),
            "kandidat SNI ZT harus ada: {plan:?}"
        );
        // SNI profil tetap dicoba sebelum SNI ZT.
        let bug = plan
            .iter()
            .position(|a| a.sni == "vn-oc.ruangguru.com")
            .unwrap();
        let zt = plan.iter().position(|a| a.sni == ZERO_TRUST_SNI).unwrap();
        assert!(bug < zt);
        // Tanpa duplikat bila SNI profil sudah cloudflareaccess.com.
        let plan2 = plan_attempts_for("162.159.198.2", &["cloudflareaccess.com".into()], true);
        assert_eq!(
            plan2.iter().filter(|a| a.sni == ZERO_TRUST_SNI).count(),
            4,
            "satu kandidat = 4 percobaan, tanpa duplikat"
        );
        // Profil personal tidak menambah kandidat ZT.
        let plan3 = plan_attempts_for("162.159.198.2", &[], false);
        assert_eq!(plan3.len(), 2);
    }

    #[test]
    fn winner_is_first_success() {
        let plan = plan_attempts("162.159.198.2", &["io.ruangguru.com".to_string()]);
        let results: Vec<(Attempt, bool)> = plan
            .iter()
            .enumerate()
            .map(|(i, a)| (a.clone(), i == 2))
            .collect();
        let w = pick_winner(&results).unwrap();
        assert_eq!(w.transport, Transport::Http2);
        assert_eq!(w.sni, "io.ruangguru.com");
    }

    #[test]
    fn no_success_no_winner() {
        let plan = plan_attempts("162.159.198.2", &[]);
        let results: Vec<(Attempt, bool)> = plan.into_iter().map(|a| (a, false)).collect();
        assert!(pick_winner(&results).is_none());
    }
}
