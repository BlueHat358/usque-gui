//! Logika murni Usque GUI — tanpa GUI, tanpa proses, tanpa jaringan.
//! Semua keputusan yang bisa salah diuji di sini (PRD §12 unit Rust).

pub mod core_args;
pub mod diagnosis;
pub mod redact;
pub mod settings;
pub mod state;
pub mod status;
pub mod trace;

pub use diagnosis::{pick_winner, plan_attempts, Attempt};
pub use redact::redact_secrets;
pub use settings::{Settings, Transport, Winner};
pub use state::{transition, Event, Mode, Stage, State};
pub use status::{parse_status_line, StatusEvent, StatusKind};
pub use trace::{parse_trace, TraceInfo, WarpStatus};
