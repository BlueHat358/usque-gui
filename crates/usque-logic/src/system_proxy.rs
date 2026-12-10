//! Proxy sistem (F18): snapshot + pembangunan perintah apply/restore
//! sebagai data murni. Modul ini tidak menjalankan proses apa pun;
//! GUI yang mengeksekusi [`CommandSpec`] lewat runner-nya.
//!
//! Backend yang didukung:
//! - GNOME: `gsettings` skema `org.gnome.system.proxy` (+ `.socks`).
//! - KDE: `kwriteconfig6`/`kreadconfig6` (fallback versi 5), file
//!   `kioslaverc` grup `Proxy Settings`.
//!
//! Keselamatan: snapshot nilai lama wajib ditulis ke file backup
//! sebelum apply pertama; restore memakai snapshot itu apa adanya.

use crate::settings::ProxyType;
use crate::state::{Mode, State};
use serde::{Deserialize, Serialize};

/// Satu perintah sebagai data: program + argumen (tanpa shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

impl CommandSpec {
    fn new(program: &str, args: &[&str]) -> CommandSpec {
        CommandSpec {
            program: program.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyBackend {
    Gnome,
    Kde,
}

impl ProxyBackend {
    pub fn label_id(&self) -> &'static str {
        match self {
            ProxyBackend::Gnome => "GNOME",
            ProxyBackend::Kde => "KDE",
        }
    }
}

/// Perintah yang terikat ke satu backend (untuk log + rollback parsial).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendCommand {
    pub backend: ProxyBackend,
    pub command: CommandSpec,
}

/// Tool KDE yang tersedia di mesin (versi 6 diutamakan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KdeTool {
    V6,
    V5,
}

impl KdeTool {
    pub fn write_program(&self) -> &'static str {
        match self {
            KdeTool::V6 => "kwriteconfig6",
            KdeTool::V5 => "kwriteconfig5",
        }
    }

    pub fn read_program(&self) -> &'static str {
        match self {
            KdeTool::V6 => "kreadconfig6",
            KdeTool::V5 => "kreadconfig5",
        }
    }
}

/// Backend mana saja yang tool-nya ada di mesin (dideteksi GUI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendAvailability {
    pub gnome: bool,
    pub kde: Option<KdeTool>,
}

impl BackendAvailability {
    pub fn any(&self) -> bool {
        self.gnome || self.kde.is_some()
    }
}

/// Snapshot nilai proxy GNOME sebelum diubah.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GnomeSnapshot {
    /// `none` | `manual` | `auto` (apa adanya dari gsettings).
    pub mode: String,
    pub socks_host: String,
    pub socks_port: u16,
    pub http_host: String,
    pub http_port: u16,
    pub https_host: String,
    pub https_port: u16,
}

/// Snapshot nilai proxy KDE sebelum diubah.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdeSnapshot {
    pub tool: KdeTool,
    /// Nilai `ProxyType` apa adanya; kosong = belum pernah diset.
    pub proxy_type: String,
    /// Nilai `SocksProxy` apa adanya; kosong = belum pernah diset.
    pub socks_proxy: String,
    pub http_proxy: String,
    pub https_proxy: String,
}

/// Snapshot gabungan; hanya backend yang tersedia yang terisi.
/// Inilah isi file backup `system-proxy-backup.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SystemProxySnapshot {
    pub gnome: Option<GnomeSnapshot>,
    pub kde: Option<KdeSnapshot>,
}

impl SystemProxySnapshot {
    pub fn backends(&self) -> Vec<ProxyBackend> {
        let mut out = Vec::new();
        if self.gnome.is_some() {
            out.push(ProxyBackend::Gnome);
        }
        if self.kde.is_some() {
            out.push(ProxyBackend::Kde);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.gnome.is_none() && self.kde.is_none()
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("snapshot proxy sistem: {e}"))
    }

    pub fn from_json(text: &str) -> Result<SystemProxySnapshot, String> {
        serde_json::from_str(text).map_err(|e| format!("backup proxy sistem rusak: {e}"))
    }
}

/// Host SOCKS lokal yang selalu dipakai proxy sistem.
pub const SOCKS_HOST: &str = "127.0.0.1";

const GNOME_SCHEMA: &str = "org.gnome.system.proxy";
const GNOME_SOCKS_SCHEMA: &str = "org.gnome.system.proxy.socks";
const GNOME_HTTP_SCHEMA: &str = "org.gnome.system.proxy.http";
const GNOME_HTTPS_SCHEMA: &str = "org.gnome.system.proxy.https";
const KDE_FILE: &str = "kioslaverc";
const KDE_GROUP: &str = "Proxy Settings";

