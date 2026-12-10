//! Eksekusi proxy sistem (F18) di sisi GUI: runner perintah +
//! manajer siklus hidup snapshot/backup/apply/restore.
//!
//! Aturan keselamatan (sekelas journal TUN, skala user):
//! - Snapshot nilai lama ditulis atomik ke file backup SEBELUM apply
//!   pertama mengubah apa pun.
//! - Backup hanya dihapus setelah perintah restore sukses.
//! - Apply yang gagal di tengah di-rollback dengan perintah restore;
//!   rollback yang gagal mempertahankan backup untuk percobaan berikut.

use std::path::{Path, PathBuf};
use std::process::Command;
use usque_logic::{
    build_apply_commands, build_restore_commands, gnome_snapshot_commands, kde_snapshot_commands,
    parse_gnome_snapshot, parse_kde_snapshot, startup_restore_needed, BackendAvailability,
    BackendCommand, CommandSpec, KdeTool, ProxyBackend, ProxyType, State, SystemProxySnapshot,
};

/// Runner perintah eksternal. Produksi memakai [`SystemRunner`];
/// tes memakai mock yang merekam perintah.
pub trait CommandRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<String, String>;
    fn command_exists(&self, program: &str) -> bool;
}

pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&mut self, command: &CommandSpec) -> Result<String, String> {
        let out = Command::new(&command.program)
            .args(&command.args)
            .output()
            .map_err(|e| format!("gagal menjalankan {}: {e}", command.program))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(format!(
                "{} {} gagal ({}): {}",
                command.program,
                command.args.join(" "),
                out.status,
                if err.is_empty() { "tanpa pesan" } else { &err }
            ))
        }
    }

    fn command_exists(&self, program: &str) -> bool {
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path).any(|dir| is_executable(&dir.join(program)))
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Hasil apply untuk pelaporan log yang jujur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    Applied {
        backends: Vec<ProxyBackend>,
        proxy_type: ProxyType,
        port: u16,
    },
    Reapplied {
        backends: Vec<ProxyBackend>,
        proxy_type: ProxyType,
        port: u16,
    },
    AlreadyApplied,
}

pub struct SystemProxyManager {
    runner: Box<dyn CommandRunner>,
    backup_path: PathBuf,
    snapshot: Option<SystemProxySnapshot>,
    applied: Option<(ProxyType, u16)>,
}

impl SystemProxyManager {
    pub fn new(runner: Box<dyn CommandRunner>, backup_path: PathBuf) -> SystemProxyManager {
        SystemProxyManager {
            runner,
            backup_path,
            snapshot: None,
            applied: None,
        }
    }

    pub fn is_applied(&self) -> bool {
        self.applied.is_some()
    }

    pub fn applied_port(&self) -> Option<u16> {
        self.applied.map(|(_, port)| port)
    }

    pub fn applied_type(&self) -> Option<ProxyType> {
        self.applied.map(|(proxy_type, _)| proxy_type)
    }

    pub fn applied_backends(&self) -> Vec<ProxyBackend> {
        match (&self.snapshot, self.applied) {
            (Some(snap), Some(_)) => snap.backends(),
            _ => Vec::new(),
        }
    }

    pub fn has_backup(&self) -> bool {
        self.snapshot.is_some() || self.backup_path.exists()
    }

    fn detect_backends(&self) -> BackendAvailability {
        let kde = if self.runner.command_exists(KdeTool::V6.write_program()) {
            Some(KdeTool::V6)
        } else if self.runner.command_exists(KdeTool::V5.write_program()) {
            Some(KdeTool::V5)
        } else {
            None
        };
        BackendAvailability {
            gnome: self.runner.command_exists("gsettings"),
            kde,
        }
    }

