//! Logika murni Usque GUI — tanpa GUI, tanpa proses, tanpa jaringan.
//! Semua keputusan yang bisa salah diuji di sini (PRD §12 unit Rust).

pub mod core_args;
pub mod diagnosis;
pub mod redact;
pub mod settings;
pub mod state;
pub mod status;
pub mod system_proxy;
pub mod trace;
pub mod tray;
pub mod wizard;

pub use diagnosis::{pick_winner, plan_attempts, Attempt};
pub use redact::redact_secrets;
pub use settings::{ProxyType, Settings, Transport, Winner};
pub use state::{transition, Event, Mode, Stage, State};
pub use status::{parse_status_line, StatusEvent, StatusKind};
pub use system_proxy::{
    build_apply_commands, build_restore_commands, gnome_snapshot_commands, kde_snapshot_commands,
    parse_gnome_snapshot, parse_kde_snapshot, startup_restore_needed, BackendAvailability,
    BackendCommand, CommandSpec, GnomeSnapshot, KdeSnapshot, KdeTool, ProxyBackend,
    SystemProxySnapshot, SOCKS_HOST,
};
pub use trace::{parse_trace, TraceInfo, WarpStatus};
