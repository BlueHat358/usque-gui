//! State machine eksplisit PRD §6.2. Semua transisi hanya lewat
//! [`transition`]; `match` atas state tidak memakai wildcard.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Proxy,
    Tun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Register,
    Connect,
    Trace,
    Cleanup,
    /// Kegagalan sisi helper TUN (M2): helper tidak ada, protokol
    /// rusak, atau helper melaporkan error saat start/polling.
    Helper,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Disconnected,
    Connecting { mode: Mode },
    Connected { mode: Mode, since_unix: u64 },
    Disconnecting,
    Error { stage: Stage, detail: String },
    CleanupFailed { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connect(Mode),
    CoreConnected {
        since_unix: u64,
    },
    CoreError(String),
    /// Proses core benar-benar keluar (bukan error transien tunnel).
    CoreDied(String),
    /// Error dari helper TUN; detail membawa stage helper (mis.
    /// "[conflict] …") bila ada. Kegagalan cleanup saat disconnect
    /// tetap lewat CleanupErr, bukan event ini.
    HelperError(String),
    TraceFailed(String),
    Disconnect,
    CoreStopped,
    CleanupOk,
    CleanupErr(String),
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionError {
    pub from: String,
    pub event: String,
}

impl std::fmt::Display for TransitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transisi tidak valid: {} + {}", self.from, self.event)
    }
}

impl std::error::Error for TransitionError {}

fn invalid(state: &State, event: &Event) -> TransitionError {
    TransitionError {
        from: format!("{state:?}"),
        event: format!("{event:?}"),
    }
}

/// Satu-satunya jalan mengubah state. Transisi yang tidak masuk akal
/// (mis. Connected langsung Connect lagi) ditolak, bukan ditebak.
pub fn transition(state: &State, event: &Event) -> Result<State, TransitionError> {
    match state {
        State::Disconnected => match event {
            Event::Connect(mode) => Ok(State::Connecting { mode: *mode }),
            Event::Reset => Ok(State::Disconnected),
            _ => Err(invalid(state, event)),
        },
        State::Connecting { mode } => match event {
            Event::CoreConnected { since_unix } => Ok(State::Connected {
                mode: *mode,
                since_unix: *since_unix,
            }),
            // Error tunnel saat Connecting bersifat transien: core
            // me-retry sendiri (mis. pinning x509 sesaat lalu
            // Connected). Tetap Connecting; kegagalan final datang
            // dari CoreDied (proses keluar) atau TraceFailed
            // (verifikasi kehabisan retry).
            Event::CoreError(_) => Ok(State::Connecting { mode: *mode }),
            Event::CoreDied(detail) => Ok(State::Error {
                stage: Stage::Connect,
                detail: detail.clone(),
            }),
            Event::TraceFailed(detail) => Ok(State::Error {
                stage: Stage::Trace,
                detail: detail.clone(),
            }),
            Event::HelperError(detail) => Ok(State::Error {
                stage: Stage::Helper,
                detail: detail.clone(),
            }),
            Event::Disconnect => Ok(State::Disconnecting),
            _ => Err(invalid(state, event)),
        },
        State::Connected { .. } => match event {
            Event::Disconnect => Ok(State::Disconnecting),
            Event::TraceFailed(detail) => Ok(State::Error {
                stage: Stage::Trace,
                detail: detail.clone(),
            }),
            Event::CoreError(detail) => Ok(State::Error {
                stage: Stage::Connect,
                detail: detail.clone(),
            }),
            Event::CoreDied(detail) => Ok(State::Error {
                stage: Stage::Connect,
                detail: detail.clone(),
            }),
            Event::HelperError(detail) => Ok(State::Error {
                stage: Stage::Helper,
                detail: detail.clone(),
            }),
            _ => Err(invalid(state, event)),
        },
        State::Disconnecting => match event {
            // Disconnect berulang saat sudah Disconnecting adalah
            // idempoten (klik ganti profil beruntun di lapangan
            // 11 Desember 2026 menghasilkan WARN transisi ditolak
            // dan stop worker ganda): tetap Disconnecting.
            Event::Disconnect => Ok(State::Disconnecting),
            Event::CoreStopped => Ok(State::Disconnected),
            Event::CleanupOk => Ok(State::Disconnected),
            Event::CleanupErr(detail) => Ok(State::CleanupFailed {
                detail: detail.clone(),
            }),
            // Helper tidak responsif di tengah disconnect (paksa
            // berhenti gagal menjangkau helper): jalan keluar
            // terminal Error, bukan stuck Disconnecting selamanya
            // (temuan lapangan 11 Desember 2026).
            Event::HelperError(detail) => Ok(State::Error {
                stage: Stage::Helper,
                detail: detail.clone(),
            }),
            _ => Err(invalid(state, event)),
        },
        State::Error { .. } => match event {
            Event::Reset => Ok(State::Disconnected),
            Event::Connect(mode) => Ok(State::Connecting { mode: *mode }),
            Event::Disconnect => Ok(State::Disconnecting),
            _ => Err(invalid(state, event)),
        },
        State::CleanupFailed { .. } => match event {
            // Cleanup gagal hanya boleh dicoba lagi, tidak boleh connect.
            Event::Disconnect => Ok(State::Disconnecting),
            Event::CleanupOk => Ok(State::Disconnected),
            _ => Err(invalid(state, event)),
        },
    }
}

impl State {
    pub fn label_id(&self) -> String {
        match self {
            State::Disconnected => "Terputus".to_string(),
            State::Connecting { mode } => format!("Menghubungkan ({})…", mode.label_id()),
            State::Connected { mode, .. } => format!("Terhubung ({})", mode.label_id()),
            State::Disconnecting => "Memutuskan…".to_string(),
            State::Error { stage, detail } => {
                format!("Gagal di tahap {}: {}", stage.label_id(), detail)
            }
            State::CleanupFailed { detail } => format!("Cleanup gagal: {detail}"),
        }
    }
}