/// Perintah membaca snapshot GNOME: mode, socks host/port, http
/// host/port, https host/port (urutan tetap). Semua field yang bisa
/// disentuh apply SOCKS5 maupun HTTP ikut di-snapshot.
pub fn gnome_snapshot_commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("gsettings", &["get", GNOME_SCHEMA, "mode"]),
        CommandSpec::new("gsettings", &["get", GNOME_SOCKS_SCHEMA, "host"]),
        CommandSpec::new("gsettings", &["get", GNOME_SOCKS_SCHEMA, "port"]),
        CommandSpec::new("gsettings", &["get", GNOME_HTTP_SCHEMA, "host"]),
        CommandSpec::new("gsettings", &["get", GNOME_HTTP_SCHEMA, "port"]),
        CommandSpec::new("gsettings", &["get", GNOME_HTTPS_SCHEMA, "host"]),
        CommandSpec::new("gsettings", &["get", GNOME_HTTPS_SCHEMA, "port"]),
    ]
}

fn parse_gsettings_port(output: &str, field: &str) -> Result<u16, String> {
    output
        .trim()
        .parse()
        .map_err(|_| format!("port {field} GNOME tidak valid: '{}'", output.trim()))
}

/// Parse output tujuh perintah [`gnome_snapshot_commands`].
pub fn parse_gnome_snapshot(outputs: &[String]) -> Result<GnomeSnapshot, String> {
    if outputs.len() != 7 {
        return Err(format!(
            "snapshot GNOME butuh 7 output gsettings, dapat {}",
            outputs.len()
        ));
    }
    Ok(GnomeSnapshot {
        mode: parse_gsettings_string(&outputs[0]),
        socks_host: parse_gsettings_string(&outputs[1]),
        socks_port: parse_gsettings_port(&outputs[2], "SOCKS")?,
        http_host: parse_gsettings_string(&outputs[3]),
        http_port: parse_gsettings_port(&outputs[4], "HTTP")?,
        https_host: parse_gsettings_string(&outputs[5]),
        https_port: parse_gsettings_port(&outputs[6], "HTTPS")?,
    })
}

/// gsettings mencetak string GVariant dengan kutip tunggal: `'manual'`.
pub fn parse_gsettings_string(output: &str) -> String {
    let t = output.trim();
    t.strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(t)
        .to_string()
}

/// Perintah membaca snapshot KDE: ProxyType, SocksProxy, HttpProxy,
/// HttpsProxy (urutan tetap).
pub fn kde_snapshot_commands(tool: KdeTool) -> Vec<CommandSpec> {
    let read = tool.read_program();
    ["ProxyType", "SocksProxy", "HttpProxy", "HttpsProxy"]
        .iter()
        .map(|key| {
            CommandSpec::new(
                read,
                &["--file", KDE_FILE, "--group", KDE_GROUP, "--key", key],
            )
        })
        .collect()
}

/// Parse output empat perintah [`kde_snapshot_commands`]. Kunci yang
/// belum pernah diset menghasilkan output kosong — itu nilai sah.
pub fn parse_kde_snapshot(tool: KdeTool, outputs: &[String]) -> Result<KdeSnapshot, String> {
    if outputs.len() != 4 {
        return Err(format!(
            "snapshot KDE butuh 4 output kreadconfig, dapat {}",
            outputs.len()
        ));
    }
    Ok(KdeSnapshot {
        tool,
        proxy_type: outputs[0].trim().to_string(),
        socks_proxy: outputs[1].trim().to_string(),
        http_proxy: outputs[2].trim().to_string(),
        https_proxy: outputs[3].trim().to_string(),
    })
}

