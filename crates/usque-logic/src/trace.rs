//! Parsing `https://www.cloudflare.com/cdn-cgi/trace` (F14).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WarpStatus {
    On,
    Plus,
    Off,
    #[default]
    Unknown,
}

impl WarpStatus {
    pub fn is_warp(&self) -> bool {
        matches!(self, WarpStatus::On | WarpStatus::Plus)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TraceInfo {
    pub warp: WarpStatus,
    pub ip: Option<String>,
    pub loc: Option<String>,
    pub colo: Option<String>,
}

pub fn parse_trace(body: &str) -> TraceInfo {
    let mut info = TraceInfo::default();
    for line in body.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "warp" => {
                info.warp = match value.trim() {
                    "on" => WarpStatus::On,
                    "plus" => WarpStatus::Plus,
                    "off" => WarpStatus::Off,
                    _ => WarpStatus::Unknown,
                }
            }
            "ip" => info.ip = Some(value.trim().to_string()),
            "loc" => info.loc = Some(value.trim().to_string()),
            "colo" => info.colo = Some(value.trim().to_string()),
            _ => {}
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "fl=961f30\nh=www.cloudflare.com\nip=104.28.219.241\ncolo=SIN\nloc=ID\nwarp=on\n";

    #[test]
    fn parses_warp_on_sample_from_m0() {
        let t = parse_trace(SAMPLE);
        assert_eq!(t.warp, WarpStatus::On);
        assert!(t.warp.is_warp());
        assert_eq!(t.ip.as_deref(), Some("104.28.219.241"));
        assert_eq!(t.loc.as_deref(), Some("ID"));
        assert_eq!(t.colo.as_deref(), Some("SIN"));
    }

    #[test]
    fn warp_off_and_plus() {
        assert_eq!(parse_trace("warp=off\n").warp, WarpStatus::Off);
        assert!(!parse_trace("warp=off\n").warp.is_warp());
        assert_eq!(parse_trace("warp=plus\n").warp, WarpStatus::Plus);
    }

    #[test]
    fn garbage_is_unknown() {
        assert_eq!(parse_trace("halo dunia").warp, WarpStatus::Unknown);
        assert_eq!(parse_trace("").warp, WarpStatus::Unknown);
    }
}