impl Mode {
    pub fn label_id(&self) -> &'static str {
        match self {
            Mode::Proxy => "Proxy",
            Mode::Tun => "VPN (TUN)",
        }
    }
}

impl Stage {
    pub fn label_id(&self) -> &'static str {
        match self {
            Stage::Register => "register",
            Stage::Connect => "connect",
            Stage::Trace => "verifikasi WARP",
            Stage::Cleanup => "cleanup",
            Stage::Helper => "helper",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_error_during_connecting_is_transient_then_connected() {
        // Bukti lapangan: core error x509 sesaat lalu Connected
        // (retry internal core). State harus tetap Connecting lalu
        // menerima CoreConnected, bukan Error yang menolaknya.
        let s = transition(&State::Disconnected, &Event::Connect(Mode::Proxy)).unwrap();
        let s = transition(&s, &Event::CoreError("x509 pinning".into())).unwrap();
        assert_eq!(s, State::Connecting { mode: Mode::Proxy });
        let s = transition(&s, &Event::CoreConnected { since_unix: 7 }).unwrap();
        assert_eq!(
            s,
            State::Connected {
                mode: Mode::Proxy,
                since_unix: 7
            }
        );
        // Proses core keluar saat Connecting = gagal final.
        let s = transition(&State::Disconnected, &Event::Connect(Mode::Tun)).unwrap();
        let s = transition(&s, &Event::CoreDied("core berhenti".into())).unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Connect,
                ..
            }
        ));
        // Verifikasi trace kehabisan retry saat Connecting = Error.
        let s = transition(&State::Disconnected, &Event::Connect(Mode::Proxy)).unwrap();
        let s = transition(&s, &Event::TraceFailed("warp=off".into())).unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Trace,
                ..
            }
        ));
    }

    #[test]
    fn happy_path_proxy() {
        let s = transition(&State::Disconnected, &Event::Connect(Mode::Proxy)).unwrap();
        assert_eq!(s, State::Connecting { mode: Mode::Proxy });
        let s = transition(&s, &Event::CoreConnected { since_unix: 42 }).unwrap();
        assert_eq!(
            s,
            State::Connected {
                mode: Mode::Proxy,
                since_unix: 42
            }
        );
        let s = transition(&s, &Event::Disconnect).unwrap();
        assert_eq!(s, State::Disconnecting);
        let s = transition(&s, &Event::CoreStopped).unwrap();
        assert_eq!(s, State::Disconnected);
    }

    #[test]
    fn disconnect_is_idempotent_and_cancels_connecting() {
        // Bukti lapangan 11 Desember 2026: ganti profil saat
        // Disconnecting memanggil Disconnect berulang; harus
        // idempoten, bukan transisi ditolak.
        let s = transition(&State::Disconnecting, &Event::Disconnect).unwrap();
        assert_eq!(s, State::Disconnecting);
        // Disconnect saat Connecting membatalkan connect.
        let s = transition(&State::Connecting { mode: Mode::Tun }, &Event::Disconnect).unwrap();
        assert_eq!(s, State::Disconnecting);
        // Konfirmasi helper berhenti menutup Disconnecting.
        let s = transition(&s, &Event::CleanupOk).unwrap();
        assert_eq!(s, State::Disconnected);
    }

    #[test]
    fn invalid_transitions_rejected() {
        assert!(transition(&State::Disconnected, &Event::CoreStopped).is_err());
        let connected = State::Connected {
            mode: Mode::Tun,
            since_unix: 1,
        };
        assert!(transition(&connected, &Event::Connect(Mode::Proxy)).is_err());
    }

    #[test]
    fn cleanup_failed_blocks_connect() {
        let s = State::CleanupFailed {
            detail: "route tersisa".into(),
        };
        assert!(transition(&s, &Event::Connect(Mode::Tun)).is_err());
        let s = transition(&s, &Event::Disconnect).unwrap();
        assert_eq!(s, State::Disconnecting);
        let s = transition(&s, &Event::CleanupOk).unwrap();
        assert_eq!(s, State::Disconnected);
    }

    #[test]
    fn helper_error_is_error_stage_helper() {
        let connecting = State::Connecting { mode: Mode::Tun };
        let s = transition(
            &connecting,
            &Event::HelperError("helper belum terinstall".into()),
        )
        .unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Helper,
                ..
            }
        ));
        // Dari Connected (polling menemukan core mati) juga ke stage helper.
        let connected = State::Connected {
            mode: Mode::Tun,
            since_unix: 3,
        };
        let s = transition(&connected, &Event::HelperError("[core] core mati".into())).unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Helper,
                ..
            }
        ));
        // HelperError saat Disconnecting = helper tidak responsif
        // di tengah stop (paksa berhenti): jalan keluar terminal
        // Error agar tidak stuck Disconnecting (temuan m9).
        let s = transition(
            &State::Disconnecting,
            &Event::HelperError("helper tidak responsif".into()),
        )
        .unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Helper,
                ..
            }
        ));
        assert!(transition(&State::Disconnected, &Event::HelperError("x".into())).is_err());
    }

    #[test]
    fn trace_failure_is_error_stage_trace() {
        let connected = State::Connected {
            mode: Mode::Proxy,
            since_unix: 7,
        };
        let s = transition(&connected, &Event::TraceFailed("warp=off".into())).unwrap();
        assert!(matches!(
            s,
            State::Error {
                stage: Stage::Trace,
                ..
            }
        ));
    }
}
