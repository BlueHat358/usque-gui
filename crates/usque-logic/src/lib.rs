//! Logika murni Usque GUI — tanpa GUI, tanpa proses, tanpa jaringan.
//! Semua keputusan yang bisa salah diuji di sini (PRD §12 unit Rust).

pub mod connect_error;
pub mod core_args;
pub mod diagnosis;
pub mod install_paths;
pub mod license;
pub mod log;
pub mod profiles;
pub mod redact;
pub mod settings;
pub mod state;
pub mod status;
pub mod system_proxy;
pub mod trace;
pub mod traffic;
pub mod tray;
pub mod uninstall;
pub mod update;
pub mod watchdog;
pub mod wizard;
pub mod zt_callback;
pub mod zt_endpoint;

pub use connect_error::{
    classify_connect_error, connect_error_message, is_handshake_failure, is_key_mismatch,
    should_zt_next_attempt, zt_attempts_failure_message, ConnectErrorKind,
};
pub use diagnosis::{pick_winner, plan_attempts, plan_attempts_for, Attempt};
pub use install_paths::{
    artifact_candidates, handler_exec_path, has_helper_binaries, package_root_from_script,
    pick_artifact_dir, pick_existing, script_candidates, staging_plan_install,
    staging_plan_uninstall, staging_root, StagingFile,
};
pub use license::{
    classify_license_failure, license_failure_key, license_notice, LicenseFailureKind,
    LicenseNotice,
};
pub use log::{render_filtered, LogEntry, LogFilter, LogLevel};
pub use profiles::{
    classify_zero_trust_register_failure, enrollment_url, migrate_legacy, normalize_team_domain,
    profile_switch_plan, validate_jwt, zero_trust_failure_advice, Account, AccountKind, Profile,
    ProfileStore, ProfileSwitchPlan, ZtRegisterFailure, ZERO_TRUST_CONSOLE_COMMAND,
};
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
pub use traffic::{
    format_bytes, format_rate, rate_between, session_total, RateHistory, TrafficRate, TrafficSample,
};
pub use uninstall::{
    plan_uninstall, uninstall_confirmation_text, uninstall_removed_paths, uninstall_summary,
    UninstallFacts, UninstallStep,
};
pub use update::{
    classify_update_http_status, deterministic_release_assets, download_url_allowed,
    installed_version_decision, instance_decision, instance_paths, is_transient_network_error,
    latest_release_url, parse_atom_release_notes, parse_latest_redirect_location,
    parse_sha256_file, pick_release_asset, release_info_from_tag, release_page_url,
    releases_atom_url, sha256_hex, update_available, InstalledVersionDecision, InstanceDecision,
    PackageForm, ReleaseAsset, ReleaseInfo, UpdateCheckError, Version, GITHUB_REPO,
};
pub use watchdog::{
    backoff_secs, has_physical_default_route, is_hard_stall, is_traffic_stall, rx_avg_bps,
    stall_duration_secs, ReconnectReason, Sensitivity, TrafficObservation, Watchdog,
    WatchdogAction, WatchdogParams, WatchdogPhase, HARD_STALL_SECS, MAX_RECONNECT_ATTEMPTS,
    STALL_RX_MAX_BYTES, VETO_WINDOW_SECS,
};
pub use zt_callback::{
    desktop_entry_points_to, parse_callback, render_desktop_entry, validate_callback, ZtCallback,
    ZtCallbackError, ZtEnrollmentSession, ZtPending, MAX_CALLBACK_LEN, ZT_CALLBACK_SCHEME,
    ZT_DESKTOP_ID, ZT_SCHEME_MIME, ZT_SESSION_TTL_SECS,
};
pub use zt_endpoint::{
    apply_zt_h2_endpoints, is_zt_endpoint_v4, is_zt_endpoint_v6, zt_attempt_snis,
    zt_endpoint_v4_from_config, ZERO_TRUST_SNI,
};
