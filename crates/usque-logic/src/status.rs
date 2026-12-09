//! Parsing status JSON per baris dari core (patch 0001-status-json).
//! Baris log biasa diabaikan; GUI tidak menebak status dari teks bebas.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Connected,
    Disconnected,
    Error,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StatusEvent {
    pub event: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub iface: Option<String>,
    #[serde(default)]
    pub ipv4: Option<String>,
    #[serde(default)]
    pub ipv6: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub sni: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

impl StatusEvent {
    pub fn kind(&self) -> StatusKind {
        match self.event.as_str() {
            "connected" => StatusKind::Connected,
            "disconnected" => StatusKind::Disconnected,
            "error" => StatusKind::Error,
            _ => StatusKind::Unknown,
        }
    }
}

/// Parse satu baris stdout core. `None` bila baris itu bukan status JSON.
pub fn parse_status_line(line: &str) -> Option<StatusEvent> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_connected_event() {
        let line = r#"{"event":"connected","mode":"socks","ipv4":"172.16.0.2","endpoint":"162.159.198.2:443","transport":"http2","sni":"io.ruangguru.com"}"#;
        let ev = parse_status_line(line).expect("harus terparse");
        assert_eq!(ev.kind(), StatusKind::Connected);
        assert_eq!(ev.transport.as_deref(), Some("http2"));
        assert_eq!(ev.sni.as_deref(), Some("io.ruangguru.com"));
    }

    #[test]
    fn parses_error_event_with_code() {
        let line = r#"{"event":"error","code":"connect_failed","message":"timeout"}"#;
        let ev = parse_status_line(line).unwrap();
        assert_eq!(ev.kind(), StatusKind::Error);
        assert_eq!(ev.code.as_deref(), Some("connect_failed"));
    }

    #[test]
    fn ignores_plain_log_lines() {
        assert!(parse_status_line("2026/12/09 Connected to MASQUE server").is_none());
        assert!(parse_status_line("").is_none());
        assert!(parse_status_line("{bukan json").is_none());
    }

    #[test]
    fn unknown_event_is_unknown_not_panic() {
        let ev = parse_status_line(r#"{"event":"sesuatu"}"#).unwrap();
        assert_eq!(ev.kind(), StatusKind::Unknown);
    }
}