    fn load_backup(&self) -> Result<Option<SystemProxySnapshot>, String> {
        if !self.backup_path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&self.backup_path).map_err(|e| {
            format!(
                "gagal membaca backup proxy sistem {}: {e}",
                self.backup_path.display()
            )
        })?;
        SystemProxySnapshot::from_json(&text).map(Some)
    }

    fn write_backup(&self, snapshot: &SystemProxySnapshot) -> Result<(), String> {
        let dir = self
            .backup_path
            .parent()
            .ok_or_else(|| "path backup proxy sistem tidak valid".to_string())?;
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("gagal membuat folder config {}: {e}", dir.display()))?;
        let tmp = dir.join("system-proxy-backup.json.tmp");
        let json = snapshot.to_json()?;
        std::fs::write(&tmp, json)
            .map_err(|e| format!("gagal menulis backup proxy sistem: {e}"))?;
        std::fs::rename(&tmp, &self.backup_path)
            .map_err(|e| format!("gagal memasang backup proxy sistem: {e}"))
    }

    fn take_snapshot(&mut self) -> Result<SystemProxySnapshot, String> {
        // Backup lama (mis. restore startup gagal) adalah snapshot
        // asli; jangan pernah menimpanya dengan nilai hasil apply kita.
        if let Some(existing) = self.load_backup()? {
            if !existing.is_empty() {
                return Ok(existing);
            }
        }
        let avail = self.detect_backends();
        if !avail.any() {
            return Err(
                "tidak ada backend proxy sistem yang didukung (gsettings/kwriteconfig tidak ditemukan)"
                    .into(),
            );
        }
        let mut snapshot = SystemProxySnapshot::default();
        if avail.gnome {
            let mut outputs = Vec::new();
            for cmd in gnome_snapshot_commands() {
                outputs.push(self.runner.run(&cmd)?);
            }
            snapshot.gnome = Some(parse_gnome_snapshot(&outputs)?);
        }
        if let Some(tool) = avail.kde {
            let mut outputs = Vec::new();
            for cmd in kde_snapshot_commands(tool) {
                outputs.push(self.runner.run(&cmd)?);
            }
            snapshot.kde = Some(parse_kde_snapshot(tool, &outputs)?);
        }
        self.write_backup(&snapshot)?;
        Ok(snapshot)
    }

    fn run_backend_commands(&mut self, commands: &[BackendCommand]) -> Result<(), String> {
        for bc in commands {
            self.runner
                .run(&bc.command)
                .map_err(|e| format!("proxy sistem {}: {e}", bc.backend.label_id()))?;
        }
        Ok(())
    }

    /// Terapkan proxy sistem ke proxy lokal `port` sesuai tipe.
    /// Snapshot+backup dibuat sebelum perubahan pertama; port/tipe
    /// berbeda = re-apply dengan snapshot asli yang sama.
    pub fn apply(&mut self, proxy_type: ProxyType, port: u16) -> Result<ApplyOutcome, String> {
        if port == 0 {
            return Err("port proxy tidak boleh 0".into());
        }
        if self.applied == Some((proxy_type, port)) && self.snapshot.is_some() {
            return Ok(ApplyOutcome::AlreadyApplied);
        }
        let reapply = self.applied.is_some();
        if self.snapshot.is_none() {
            self.snapshot = Some(self.take_snapshot()?);
        }
        let snapshot = self.snapshot.clone().expect("snapshot baru saja terisi");
        // Ganti tipe: pulihkan field tipe lama dulu (snapshot+backup
        // dipertahankan) agar tidak ada field basi menunjuk protokol
        // yang salah, baru terapkan tipe baru.
        if let Some((old_type, _)) = self.applied {
            if old_type != proxy_type {
                let restore = build_restore_commands(&snapshot);
                self.run_backend_commands(&restore).map_err(|e| {
                    format!("ganti tipe proxy sistem gagal saat memulihkan field lama: {e}")
                })?;
            }
        }
        let commands = build_apply_commands(&snapshot, proxy_type, port);
        if let Err(e) = self.run_backend_commands(&commands) {
            // Rollback: kembalikan snapshot agar tidak ada backend yang
            // tertinggal menunjuk SOCKS yang gagal diterapkan penuh.
            let restore = build_restore_commands(&snapshot);
            match self.run_backend_commands(&restore) {
                Ok(()) => {
                    self.snapshot = None;
                    self.applied = None;
                    let _ = std::fs::remove_file(&self.backup_path);
                    return Err(format!(
                        "apply proxy sistem gagal dan sudah di-rollback: {e}"
                    ));
                }
                Err(re) => {
                    return Err(format!(
                        "apply proxy sistem gagal ({e}) dan rollback juga gagal ({re}); \
                         backup dipertahankan di {}",
                        self.backup_path.display()
                    ));
                }
            }
        }
        self.applied = Some((proxy_type, port));
        let backends = snapshot.backends();
        if reapply {
            Ok(ApplyOutcome::Reapplied {
                backends,
                proxy_type,
                port,
            })
        } else {
            Ok(ApplyOutcome::Applied {
                backends,
                proxy_type,
                port,
            })
        }
    }

    /// Pulihkan proxy sistem dari snapshot. Mengembalikan true bila
    /// ada yang dipulihkan. Backup hanya dihapus setelah perintah
    /// restore sukses.
    pub fn restore(&mut self) -> Result<bool, String> {
        if self.snapshot.is_none() {
            self.snapshot = self.load_backup()?;
        }
        let Some(snapshot) = self.snapshot.clone() else {
            return Ok(false);
        };
        if snapshot.is_empty() {
            self.snapshot = None;
            self.applied = None;
            let _ = std::fs::remove_file(&self.backup_path);
            return Ok(false);
        }
        let commands = build_restore_commands(&snapshot);
        self.run_backend_commands(&commands).map_err(|e| {
            format!(
                "restore proxy sistem gagal; backup dipertahankan di {}: {e}",
                self.backup_path.display()
            )
        })?;
        self.snapshot = None;
        self.applied = None;
        std::fs::remove_file(&self.backup_path).map_err(|e| {
            format!(
                "proxy sistem sudah dipulihkan tetapi backup {} gagal dihapus: {e}",
                self.backup_path.display()
            )
        })?;
        Ok(true)
    }

    /// Restore stale saat GUI startup: backup tertinggal dari sesi
    /// yang mati sebelum restore wajib dipulihkan, kecuali state
    /// memang Connected{Proxy}.
    pub fn restore_stale_on_startup(&mut self, state: &State) -> Result<bool, String> {
        if startup_restore_needed(self.has_backup(), state) {
            self.restore()
        } else {
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use usque_logic::Mode;

    #[derive(Default)]
    struct MockState {
        commands: Vec<CommandSpec>,
        fail_on: Option<String>,
    }

    struct MockRunner {
        state: Arc<Mutex<MockState>>,
    }

    impl CommandRunner for MockRunner {
        fn run(&mut self, command: &CommandSpec) -> Result<String, String> {
            let mut st = self.state.lock().unwrap();
            st.commands.push(command.clone());
            if let Some(fail) = &st.fail_on {
                if command.program == *fail {
                    return Err("simulasi gagal".into());
                }
            }
            Ok(
                match (
                    command.program.as_str(),
                    command.args.last().map(String::as_str),
                ) {
                    ("gsettings", Some("mode")) => "'none'\n".into(),
                    ("gsettings", Some("host")) => "''\n".into(),
                    ("gsettings", Some("port")) => "1080\n".into(),
                    ("kreadconfig6", Some("ProxyType")) => "0\n".into(),
                    ("kreadconfig6", Some("SocksProxy")) => "\n".into(),
                    _ => String::new(),
                },
            )
        }

        fn command_exists(&self, program: &str) -> bool {
            matches!(program, "gsettings" | "kwriteconfig6")
        }
    }

    fn temp_backup(test_name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "usque-sysproxy-test-{}-{test_name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("system-proxy-backup.json")
    }

    fn manager(backup: PathBuf) -> (SystemProxyManager, Arc<Mutex<MockState>>) {
        let state = Arc::new(Mutex::new(MockState::default()));
        let runner = MockRunner {
            state: state.clone(),
        };
        (SystemProxyManager::new(Box::new(runner), backup), state)
    }

    fn recorded(state: &Arc<Mutex<MockState>>) -> Vec<CommandSpec> {
        state.lock().unwrap().commands.clone()
    }

    #[test]
    fn apply_snapshots_first_then_applies_both_backends() {
        let backup = temp_backup("apply");
        let (mut mgr, state) = manager(backup.clone());
        let out = mgr.apply(ProxyType::Socks5, 1080).unwrap();
        assert_eq!(
            out,
            ApplyOutcome::Applied {
                backends: vec![ProxyBackend::Gnome, ProxyBackend::Kde],
                proxy_type: ProxyType::Socks5,
                port: 1080
            }
        );
        assert!(backup.exists(), "backup harus tertulis sebelum apply");
        let cmds = recorded(&state);
        // 7 get GNOME + 4 get KDE mendahului semua set.
        assert!(cmds[..11]
            .iter()
            .all(|c| c.args[0] == "get" || c.program.starts_with("kread")));
        assert!(cmds[11..]
            .iter()
            .all(|c| c.args[0] == "set" || c.program.starts_with("kwrite")));
        // Apply ulang tipe+port sama = no-op.
        assert_eq!(
            mgr.apply(ProxyType::Socks5, 1080).unwrap(),
            ApplyOutcome::AlreadyApplied
        );
    }

    #[test]
    fn port_change_reapplies_without_new_snapshot() {
        let backup = temp_backup("reapply");
        let (mut mgr, state) = manager(backup.clone());
        mgr.apply(ProxyType::Socks5, 1080).unwrap();
        let backup_before = std::fs::read_to_string(&backup).unwrap();
        let gets_before = recorded(&state)
            .iter()
            .filter(|c| c.args[0] == "get" || c.program.starts_with("kread"))
            .count();
        let out = mgr.apply(ProxyType::Socks5, 1081).unwrap();
        assert_eq!(
            out,
            ApplyOutcome::Reapplied {
                backends: vec![ProxyBackend::Gnome, ProxyBackend::Kde],
                proxy_type: ProxyType::Socks5,
                port: 1081
            }
        );
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), backup_before);
        let gets_after = recorded(&state)
            .iter()
            .filter(|c| c.args[0] == "get" || c.program.starts_with("kread"))
            .count();
        assert_eq!(
            gets_before, gets_after,
            "snapshot tidak boleh diambil ulang"
        );
    }

    #[test]
    fn type_change_reapplies_http_fields() {
        let backup = temp_backup("type-change");
        let (mut mgr, state) = manager(backup.clone());
        mgr.apply(ProxyType::Socks5, 1080).unwrap();
        let out = mgr.apply(ProxyType::Http, 1080).unwrap();
        assert_eq!(
            out,
            ApplyOutcome::Reapplied {
                backends: vec![ProxyBackend::Gnome, ProxyBackend::Kde],
                proxy_type: ProxyType::Http,
                port: 1080
            }
        );
        let cmds = recorded(&state);
        assert!(cmds
            .iter()
            .any(|c| c.args.contains(&"HttpProxy".to_string())));
        assert!(cmds
            .iter()
            .any(|c| c.args.contains(&"org.gnome.system.proxy.https".to_string())));
        assert_eq!(mgr.applied_type(), Some(ProxyType::Http));
    }

    #[test]
    fn restore_returns_old_values_and_deletes_backup() {
        let backup = temp_backup("restore");
        let (mut mgr, state) = manager(backup.clone());
        mgr.apply(ProxyType::Socks5, 1080).unwrap();
        assert!(mgr.restore().unwrap());
        assert!(!backup.exists());
        assert!(!mgr.is_applied());
        let cmds = recorded(&state);
        let last_mode = cmds
            .iter()
            .rev()
            .find(|c| c.program == "gsettings" && c.args[2] == "mode")
            .unwrap();
        assert_eq!(last_mode.args[3], "'none'");
    }

    #[test]
    fn restore_failure_keeps_backup() {
        let backup = temp_backup("restore-fail");
        let (mut mgr, state) = manager(backup.clone());
        mgr.apply(ProxyType::Socks5, 1080).unwrap();
        state.lock().unwrap().fail_on = Some("gsettings".into());
        assert!(mgr.restore().is_err());
        assert!(
            backup.exists(),
            "backup harus dipertahankan saat restore gagal"
        );
        // Retry setelah kegagalan hilang berhasil.
        state.lock().unwrap().fail_on = None;
        assert!(mgr.restore().unwrap());
        assert!(!backup.exists());
    }

    #[test]
    fn stale_backup_restored_on_startup() {
        let backup = temp_backup("stale");
        // Sesi sebelumnya: apply lalu "crash" (manager dibuang tanpa restore).
        {
            let (mut mgr, _state) = manager(backup.clone());
            mgr.apply(ProxyType::Socks5, 1080).unwrap();
        }
        assert!(backup.exists());
        let (mut mgr, state) = manager(backup.clone());
        assert!(mgr.restore_stale_on_startup(&State::Disconnected).unwrap());
        assert!(!backup.exists());
        assert!(!recorded(&state).is_empty());
        // Connected{Proxy} tidak boleh di-restore.
        let backup2 = temp_backup("stale-connected");
        {
            let (mut m, _s) = manager(backup2.clone());
            m.apply(ProxyType::Socks5, 1080).unwrap();
        }
        let (mut mgr, _state) = manager(backup2.clone());
        let connected = State::Connected {
            mode: Mode::Proxy,
            since_unix: 1,
        };
        assert!(!mgr.restore_stale_on_startup(&connected).unwrap());
        assert!(backup2.exists());
    }
}