fn gsettings_string_literal(value: &str) -> String {
    // Nilai string gsettings adalah literal GVariant berkutip tunggal.
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Perintah apply: arahkan proxy sistem ke proxy lokal `port`
/// sesuai tipe. SOCKS5 mengisi field socks; HTTP mengisi field
/// http+https. Hanya backend yang ada di snapshot yang disentuh.
/// Host/port diset sebelum mode manual agar tidak ada jendela proxy
/// manual basi.
pub fn build_apply_commands(
    snapshot: &SystemProxySnapshot,
    proxy_type: ProxyType,
    port: u16,
) -> Vec<BackendCommand> {
    let mut out = Vec::new();
    if snapshot.gnome.is_some() {
        let host = gsettings_string_literal(SOCKS_HOST);
        let port_s = port.to_string();
        let mut cmds = Vec::new();
        match proxy_type {
            ProxyType::Socks5 => {
                cmds.push(CommandSpec::new(
                    "gsettings",
                    &["set", GNOME_SOCKS_SCHEMA, "host", host.as_str()],
                ));
                cmds.push(CommandSpec::new(
                    "gsettings",
                    &["set", GNOME_SOCKS_SCHEMA, "port", port_s.as_str()],
                ));
            }
            ProxyType::Http => {
                for schema in [GNOME_HTTP_SCHEMA, GNOME_HTTPS_SCHEMA] {
                    cmds.push(CommandSpec::new(
                        "gsettings",
                        &["set", schema, "host", host.as_str()],
                    ));
                    cmds.push(CommandSpec::new(
                        "gsettings",
                        &["set", schema, "port", port_s.as_str()],
                    ));
                }
            }
        }
        cmds.push(CommandSpec::new(
            "gsettings",
            &["set", GNOME_SCHEMA, "mode", "'manual'"],
        ));
        for cmd in cmds {
            out.push(BackendCommand {
                backend: ProxyBackend::Gnome,
                command: cmd,
            });
        }
    }
    if let Some(kde) = &snapshot.kde {
        let write = kde.tool.write_program();
        let mut cmds = Vec::new();
        match proxy_type {
            ProxyType::Socks5 => {
                let socks = format!("socks://{SOCKS_HOST}:{port}");
                cmds.push(CommandSpec::new(
                    write,
                    &[
                        "--file",
                        KDE_FILE,
                        "--group",
                        KDE_GROUP,
                        "--key",
                        "SocksProxy",
                        socks.as_str(),
                    ],
                ));
            }
            ProxyType::Http => {
                let http = format!("http://{SOCKS_HOST}:{port}");
                for key in ["HttpProxy", "HttpsProxy"] {
                    cmds.push(CommandSpec::new(
                        write,
                        &[
                            "--file",
                            KDE_FILE,
                            "--group",
                            KDE_GROUP,
                            "--key",
                            key,
                            http.as_str(),
                        ],
                    ));
                }
            }
        }
        cmds.push(CommandSpec::new(
            write,
            &[
                "--file",
                KDE_FILE,
                "--group",
                KDE_GROUP,
                "--key",
                "ProxyType",
                "1",
            ],
        ));
        for cmd in cmds {
            out.push(BackendCommand {
                backend: ProxyBackend::Kde,
                command: cmd,
            });
        }
    }
    out
}

/// Perintah restore: kembalikan persis nilai snapshot untuk semua
/// field yang mungkin disentuh apply (socks + http + https). KDE
/// yang sebelumnya belum pernah diset dikembalikan ke ProxyType 0.
pub fn build_restore_commands(snapshot: &SystemProxySnapshot) -> Vec<BackendCommand> {
    let mut out = Vec::new();
    if let Some(g) = &snapshot.gnome {
        let mode = gsettings_string_literal(&g.mode);
        let mut cmds = Vec::new();
        for (schema, host, port) in [
            (GNOME_SOCKS_SCHEMA, &g.socks_host, g.socks_port),
            (GNOME_HTTP_SCHEMA, &g.http_host, g.http_port),
            (GNOME_HTTPS_SCHEMA, &g.https_host, g.https_port),
        ] {
            let host_lit = gsettings_string_literal(host);
            let port_s = port.to_string();
            cmds.push(CommandSpec::new(
                "gsettings",
                &["set", schema, "host", host_lit.as_str()],
            ));
            cmds.push(CommandSpec::new(
                "gsettings",
                &["set", schema, "port", port_s.as_str()],
            ));
        }
        cmds.push(CommandSpec::new(
            "gsettings",
            &["set", GNOME_SCHEMA, "mode", mode.as_str()],
        ));
        for cmd in cmds {
            out.push(BackendCommand {
                backend: ProxyBackend::Gnome,
                command: cmd,
            });
        }
    }
    if let Some(kde) = &snapshot.kde {
        let write = kde.tool.write_program();
        let proxy_type = if kde.proxy_type.is_empty() {
            "0"
        } else {
            kde.proxy_type.as_str()
        };
        let mut cmds = Vec::new();
        for (key, value) in [
            ("SocksProxy", kde.socks_proxy.as_str()),
            ("HttpProxy", kde.http_proxy.as_str()),
            ("HttpsProxy", kde.https_proxy.as_str()),
        ] {
            cmds.push(CommandSpec::new(
                write,
                &[
                    "--file", KDE_FILE, "--group", KDE_GROUP, "--key", key, value,
                ],
            ));
        }
        cmds.push(CommandSpec::new(
            write,
            &[
                "--file",
                KDE_FILE,
                "--group",
                KDE_GROUP,
                "--key",
                "ProxyType",
                proxy_type,
            ],
        ));
        for cmd in cmds {
            out.push(BackendCommand {
                backend: ProxyBackend::Kde,
                command: cmd,
            });
        }
    }
    out
}

/// Keputusan stale-restore saat GUI startup: backup yang tertinggal
/// berarti sesi sebelumnya mati sebelum restore (crash/kill), jadi
/// proxy sistem harus dipulihkan — kecuali sesi ini memang sedang
/// Connected{Proxy} (tidak terjadi di startup, tapi dijaga eksplisit).
pub fn startup_restore_needed(has_backup: bool, state: &State) -> bool {
    has_backup
        && !matches!(
            state,
            State::Connected {
                mode: Mode::Proxy,
                ..
            }
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gnome_old() -> GnomeSnapshot {
        GnomeSnapshot {
            mode: "manual".into(),
            socks_host: "192.168.1.10".into(),
            socks_port: 9050,
            http_host: "192.168.1.10".into(),
            http_port: 3128,
            https_host: "192.168.1.10".into(),
            https_port: 3128,
        }
    }

    fn kde_old() -> KdeSnapshot {
        KdeSnapshot {
            tool: KdeTool::V6,
            proxy_type: "1".into(),
            socks_proxy: "socks://10.0.0.5:1080".into(),
            http_proxy: "http://10.0.0.5:3128".into(),
            https_proxy: "http://10.0.0.5:3128".into(),
        }
    }

    fn full_snapshot() -> SystemProxySnapshot {
        SystemProxySnapshot {
            gnome: Some(gnome_old()),
            kde: Some(kde_old()),
        }
    }

    fn argv(cmd: &CommandSpec) -> Vec<String> {
        let mut v = vec![cmd.program.clone()];
        v.extend(cmd.args.iter().cloned());
        v
    }

    #[test]
    fn gnome_apply_argv_exact() {
        let cmds = build_apply_commands(&full_snapshot(), ProxyType::Socks5, 1080);
        let gnome: Vec<Vec<String>> = cmds
            .iter()
            .filter(|c| c.backend == ProxyBackend::Gnome)
            .map(|c| argv(&c.command))
            .collect();
        assert_eq!(
            gnome,
            vec![
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.socks",
                    "host",
                    "'127.0.0.1'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.socks",
                    "port",
                    "1080"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy",
                    "mode",
                    "'manual'"
                ],
            ]
        );
    }

    #[test]
    fn kde_apply_argv_exact_v6() {
        let cmds = build_apply_commands(&full_snapshot(), ProxyType::Socks5, 1080);
        let kde: Vec<Vec<String>> = cmds
            .iter()
            .filter(|c| c.backend == ProxyBackend::Kde)
            .map(|c| argv(&c.command))
            .collect();
        assert_eq!(
            kde,
            vec![
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "SocksProxy",
                    "socks://127.0.0.1:1080"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "1"
                ],
            ]
        );
    }

    #[test]
    fn http_apply_argv_fills_http_fields_not_socks() {
        let cmds = build_apply_commands(&full_snapshot(), ProxyType::Http, 1080);
        let all: Vec<Vec<String>> = cmds.iter().map(|c| argv(&c.command)).collect();
        assert_eq!(
            all,
            vec![
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.http",
                    "host",
                    "'127.0.0.1'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.http",
                    "port",
                    "1080"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.https",
                    "host",
                    "'127.0.0.1'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.https",
                    "port",
                    "1080"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy",
                    "mode",
                    "'manual'"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "HttpProxy",
                    "http://127.0.0.1:1080"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "HttpsProxy",
                    "http://127.0.0.1:1080"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "1"
                ],
            ]
        );
    }

    #[test]
    fn restore_argv_returns_old_values() {
        let cmds = build_restore_commands(&full_snapshot());
        let all: Vec<Vec<String>> = cmds.iter().map(|c| argv(&c.command)).collect();
        assert_eq!(
            all,
            vec![
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.socks",
                    "host",
                    "'192.168.1.10'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.socks",
                    "port",
                    "9050"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.http",
                    "host",
                    "'192.168.1.10'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.http",
                    "port",
                    "3128"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.https",
                    "host",
                    "'192.168.1.10'"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy.https",
                    "port",
                    "3128"
                ],
                vec![
                    "gsettings",
                    "set",
                    "org.gnome.system.proxy",
                    "mode",
                    "'manual'"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "SocksProxy",
                    "socks://10.0.0.5:1080"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "HttpProxy",
                    "http://10.0.0.5:3128"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "HttpsProxy",
                    "http://10.0.0.5:3128"
                ],
                vec![
                    "kwriteconfig6",
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "1"
                ],
            ]
        );
    }

    #[test]
    fn kde_restore_unset_becomes_none_and_v5_fallback() {
        let snap = SystemProxySnapshot {
            gnome: None,
            kde: Some(KdeSnapshot {
                tool: KdeTool::V5,
                proxy_type: String::new(),
                socks_proxy: String::new(),
                http_proxy: String::new(),
                https_proxy: String::new(),
            }),
        };
        let cmds = build_restore_commands(&snap);
        assert_eq!(cmds.len(), 4);
        assert!(cmds.iter().all(|c| c.command.program == "kwriteconfig5"));
        assert_eq!(cmds[3].command.args.last().unwrap(), "0");
        // Apply hanya menyentuh backend yang ada di snapshot.
        let apply = build_apply_commands(&snap, ProxyType::Socks5, 1080);
        assert!(apply.iter().all(|c| c.backend == ProxyBackend::Kde));
    }

    #[test]
    fn snapshot_parsing_and_json_round_trip() {
        let g = parse_gnome_snapshot(&[
            "'none'\n".into(),
            "''\n".into(),
            "1080\n".into(),
            "''\n".into(),
            "3128\n".into(),
            "''\n".into(),
            "3128\n".into(),
        ])
        .unwrap();
        assert_eq!(g.mode, "none");
        assert_eq!(g.socks_host, "");
        assert_eq!(g.socks_port, 1080);
        assert_eq!(g.http_port, 3128);
        assert!(parse_gnome_snapshot(&["'none'".into()]).is_err());
        assert!(parse_gnome_snapshot(&[
            "'none'".into(),
            "''".into(),
            "abc".into(),
            "''".into(),
            "3128".into(),
            "''".into(),
            "3128".into(),
        ])
        .is_err());

        let k = parse_kde_snapshot(
            KdeTool::V6,
            &["0\n".into(), "\n".into(), "\n".into(), "\n".into()],
        )
        .unwrap();
        assert_eq!(k.proxy_type, "0");
        assert_eq!(k.socks_proxy, "");
        assert_eq!(k.http_proxy, "");

        let snap = full_snapshot();
        let json = snap.to_json().unwrap();
        assert_eq!(SystemProxySnapshot::from_json(&json).unwrap(), snap);
        assert!(SystemProxySnapshot::from_json("{rusak").is_err());
    }

    #[test]
    fn snapshot_commands_shape() {
        let g = gnome_snapshot_commands();
        assert_eq!(g.len(), 7);
        assert!(g
            .iter()
            .all(|c| c.program == "gsettings" && c.args[0] == "get"));
        let k = kde_snapshot_commands(KdeTool::V5);
        assert!(k.iter().all(|c| c.program == "kreadconfig5"));
    }

    #[test]
    fn port_change_reapply_keeps_original_restore() {
        let snap = full_snapshot();
        let apply_new = build_apply_commands(&snap, ProxyType::Socks5, 1081);
        let gnome_port = apply_new
            .iter()
            .find(|c| c.backend == ProxyBackend::Gnome && c.command.args[2] == "port")
            .unwrap();
        assert_eq!(gnome_port.command.args[3], "1081");
        let kde_socks = apply_new
            .iter()
            .find(|c| c.backend == ProxyBackend::Kde && c.command.args[5] == "SocksProxy")
            .unwrap();
        assert_eq!(kde_socks.command.args[6], "socks://127.0.0.1:1081");
        // Restore tetap nilai asli snapshot, bukan port baru.
        let restore = build_restore_commands(&snap);
        let gnome_port = restore
            .iter()
            .find(|c| c.backend == ProxyBackend::Gnome && c.command.args[2] == "port")
            .unwrap();
        assert_eq!(gnome_port.command.args[3], "9050");
    }

    #[test]
    fn startup_restore_decision() {
        assert!(startup_restore_needed(true, &State::Disconnected));
        assert!(startup_restore_needed(
            true,
            &State::Connected {
                mode: Mode::Tun,
                since_unix: 1
            }
        ));
        assert!(!startup_restore_needed(
            true,
            &State::Connected {
                mode: Mode::Proxy,
                since_unix: 1
            }
        ));
        assert!(!startup_restore_needed(false, &State::Disconnected));
    }
}
