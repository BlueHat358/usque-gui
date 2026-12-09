//! Scaffold helper M2 (PRD §6.3). Di M1 helper hanya mendefinisikan
//! perintah enum tertutup, journal pemulihan, dan rencana perintah
//! `ip`/`resolvectl` yang dieksekusi lewat [`Runner`] — unit test memakai
//! mock, dan binary belum memasang route sungguhan.

use serde::{Deserialize, Serialize};

/// Perintah tertutup dari GUI ke helper. Tidak ada path/argumen bebas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HelperCommand {
    Snapshot,
    Apply {
        endpoint: String,
        iface: String,
        dns_v4: String,
        dns_v6: String,
    },
    Cleanup,
    Status,
}

/// Eksekusi perintah sistem. Implementasi nyata memakai std::process;
/// test memakai mock yang mencatat panggilan.
pub trait Runner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
        let out = std::process::Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("gagal menjalankan {program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            Err(format!(
                "{program} {} gagal: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// Snapshot keadaan jaringan sebelum helper mengubah apa pun.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub route_v4: String,
    pub route_v6: String,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub resolvectl_status: String,
}

/// Journal pemulihan: ditulis sebelum apply, dibaca saat cleanup/restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub endpoint: String,
    pub iface: String,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub snapshot: Snapshot,
    pub applied: Vec<String>,
}

pub fn take_snapshot(runner: &mut dyn Runner, endpoint: &str) -> Result<Snapshot, String> {
    let route_v4 = runner.run("ip", &["route"])?;
    let route_v6 = runner.run("ip", &["-6", "route"]).unwrap_or_default();
    let get = runner.run("ip", &["route", "get", endpoint])?;
    let resolvectl_status = runner.run("resolvectl", &["status"]).unwrap_or_default();
    let (gateway, dev) = parse_route_get(&get);
    Ok(Snapshot {
        route_v4,
        route_v6,
        gateway,
        dev,
        resolvectl_status,
    })
}

/// Parse `ip route get <ep>`: ambil gateway (sesudah "via") dan dev.
pub fn parse_route_get(line: &str) -> (Option<String>, Option<String>) {
    let mut gateway = None;
    let mut dev = None;
    let mut it = line.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        match tok {
            "via" => gateway = it.next().map(str::to_string),
            "dev" => dev = it.next().map(str::to_string),
            _ => {}
        }
    }
    (gateway, dev)
}

/// Rencana perintah apply (PRD §6.3 langkah 2). Murni data agar bisa diuji
/// tanpa menyentuh route sungguhan.
pub fn plan_apply(journal: &Journal, dns_v4: &str, dns_v6: &str) -> Vec<(String, Vec<String>)> {
    let ep32 = format!("{}/32", journal.endpoint);
    let mut cmds = Vec::new();
    match (&journal.gateway, &journal.dev) {
        (Some(gw), Some(dev)) => cmds.push((
            "ip".to_string(),
            vec![
                "route".into(),
                "replace".into(),
                ep32,
                "via".into(),
                gw.clone(),
                "dev".into(),
                dev.clone(),
            ],
        )),
        (_, Some(dev)) => cmds.push((
            "ip".to_string(),
            vec![
                "route".into(),
                "replace".into(),
                ep32,
                "dev".into(),
                dev.clone(),
            ],
        )),
        _ => {}
    }
    cmds.push((
        "ip".to_string(),
        vec![
            "route".into(),
            "replace".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    cmds.push((
        "ip".to_string(),
        vec![
            "-6".into(),
            "route".into(),
            "replace".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    cmds.push((
        "resolvectl".to_string(),
        vec![
            "dns".into(),
            journal.iface.clone(),
            dns_v4.to_string(),
            dns_v6.to_string(),
        ],
    ));
    cmds.push((
        "resolvectl".to_string(),
        vec!["domain".into(), journal.iface.clone(), "~.".into()],
    ));
    cmds
}

/// Rencana cleanup: kebalikan apply, urutan terbalik.
pub fn plan_cleanup(journal: &Journal) -> Vec<(String, Vec<String>)> {
    let ep32 = format!("{}/32", journal.endpoint);
    let mut cmds = vec![(
        "resolvectl".to_string(),
        vec!["revert".into(), journal.iface.clone()],
    )];
    cmds.push((
        "ip".to_string(),
        vec![
            "route".into(),
            "del".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    cmds.push((
        "ip".to_string(),
        vec![
            "-6".into(),
            "route".into(),
            "del".into(),
            "default".into(),
            "dev".into(),
            journal.iface.clone(),
            "metric".into(),
            "1".into(),
        ],
    ));
    match (&journal.gateway, &journal.dev) {
        (Some(gw), Some(dev)) => cmds.push((
            "ip".to_string(),
            vec![
                "route".into(),
                "del".into(),
                ep32,
                "via".into(),
                gw.clone(),
                "dev".into(),
                dev.clone(),
            ],
        )),
        (_, Some(dev)) => cmds.push((
            "ip".to_string(),
            vec![
                "route".into(),
                "del".into(),
                ep32,
                "dev".into(),
                dev.clone(),
            ],
        )),
        _ => {}
    }
    cmds
}

pub fn execute_plan(
    runner: &mut dyn Runner,
    plan: &[(String, Vec<String>)],
) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    for (program, args) in plan {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        runner.run(program, &refs)?;
        done.push(format!("{program} {}", args.join(" ")));
    }
    Ok(done)
}

impl Journal {
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
    pub fn from_json(s: &str) -> Result<Journal, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockRunner {
        calls: Vec<String>,
        fail_on: Option<String>,
    }

    impl Runner for MockRunner {
        fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
            let line = format!("{program} {}", args.join(" "));
            self.calls.push(line.clone());
            if self.fail_on.as_deref() == Some(line.as_str()) {
                return Err("mock gagal".into());
            }
            Ok(match (program, args) {
                ("ip", ["route"]) => "default via 10.83.2.101 dev wlan0\n".into(),
                ("ip", ["route", "get", _]) => {
                    "162.159.198.2 via 10.83.2.101 dev wlan0 src 10.83.2.37\n".into()
                }
                _ => String::new(),
            })
        }
    }

    fn journal() -> Journal {
        Journal {
            endpoint: "162.159.198.2".into(),
            iface: "usque0".into(),
            gateway: Some("10.83.2.101".into()),
            dev: Some("wlan0".into()),
            snapshot: Snapshot::default(),
            applied: vec![],
        }
    }

    #[test]
    fn parse_route_get_extracts_gateway_and_dev() {
        let (gw, dev) = parse_route_get("162.159.198.2 via 10.83.2.101 dev wlan0 src 10.83.2.37");
        assert_eq!(gw.as_deref(), Some("10.83.2.101"));
        assert_eq!(dev.as_deref(), Some("wlan0"));
    }

    #[test]
    fn snapshot_uses_mock_runner() {
        let mut mock = MockRunner::default();
        let snap = take_snapshot(&mut mock, "162.159.198.2").unwrap();
        assert_eq!(snap.gateway.as_deref(), Some("10.83.2.101"));
        assert!(snap.route_v4.contains("wlan0"));
        assert_eq!(mock.calls.len(), 4);
    }

    #[test]
    fn apply_plan_pins_endpoint_before_default() {
        let plan = plan_apply(&journal(), "1.1.1.1", "2606:4700:4700::1111");
        let text: Vec<String> = plan
            .iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect();
        assert!(text[0].contains("162.159.198.2/32 via 10.83.2.101 dev wlan0"));
        assert!(text[1].contains("default dev usque0 metric 1"));
        assert!(text
            .iter()
            .any(|t| t.contains("resolvectl dns usque0 1.1.1.1")));
        assert!(text
            .iter()
            .any(|t| t.contains("resolvectl domain usque0 ~.")));
    }

    #[test]
    fn cleanup_plan_reverts_dns_and_routes() {
        let plan = plan_cleanup(&journal());
        let text: Vec<String> = plan
            .iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect();
        assert_eq!(text[0], "resolvectl revert usque0");
        assert!(text
            .iter()
            .any(|t| t.contains("route del default dev usque0")));
        assert!(text
            .iter()
            .any(|t| t.contains("route del 162.159.198.2/32 via 10.83.2.101")));
    }

    #[test]
    fn execute_plan_records_and_stops_on_error() {
        let mut mock = MockRunner::default();
        let done = execute_plan(&mut mock, &plan_apply(&journal(), "1.1.1.1", "::1")).unwrap();
        assert_eq!(done.len(), 5);
        let mut mock = MockRunner {
            fail_on: Some("ip route replace default dev usque0 metric 1".into()),
            ..Default::default()
        };
        assert!(execute_plan(&mut mock, &plan_apply(&journal(), "1.1.1.1", "::1")).is_err());
        assert_eq!(mock.calls.len(), 2);
    }

    #[test]
    fn journal_json_roundtrip() {
        let j = journal();
        let back = Journal::from_json(&j.to_json().unwrap()).unwrap();
        assert_eq!(j, back);
    }

    #[test]
    fn command_enum_is_closed_json() {
        let cmd: HelperCommand =
            serde_json::from_str(r#"{"cmd":"apply","endpoint":"1.2.3.4","iface":"usque0","dns_v4":"1.1.1.1","dns_v6":"::1"}"#)
                .unwrap();
        assert!(matches!(cmd, HelperCommand::Apply { .. }));
        assert!(serde_json::from_str::<HelperCommand>(r#"{"cmd":"rm_rf"}"#).is_err());
    }
}
